//! Wave 8: expanded terminal-outcome matrix (event-prefetch POC
//! candidate, unpinned) audited against this SDK's typed mapping on
//! the PINNED v0.1.3 native build.
//!
//! Live cases here exercise behaviors reachable on the pinned sys:
//! peer-close during wait/receive with exact status/phase, and a
//! blocked wait surviving a one-end drop until its own finite
//! deadline. POC-only outcomes (unexpected-cancel `IO/Cancel` from a
//! wait, wait-path `CANCEL_STUCK`) are pinned at the mapping level:
//! the SDK already propagates `(status, phase, platform_code)`
//! verbatim, so a future signed-off sys bump needs no wrapper code
//! change — only these tests re-run against the new pin.
#![cfg(windows)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use vectoripc::{Channel, Endpoint, Error, Message, Phase, Status, TransportError};

static COUNTER: AtomicU32 = AtomicU32::new(0);
const OP: u32 = 0x100;
const TIMEOUT: Duration = Duration::from_secs(5);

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

/// One accept on a spawned thread; the thread owns and drops the
/// `Server` after forwarding the established channel.
fn spawn_single_acceptor(
    server: vectoripc::Server,
) -> (mpsc::Receiver<Channel>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut server = server;
        match server.accept(TIMEOUT) {
            Ok(channel) => {
                let _ = tx.send(channel);
            }
            Err(e) => panic!("acceptor failed: {e}"),
        }
    });
    (rx, handle)
}

fn paired(endpoint: &Endpoint) -> (Channel, Channel) {
    let server = vectoripc::Server::bind(endpoint).unwrap();
    let (rx, acceptor) = spawn_single_acceptor(server);
    let client = Channel::connect(endpoint, TIMEOUT).unwrap();
    let server_channel = rx
        .recv_timeout(TIMEOUT)
        .expect("accepted channel forwarded");
    acceptor.join().unwrap();
    (client, server_channel)
}

#[test]
fn expanded_terminal_outcomes_roundtrip_status_phase_and_predicates() {
    // (status, phase, platform_code, is_timeout, is_disconnected)
    // Rows are the expanded POC/pinned terminal matrix. Predicates
    // are pinned as implemented: is_timeout <=> status==Timeout;
    // is_disconnected is a convenience subset (NotConnected/
    // PeerClosed/Io), NOT a terminality classifier — terminality is
    // "any Transport except wait-path Timeout" per operation docs.
    let cases: &[(Status, Phase, u32, bool, bool)] = &[
        // Reusable wait timeouts (pinned poll + POC aborted/race-won).
        (Status::Timeout, Phase::WaitReadable, 121, true, false),
        // Framed/accept timeouts (terminal at their own phase).
        (Status::Timeout, Phase::ReadHeader, 121, true, false),
        (Status::Timeout, Phase::ReadPayload, 121, true, false),
        (Status::Timeout, Phase::Accept, 121, true, false),
        // Definitive peer/IO failures surfaced at the failing phase.
        (Status::PeerClosed, Phase::WaitReadable, 231, false, true),
        (Status::PeerClosed, Phase::WaitReadable, 232, false, true),
        (Status::PeerClosed, Phase::ReadHeader, 231, false, true),
        (Status::PeerClosed, Phase::Accept, 231, false, true),
        (Status::AccessDenied, Phase::WaitReadable, 5, false, false),
        (Status::Io, Phase::WaitReadable, 995, false, true),
        (Status::Io, Phase::ReadHeader, 5, false, true),
        // Unexpected cancellation failure wins over Timeout (POC wait
        // :1334-1337; framed settle poc :645-647; accept poc :1009-1013).
        (Status::Io, Phase::Cancel, 5, false, true),
        (Status::Io, Phase::Cancel, 87, false, true),
        // Unsettled cancellation (all paths).
        (Status::CancelStuck, Phase::Cancel, 121, false, false),
        // Slot contention / already-closed surfaces.
        (Status::Busy, Phase::ReadHeader, 16, false, false),
        (Status::Busy, Phase::WaitReadable, 16, false, false),
        (Status::Busy, Phase::Accept, 16, false, false),
        (Status::NotConnected, Phase::WaitReadable, 6, false, true),
        (Status::EndpointBusy, Phase::Connect, 231, false, false),
        (Status::EndpointNotFound, Phase::Connect, 2, false, false),
    ];
    for &(status, phase, platform, expect_timeout, expect_disconnected) in cases {
        assert_eq!(
            Status::from_raw(status.to_raw()),
            status,
            "status {status:?}"
        );
        assert_eq!(Phase::from_raw(phase.to_raw()), phase, "phase {phase:?}");
        let transport = TransportError::new(status, phase, platform);
        assert_eq!(transport.status(), status);
        assert_eq!(transport.phase(), phase);
        assert_eq!(transport.platform_code(), platform);
        assert_eq!(
            transport.is_timeout(),
            expect_timeout,
            "is_timeout for {status:?}/{phase:?}"
        );
        assert_eq!(
            transport.is_disconnected(),
            expect_disconnected,
            "is_disconnected for {status:?}/{phase:?}"
        );
        assert_eq!(Error::Transport(transport).is_timeout(), expect_timeout);
    }

    // Native names preserved through Display for the expanded rows.
    assert!(Status::PeerClosed.to_string().contains("peer-closed"));
    assert!(Status::AccessDenied.to_string().contains("access-denied"));
    assert!(Status::CancelStuck.to_string().contains("cancel-stuck"));
    assert!(Phase::Cancel.to_string().contains("cancel"));
    assert!(Phase::WaitReadable.to_string().contains("wait-readable"));

    // Accept-recovery classification used by adapters/health counters:
    // exactly (PeerClosed, Accept) is the recoverable pair.
    let recoverable = TransportError::new(Status::PeerClosed, Phase::Accept, 231);
    assert_eq!(recoverable.status(), Status::PeerClosed);
    assert_eq!(recoverable.phase(), Phase::Accept);
    assert!(!recoverable.is_timeout());
}

