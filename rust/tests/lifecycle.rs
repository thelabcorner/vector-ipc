//! Lifecycle tests: native accept phase errors, unexpected listener
//! exit, join-before-drop ownership, and handle/worker leak cycles.
//!
//! These exercise the safe ownership layer against the canonical C
//! semantics verified in `vipc_win_pipe.c`: the listener and accepted
//! channels are independent native handles (destroying the server
//! closes only the listen instance), the acceptor is a single
//! `&mut` slot, and a transient pre-accept disconnect is recoverable
//! only as `Transport(PeerClosed, Phase::Accept)` after the native
//! listener reset — all other accept errors are fatal to the loop.
#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use vectoripc::{Channel, Endpoint, Error, Message, Phase, Status};

static COUNTER: AtomicU32 = AtomicU32::new(0);
const OP: u32 = 0x100;
const TIMEOUT: Duration = Duration::from_secs(5);

fn unique_endpoint(tag: &str) -> Endpoint {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    Endpoint::new(&format!("rsdk{}-{}-{}", std::process::id(), n, tag))
        .expect("test endpoint grammar")
}

fn assert_transport(error: &Error, status: Status) -> vectoripc::TransportError {
    match error {
        Error::Transport(e) => {
            assert_eq!(e.status(), status, "unexpected transport error: {e}");
            *e
        }
        other => panic!("expected Transport({status:?}), got {other:?}"),
    }
}

/// One accept on a spawned thread, forwarding the accepted channel.
/// The thread owns the `Server` and drops it before returning, so
/// joining the thread is the join-before-drop boundary.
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
            Err(e) => panic!("lifecycle acceptor failed: {e}"),
        }
        // `server` dropped here, after accept returned: listener exit.
    });
    (rx, handle)
}

fn ping_pong(
    client: &mut Channel,
    server_channel: &mut Channel,
    correlation: u64,
    request: &[u8],
    response: &[u8],
) {
    let mut buf = [0u8; 64];
    client
        .send(
            &Message::request(OP, correlation).unwrap(),
            request,
            TIMEOUT,
        )
        .unwrap();
    let (header, payload) = server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), correlation);
    assert_eq!(payload, request);
    server_channel
        .send(
            &Message::response(OP, correlation).unwrap(),
            response,
            TIMEOUT,
        )
        .unwrap();
    let (header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), correlation);
    assert_eq!(payload, response);
}

#[test]
fn listener_exit_preserves_established_channel_and_refuses_new_connects() {
    let endpoint = unique_endpoint("listenerexit");
    let server = vectoripc::Server::bind(&endpoint).unwrap();
    let (accepted_rx, acceptor) = spawn_single_acceptor(server);

    let mut client = Channel::connect(&endpoint, TIMEOUT).unwrap();
    let mut established = accepted_rx
        .recv_timeout(TIMEOUT)
        .expect("accepted channel forwarded");
    // Join BEFORE any further listener operation: the acceptor thread
    // has returned from accept and dropped the Server (listener exit),
    // while the established channel handle remains independently owned.
    acceptor.join().unwrap();
    assert!(established.is_open());

    // Established channel survives unexpected listener exit.
    ping_pong(&mut client, &mut established, 11, b"before", b"after-exit");

    // New connects are refused typedly while the established channel
    // still occupies the pipe name (its instance is busy and the
    // listen instance is gone): EndpointBusy at the connect deadline,
    // never a silent success or a hang.
    let error = Channel::connect(&endpoint, Duration::from_millis(300)).unwrap_err();
    let transport = assert_transport(&error, Status::EndpointBusy);
    assert_eq!(transport.phase(), Phase::Connect);

    // Dropping the established pair frees the name entirely; the
    // next connect is EndpointNotFound and the endpoint rebinds.
    drop(client);
    drop(established);
    let error = Channel::connect(&endpoint, Duration::from_millis(300)).unwrap_err();
    let transport = assert_transport(&error, Status::EndpointNotFound);
    assert_eq!(transport.phase(), Phase::Connect);
    let _rebound =
        vectoripc::Server::bind(&endpoint).expect("rebind same endpoint after listener exit");
}

#[test]
fn accept_invalid_timeout_rejected_pre_call_and_server_survives() {
    let endpoint = unique_endpoint("acceptinvalid");
    let mut server = vectoripc::Server::bind(&endpoint).unwrap();

    let error = server.accept(Duration::from_secs(25 * 3600)).unwrap_err();
    assert!(
        matches!(error, Error::InvalidTimeout),
        "over-max accept timeout must be the typed safe-layer error, got {error:?}"
    );

    // Server remains usable: a later finite accept succeeds.
    let (accepted_rx, acceptor) = spawn_single_acceptor(server);
    let mut client = Channel::connect(&endpoint, TIMEOUT).unwrap();
    let mut established = accepted_rx
        .recv_timeout(TIMEOUT)
        .expect("accepted channel forwarded");
    acceptor.join().unwrap();
    ping_pong(&mut client, &mut established, 12, b"ping", b"pong");
}

