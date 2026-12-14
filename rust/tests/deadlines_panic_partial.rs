//! Wave 3-5 edge semantics on the pinned v0.1.3 native transport:
//! zero-timeout readiness polling, deadline-sliced waits, exact
//! native status/phase for partial frames, `CANCEL_STUCK` mapping,
//! and panic-drop recovery (join-before-drop after a worker panic).
//!
//! These tests pin the CURRENT vendored C contract. The isolated
//! event-prefetch POC (wait_readable consuming one byte into a
//! channel-owned slot, cancel-settle on timeout) is deliberately not
//! exercised here: no version/signoff decision has adopted it, and
//! wrapper semantics must not change before then.
#![cfg(windows)]

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use vectoripc::{
    encode_header, Channel, Deadline, Endpoint, Error, Message, MessageFlags, MessageHeader,
    MessageKind, Phase, Status, TransportError,
};

static COUNTER: AtomicU32 = AtomicU32::new(0);
const OP: u32 = 0x100;
const TIMEOUT: Duration = Duration::from_secs(5);
/// ERROR_SEM_TIMEOUT (native timeout platform code, Win32 121).
const ERROR_SEM_TIMEOUT: u32 = 121;

fn unique_endpoint(tag: &str) -> Endpoint {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    Endpoint::new(&format!("rsdk{}-{}-{}", std::process::id(), n, tag))
        .expect("test endpoint grammar")
}

fn assert_transport(error: &Error, status: Status, phase: Phase) -> TransportError {
    match error {
        Error::Transport(e) => {
            assert_eq!(e.status(), status, "unexpected transport error: {e}");
            assert_eq!(e.phase(), phase, "unexpected transport phase: {e}");
            *e
        }
        other => panic!("expected Transport({status:?}/{phase:?}), got {other:?}"),
    }
}

/// Accepts connections on a spawned thread, forwarding each established
/// channel. The thread owns the `Server` and drops it after the loop
/// exits (join-before-drop at the call site).
fn spawn_acceptor_loop(
    server: vectoripc::Server,
    stop: Arc<AtomicBool>,
) -> (mpsc::Receiver<Channel>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut server = server;
        while !stop.load(Ordering::Relaxed) {
            match server.accept(Duration::from_millis(200)) {
                Ok(channel) => {
                    if tx.send(channel).is_err() {
                        break;
                    }
                }
                Err(e) if e.is_timeout() => continue,
                Err(Error::Transport(te))
                    if te.status() == Status::PeerClosed && te.phase() == Phase::Accept =>
                {
                    continue;
                }
                Err(e) => panic!("acceptor loop fatal error: {e}"),
            }
        }
    });
    (rx, handle)
}

fn paired_channels(
    endpoint: &Endpoint,
) -> (
    Channel,
    Channel,
    std::thread::JoinHandle<()>,
    Arc<AtomicBool>,
) {
    let server = vectoripc::Server::bind(endpoint).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (rx, acceptor) = spawn_acceptor_loop(server, Arc::clone(&stop));
    let client = Channel::connect(endpoint, TIMEOUT).unwrap();
    let server_channel = rx
        .recv_timeout(TIMEOUT)
        .expect("accepted channel forwarded");
    (client, server_channel, acceptor, stop)
}

fn stop_acceptor(stop: &Arc<AtomicBool>, acceptor: std::thread::JoinHandle<()>) {
    stop.store(true, Ordering::Relaxed);
    acceptor.join().unwrap();
}

#[test]
fn zero_timeout_wait_is_poll_only_and_repeated_then_receive_works() {
    let endpoint = unique_endpoint("waitzero");
    let (mut client, mut server_channel, acceptor, stop) = paired_channels(&endpoint);

    // Zero timeout = poll once: native Peek sees nothing, returns
    // TIMEOUT/WaitReadable, consumes nothing, channel stays open.
    for _ in 0..3 {
        let error = client.wait_readable(Duration::ZERO).unwrap_err();
        let transport = assert_transport(&error, Status::Timeout, Phase::WaitReadable);
        assert_eq!(transport.platform_code(), ERROR_SEM_TIMEOUT);
        assert!(client.is_open(), "zero poll must not poison");
    }

    server_channel
        .send(&Message::notify(OP, 0).unwrap(), b"ready", TIMEOUT)
        .unwrap();

    // Data present: repeated zero polls all report readable without
    // consuming; the following receive gets the intact frame.
    client.wait_readable(Duration::ZERO).unwrap();
    client.wait_readable(Duration::ZERO).unwrap();
    let mut buf = [0u8; 16];
    let (header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.kind(), MessageKind::Notify);
    assert_eq!(payload, b"ready");

    // Empty again: zero poll times out non-destructively.
    let error = client.wait_readable(Duration::ZERO).unwrap_err();
    assert_transport(&error, Status::Timeout, Phase::WaitReadable);
    assert!(client.is_open());

    stop_acceptor(&stop, acceptor);
}