#[test]
fn live_peer_close_during_wait_exact_status_phase() {
    let endpoint = unique_endpoint("closewait");
    let (client, mut server_channel) = paired(&endpoint);
    drop(client);

    let error = server_channel
        .wait_readable(Duration::from_secs(3))
        .unwrap_err();
    let transport = assert_transport(&error, Status::PeerClosed, Phase::WaitReadable);
    assert!(
        matches!(transport.platform_code(), 109 | 231 | 232),
        "broken-pipe/no-data platform code expected, got {}",
        transport.platform_code()
    );
    assert!(!server_channel.is_open(), "terminal wait failure poisons");
}

#[test]
fn live_peer_close_during_receive_exact_status_phase() {
    let endpoint = unique_endpoint("closerecv");
    let (client, mut server_channel) = paired(&endpoint);
    drop(client);

    let mut buf = [0u8; 64];
    let error = server_channel
        .receive(&mut buf, Duration::from_secs(3))
        .unwrap_err();
    let transport = assert_transport(&error, Status::PeerClosed, Phase::ReadHeader);
    assert!(
        matches!(transport.platform_code(), 109 | 231 | 232),
        "broken-pipe/no-data platform code expected, got {}",
        transport.platform_code()
    );
    assert!(!server_channel.is_open(), "framed peer-close poisons");
}

#[test]
fn blocked_wait_survives_writer_drop_until_own_finite_deadline() {
    let endpoint = unique_endpoint("waitdrop");
    let (client, server_channel) = paired(&endpoint);
    let (client_reader, client_writer) = client.split();
    let (mut server_reader, mut _server_writer) = server_channel.split();

    // Worker blocked in a finite readiness wait on the server Reader.
    let started = Instant::now();
    let waiter = std::thread::spawn(move || {
        let result = server_reader.wait_readable(Duration::from_millis(900));
        (result, started)
    });

    // Dropping the peer Writer end must neither destroy the shared
    // channel (Reader end alive) nor cancel the in-flight wait: the
    // wait ends only at its own deadline (Timeout, still open).
    drop(client_writer);
    std::thread::sleep(Duration::from_millis(250));
    assert!(
        !waiter.is_finished(),
        "one-end drop must not cancel the other end's in-flight wait"
    );
    let (result, _) = waiter.join().unwrap();
    let error = result.unwrap_err();
    let transport = assert_transport(&error, Status::Timeout, Phase::WaitReadable);
    assert_eq!(transport.platform_code(), 121);
    assert!(
        started.elapsed() >= Duration::from_millis(700),
        "wait returned before its own deadline: {:?}",
        started.elapsed()
    );

    // With every client end dropped, the surviving server Writer
    // observes the terminal close on its next send (peer-gone write
    // fails and the native layer poisons; is_open alone is a pure
    // atomic read and does not self-poison without an operation).
    drop(client_reader);
    let deadline = Instant::now() + Duration::from_secs(3);
    while _server_writer.is_open() {
        assert!(Instant::now() < deadline, "peer close not observed in 3s");
        let _ = _server_writer.send(
            &Message::notify(OP, 0).unwrap(),
            b"probe",
            Duration::from_millis(200),
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