#[test]
fn ghost_preaccept_disconnect_listener_survives() {
    let endpoint = unique_endpoint("ghost");
    let server = vectoripc::Server::bind(&endpoint).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let fatal: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (tx, rx) = mpsc::channel::<Channel>();

    let stop_thread = Arc::clone(&stop);
    let fatal_thread = Arc::clone(&fatal);
    let acceptor = std::thread::spawn(move || {
        let mut server = server;
        while !stop_thread.load(Ordering::Relaxed) {
            match server.accept(Duration::from_millis(200)) {
                Ok(channel) => {
                    if tx.send(channel).is_err() {
                        break;
                    }
                }
                Err(e) if e.is_timeout() => continue,
                // Narrow recovery (canonical semantics): the native
                // layer resets its listener instance before reporting
                // a pre-accept disconnect as PeerClosed/Accept, so
                // accepting again is safe. Anything else is fatal
                // to this loop and recorded, never silently retried.
                Err(Error::Transport(te))
                    if te.status() == Status::PeerClosed && te.phase() == Phase::Accept =>
                {
                    continue;
                }
                Err(e) => {
                    *fatal_thread.lock().unwrap() = Some(e.to_string());
                    break;
                }
            }
        }
        // Server dropped here, after the accept loop returned.
    });

    // Ghost client: connects to the pending instance, disconnects
    // before/without any frame — the pre-accept disconnect case.
    let ghost = Channel::connect(&endpoint, TIMEOUT).expect("ghost connect");
    drop(ghost);
    std::thread::sleep(Duration::from_millis(150));

    // Healthy client must still be served by the same listener.
    let mut healthy = Channel::connect(&endpoint, TIMEOUT).expect("healthy connect");
    healthy
        .send(&Message::request(OP, 21).unwrap(), b"alive", TIMEOUT)
        .unwrap();

    // Forwarded server channels may include the dead ghost channel;
    // probe each with bounded waits until the healthy one answers.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut healthy_served = false;
    while !healthy_served && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(mut channel) => {
                let probe_deadline = Instant::now() + Duration::from_millis(700);
                while Instant::now() < probe_deadline && channel.is_open() {
                    match channel.wait_readable(Duration::from_millis(100)) {
                        Ok(()) => {
                            let mut buf = [0u8; 64];
                            if let Ok((header, payload)) = channel.receive(&mut buf, TIMEOUT) {
                                if payload == b"alive" {
                                    channel
                                        .send(
                                            &Message::response(OP, header.correlation_id())
                                                .unwrap(),
                                            b"still-alive",
                                            TIMEOUT,
                                        )
                                        .unwrap();
                                    healthy_served = true;
                                }
                            }
                            break;
                        }
                        Err(e) if e.is_timeout() => continue,
                        Err(_) => break,
                    }
                }
                // Dropped here if dead/not healthy; channel-local only.
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    assert!(
        healthy_served,
        "healthy client served after ghost disconnect"
    );

    let mut buf = [0u8; 64];
    let (header, payload) = healthy.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), 21);
    assert_eq!(payload, b"still-alive");

    // Join-before-drop: stop the accept loop, join the worker (which
    // drops Server), then the endpoint must be rebindable — no leaked
    // listener handle or worker keeps it occupied.
    stop.store(true, Ordering::Relaxed);
    acceptor.join().unwrap();
    assert!(
        fatal.lock().unwrap().is_none(),
        "no fatal accept error may be recorded: {:?}",
        fatal.lock().unwrap()
    );
    let _rebound = vectoripc::Server::bind(&endpoint).expect("rebind after acceptor join + drop");
}

#[test]
fn create_destroy_cycles_leave_no_leaked_listener() {
    let endpoint = unique_endpoint("cycles");
    for cycle in 0..8u64 {
        let server = vectoripc::Server::bind(&endpoint)
            .unwrap_or_else(|e| panic!("cycle {cycle} bind leaked listener: {e}"));
        let (accepted_rx, acceptor) = spawn_single_acceptor(server);
        let mut client = Channel::connect(&endpoint, TIMEOUT)
            .unwrap_or_else(|e| panic!("cycle {cycle} connect: {e}"));
        let mut established = accepted_rx
            .recv_timeout(TIMEOUT)
            .expect("accepted channel forwarded");
        acceptor.join().unwrap();
        ping_pong(
            &mut client,
            &mut established,
            30 + cycle,
            format!("cycle-{cycle}").as_bytes(),
            b"ok",
        );
        // client + established dropped at iteration end; server was
        // already dropped by the joined acceptor thread.
    }
    // Final bind proves every cycle released the endpoint.
    let _final = vectoripc::Server::bind(&endpoint).expect("final rebind after cycles");
}

#[test]
fn split_drop_one_end_neither_destroys_nor_cancels_other() {
    let endpoint = unique_endpoint("splitdrop");
    let server = vectoripc::Server::bind(&endpoint).unwrap();
    let (accepted_rx, acceptor) = spawn_single_acceptor(server);
    let client = Channel::connect(&endpoint, TIMEOUT).unwrap();
    let mut server_channel = accepted_rx
        .recv_timeout(TIMEOUT)
        .expect("accepted channel forwarded");
    acceptor.join().unwrap();

    let (reader, mut writer) = client.split();
    // Dropping the Reader end must NOT destroy the shared native
    // channel: the Writer still owns an Arc to the same handle.
    drop(reader);
    writer
        .send(&Message::request(OP, 41).unwrap(), b"via-writer", TIMEOUT)
        .unwrap();

    let mut buf = [0u8; 64];
    let (header, payload) = server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), 41);
    assert_eq!(payload, b"via-writer");
    assert!(writer.is_open(), "channel survives one-end drop");

    // Dropping the last client end closes the native channel; the
    // server side observes terminal close on its bounded waits.
    drop(writer);
    let deadline = Instant::now() + Duration::from_secs(5);
    while server_channel.is_open() {
        assert!(Instant::now() < deadline, "peer close not observed in 5s");
        match server_channel.wait_readable(Duration::from_millis(100)) {
            Ok(()) => panic!("no further data expected after client drop"),
            Err(e) if e.is_timeout() => continue,
            Err(_) => break,
        }
    }
    assert!(!server_channel.is_open());
}