#[test]
fn deadline_sliced_wait_loop_expires_clean_then_receive_works() {
    let endpoint = unique_endpoint("waitslices");
    let (mut client, mut server_channel, acceptor, stop) = paired_channels(&endpoint);

    // H6-style bounded polling: 250ms slices against one end-to-end
    // Deadline budget. Expiry is a safe-layer classification; every
    // native wait timeout along the way is non-destructive.
    let deadline = Deadline::from_now(Duration::from_millis(300)).unwrap();
    let started = Instant::now();
    let mut waits = 0u32;
    loop {
        let remaining = match deadline.timeout_for_operation() {
            Ok(remaining) => remaining,
            Err(Error::DeadlineExpired) => break,
            Err(e) => panic!("unexpected deadline error: {e}"),
        };
        let slice = remaining.min(Duration::from_millis(250));
        match client.wait_readable(slice) {
            Err(e) if e.is_timeout() => waits += 1,
            Ok(()) => panic!("no data sent yet; wait must not report readable"),
            Err(e) => panic!("unexpected wait error: {e}"),
        }
    }
    let elapsed = started.elapsed();
    assert!(waits >= 1, "expected at least one timed-out slice");
    assert!(
        elapsed >= Duration::from_millis(200),
        "slices rushed: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "deadline overrun: {elapsed:?}"
    );
    assert!(client.is_open(), "expired wait budget must not poison");

    // Channel still fully usable with a fresh budget.
    server_channel
        .send(&Message::event(OP, 55).unwrap(), b"after-wait", TIMEOUT)
        .unwrap();
    let fresh = Deadline::from_now(Duration::from_secs(2)).unwrap();
    client
        .wait_readable(fresh.timeout_for_operation().unwrap())
        .unwrap();
    let mut buf = [0u8; 32];
    let (header, payload) = client
        .receive(&mut buf, fresh.timeout_for_operation().unwrap())
        .unwrap();
    assert_eq!(header.correlation_id(), 55);
    assert_eq!(payload, b"after-wait");

    stop_acceptor(&stop, acceptor);
}

fn current_session_id() -> u32 {
    extern "C" {
        fn GetCurrentProcessId() -> u32;
        fn ProcessIdToSessionId(process_id: u32, session_id: *mut u32) -> i32;
    }
    let mut session_id: u32 = 0;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
    assert_ne!(ok, 0, "ProcessIdToSessionId failed");
    session_id
}

fn raw_connect(endpoint: &Endpoint) -> std::fs::File {
    let path = format!(
        r"\\.\pipe\VectorIPC.{}.{}",
        current_session_id(),
        endpoint.as_str()
    );
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => return file,
            Err(e) => {
                assert!(
                    Instant::now() < deadline,
                    "raw connect to {path} never succeeded: {e}"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

/// One partial-frame case on a fresh endpoint: raw peer writes
/// `bytes`, the accepted SDK channel's `receive` must fail with the
/// exact native phase for the incomplete stage and poison only that
/// channel; a healthy SDK client on the same listener still works.
fn partial_frame_case(tag: &str, bytes: &[u8], expected_phase: Phase) {
    let endpoint = unique_endpoint(tag);
    let server = vectoripc::Server::bind(&endpoint).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (rx, acceptor) = spawn_acceptor_loop(server, Arc::clone(&stop));

    let mut raw = raw_connect(&endpoint);
    raw.write_all(bytes).unwrap();
    raw.flush().unwrap();

    let mut partial_channel = rx.recv_timeout(TIMEOUT).expect("raw channel accepted");
    // Partial bytes are readable; the framed receive then times out
    // mid-frame at the exact native phase and poisons this channel.
    partial_channel
        .wait_readable(Duration::from_secs(2))
        .expect("partial bytes signal readable");
    let mut buf = [0u8; 64];
    let error = partial_channel
        .receive(&mut buf, Duration::from_millis(400))
        .unwrap_err();
    let transport = assert_transport(&error, Status::Timeout, expected_phase);
    assert_eq!(transport.platform_code(), ERROR_SEM_TIMEOUT);
    assert!(!partial_channel.is_open(), "mid-frame timeout poisons");
    drop(partial_channel);
    drop(raw);

    // Listener and other channels are unaffected.
    let mut healthy = Channel::connect(&endpoint, TIMEOUT).unwrap();
    healthy
        .send(&Message::request(OP, 61).unwrap(), b"healthy", TIMEOUT)
        .unwrap();
    let mut healthy_server = rx.recv_timeout(TIMEOUT).expect("healthy channel accepted");
    let mut buf = [0u8; 64];
    let (header, payload) = healthy_server.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), 61);
    assert_eq!(payload, b"healthy");
    healthy_server
        .send(&Message::response(OP, 61).unwrap(), b"ok", TIMEOUT)
        .unwrap();
    let (_header, payload) = healthy.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(payload, b"ok");

    // Drop the healthy pair first: an open accepted instance still
    // occupies the pipe name even after the listener is gone.
    drop(healthy);
    drop(healthy_server);
    stop_acceptor(&stop, acceptor);
    let _rebound = vectoripc::Server::bind(&endpoint).expect("rebind after acceptor join + drop");
}

#[test]
fn partial_header_and_payload_exact_native_phase_and_channel_local_poison() {
    let header = MessageHeader::new(MessageKind::Request, MessageFlags::NONE, OP, 77, 4).unwrap();
    let wire = encode_header(&header).unwrap();

    // 10 of 32 header bytes, then stall: reader is mid-header.
    partial_frame_case("partialhdr", &wire[..10], Phase::ReadHeader);

    // Full header (payload_size=4) + 2 of 4 payload bytes, then stall.
    let mut partial_payload = wire.to_vec();
    partial_payload.extend_from_slice(b"ab");
    partial_frame_case("partialpay", &partial_payload, Phase::ReadPayload);
}

#[test]
fn cancel_stuck_status_and_phase_mapping_is_typed_and_terminal() {
    // Live CANCEL_STUCK requires a kernel-stuck cancellation, which
    // is not deterministically reproducible from the safe API; the
    // wrapper contract pinned here is the exact mapping a future
    // sys version (e.g. event-prefetch wait) must propagate.
    assert_eq!(Status::from_raw(8), Status::CancelStuck);
    assert_eq!(Phase::from_raw(10), Phase::Cancel);
    let transport = TransportError::new(Status::CancelStuck, Phase::Cancel, ERROR_SEM_TIMEOUT);
    assert_eq!(transport.status().to_raw(), 8);
    assert_eq!(transport.phase().to_raw(), 10);
    assert_eq!(transport.platform_code(), ERROR_SEM_TIMEOUT);
    assert!(
        !transport.is_timeout(),
        "CANCEL_STUCK is terminal, not a timeout"
    );
    assert!(transport.to_string().contains("cancel-stuck"));
    assert!(transport.to_string().contains("cancel"));
    let error = Error::Transport(transport);
    assert!(!error.is_timeout());
}

#[test]
fn worker_panic_drop_releases_handles_and_listener_recovers() {
    // Case A: a worker holding the client Channel panics after send.
    // Unwind drops the Channel (native destroy), the peer observes
    // terminal close, and the endpoint/listener lifecycle recovers.
    let endpoint = unique_endpoint("panicclient");
    let (client, mut server_channel, acceptor, stop) = paired_channels(&endpoint);
    let panicking = std::thread::spawn(move || {
        let mut client = client;
        client
            .send(&Message::request(OP, 71).unwrap(), b"before-panic", TIMEOUT)
            .unwrap();
        panic!("simulated worker panic while holding Channel");
    });
    // Server consumes the pre-panic frame cleanly.
    let mut buf = [0u8; 64];
    let (header, payload) = server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), 71);
    assert_eq!(payload, b"before-panic");
    assert!(
        panicking.join().is_err(),
        "worker panic must surface as join error"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while server_channel.is_open() {
        assert!(
            Instant::now() < deadline,
            "peer close not observed after panic"
        );
        match server_channel.wait_readable(Duration::from_millis(100)) {
            Ok(()) => panic!("no further data expected after panic-drop"),
            Err(e) if e.is_timeout() => continue,
            Err(_) => break,
        }
    }
    assert!(!server_channel.is_open());
    drop(server_channel);
    stop_acceptor(&stop, acceptor);
    let _rebound = vectoripc::Server::bind(&endpoint).expect("rebind after panic-drop pair");

    // Case B: a worker holding the Server panics after bind. Unwind
    // drops the Server (listen handle released), endpoint rebinds.
    let endpoint = unique_endpoint("panicserver");
    let endpoint_for_thread = endpoint.clone();
    let (ready_tx, ready_rx) = mpsc::channel::<()>();
    let panicking = std::thread::spawn(move || {
        let _server = vectoripc::Server::bind(&endpoint_for_thread).unwrap();
        let _ = ready_tx.send(());
        panic!("simulated worker panic while holding Server");
    });
    ready_rx
        .recv_timeout(TIMEOUT)
        .expect("server thread bound before panic");
    assert!(
        panicking.join().is_err(),
        "server panic must surface as join error"
    );
    let _rebound =
        vectoripc::Server::bind(&endpoint).expect("rebind after panic-drop of previous Server");
}
