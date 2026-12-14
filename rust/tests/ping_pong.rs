//! End-to-end tests over the real native Windows named-pipe transport.
//!
//! Each test uses a unique endpoint token (`rsdk<pid>-<n>-<tag>`) so
//! parallel test execution cannot collide. Servers accept on a
//! dedicated thread (the intended product shape); small-payload
//! exchanges then alternate deterministically.
#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use vectoripc::{Channel, Endpoint, Error, Message, MessageFlags, MessageKind, Phase, Status};

static COUNTER: AtomicU32 = AtomicU32::new(0);
const OP: u32 = 0x100;
const TIMEOUT: Duration = Duration::from_secs(5);

fn unique_endpoint(tag: &str) -> Endpoint {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    Endpoint::new(&format!("rsdk{}-{}-{}", std::process::id(), n, tag))
        .expect("test endpoint grammar")
}

struct TestServer {
    endpoint: Endpoint,
    accepted: mpsc::Receiver<Channel>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(endpoint: Endpoint, expected_accepts: usize) -> Self {
        let server = vectoripc::Server::bind(&endpoint).expect("bind test server");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let (tx, accepted) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut server = server;
            let mut got = 0usize;
            while got < expected_accepts {
                if stop_thread.load(Ordering::Relaxed) {
                    break;
                }
                match server.accept(Duration::from_millis(100)) {
                    Ok(channel) => {
                        got += 1;
                        if tx.send(channel).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.is_timeout() => continue,
                    Err(e) => panic!("accept failed unexpectedly: {e}"),
                }
            }
        });
        Self {
            endpoint,
            accepted,
            stop,
            handle: Some(handle),
        }
    }

    fn next_channel(&self) -> Channel {
        self.accepted
            .recv_timeout(Duration::from_secs(10))
            .expect("server channel within deadline")
    }

    fn connect(&self) -> Channel {
        Channel::connect(&self.endpoint, TIMEOUT).expect("client connect")
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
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

#[test]
fn sequential_ping_pong_and_zero_length() {
    let server = TestServer::start(unique_endpoint("ping"), 1);
    let mut client = server.connect();
    let mut server_channel = server.next_channel();
    assert!(client.is_open() && server_channel.is_open());
    assert_ne!(
        client.peer_pid(),
        0,
        "peer pid is creation-snapshot telemetry"
    );

    let mut buf = [0u8; 64];
    client
        .send(&Message::request(OP, 7).unwrap(), b"hello", TIMEOUT)
        .unwrap();
    let (header, payload) = server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.kind(), MessageKind::Request);
    assert_eq!(header.operation(), OP);
    assert_eq!(header.correlation_id(), 7);
    assert!(!header.is_error());
    assert_eq!(payload, b"hello");

    server_channel
        .send(
            &Message::response(OP, header.correlation_id()).unwrap(),
            b"world!",
            TIMEOUT,
        )
        .unwrap();
    let (header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.kind(), MessageKind::Response);
    assert_eq!(header.correlation_id(), 7);
    assert_eq!(payload, b"world!");

    // Zero-length payloads in both directions (no dangling-null traps).
    client
        .send(&Message::request(OP, 8).unwrap(), b"", TIMEOUT)
        .unwrap();
    let (header, payload) = server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), 8);
    assert_eq!(payload.len(), 0);
    assert_eq!(header.payload_size(), 0);
    server_channel
        .send(&Message::response(OP, 8).unwrap(), b"", TIMEOUT)
        .unwrap();
    let (_header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert!(payload.is_empty());
}

#[test]
fn split_full_duplex_reader_writer_threads() {
    let server = TestServer::start(unique_endpoint("duplex"), 1);
    let client = server.connect();
    let server_channel = server.next_channel();

    let (mut client_reader, mut client_writer) = client.split();
    let (mut server_reader, mut server_writer) = server_channel.split();

    // Server reader thread forwards requests to the test thread.
    let (request_tx, request_rx) = mpsc::channel::<(u64, Vec<u8>)>();
    let server_reader_thread = std::thread::spawn(move || {
        let mut buf = vec![0u8; 64];
        for _ in 0..2 {
            let (header, payload) = server_reader
                .receive(&mut buf, TIMEOUT)
                .expect("server receive");
            assert_eq!(header.kind(), MessageKind::Request);
            request_tx
                .send((header.correlation_id(), payload.to_vec()))
                .unwrap();
        }
        server_reader
    });

    // Client writer thread sends two requests concurrently.
    let writer_thread = std::thread::spawn(move || {
        client_writer
            .send(&Message::request(OP, 1).unwrap(), b"one", TIMEOUT)
            .unwrap();
        client_writer
            .send(&Message::request(OP, 2).unwrap(), b"two", TIMEOUT)
            .unwrap();
        client_writer
    });

    // Test thread relays replies through the server writer end.
    for _ in 0..2 {
        let (correlation, payload) = request_rx.recv_timeout(TIMEOUT).expect("forwarded request");
        let reply: Vec<u8> = payload.iter().map(|b| b.to_ascii_uppercase()).collect();
        server_writer
            .send(
                &Message::response(OP, correlation).unwrap(),
                &reply,
                TIMEOUT,
            )
            .unwrap();
    }

    let mut buf = [0u8; 64];
    let (h1, p1) = client_reader.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!((h1.correlation_id(), p1), (1, b"ONE".as_slice()));
    let (h2, p2) = client_reader.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!((h2.correlation_id(), p2), (2, b"TWO".as_slice()));

    let _ = writer_thread.join().unwrap();
    let _ = server_reader_thread.join().unwrap();
    assert!(client_reader.is_open() && server_writer.is_open());
}

#[test]
fn buffer_too_small_drains_frame_and_resyncs() {
    let server = TestServer::start(unique_endpoint("drain"), 1);
    let mut client = server.connect();
    let mut server_channel = server.next_channel();

    let big = vec![b'x'; 64];
    server_channel
        .send(&Message::event(OP, 3).unwrap(), &big, TIMEOUT)
        .unwrap();

    let mut small = [0u8; 8];
    let error = client.receive(&mut small, TIMEOUT).unwrap_err();
    match &error {
        Error::BufferTooSmall { header, capacity } => {
            assert_eq!(header.payload_size(), 64, "required size from header");
            assert_eq!(header.correlation_id(), 3);
            assert_eq!(header.operation(), OP);
            assert_eq!(*capacity, 8);
        }
        other => panic!("expected BufferTooSmall, got {other:?}"),
    }
    // Drained frame is consumed (cannot be re-received) but the
    // channel stays synchronized and open for the next frame.
    assert!(client.is_open());

    server_channel
        .send(&Message::event(OP, 4).unwrap(), b"next", TIMEOUT)
        .unwrap();
    let mut buf = [0u8; 64];
    let (header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(header.correlation_id(), 4);
    assert_eq!(payload, b"next");
}

#[test]
fn wait_readable_timeout_preserves_connection() {
    let server = TestServer::start(unique_endpoint("wait"), 1);
    let mut client = server.connect();
    let mut server_channel = server.next_channel();

    let error = client.wait_readable(Duration::from_millis(60)).unwrap_err();
    let transport = assert_transport(&error, Status::Timeout);
    assert_eq!(transport.phase(), Phase::WaitReadable);
    assert!(client.is_open(), "wait timeout must not poison/consume");

    server_channel
        .send(&Message::notify(OP, 0).unwrap(), b"ping", TIMEOUT)
        .unwrap();
    client.wait_readable(TIMEOUT).unwrap();
    let mut buf = [0u8; 16];
    let (_header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(payload, b"ping");
}

#[test]
fn receive_timeout_poisons_channel() {
    let server = TestServer::start(unique_endpoint("poison"), 1);
    let mut client = server.connect();
    let _server_channel = server.next_channel();

    let mut buf = [0u8; 16];
    let error = client
        .receive(&mut buf, Duration::from_millis(120))
        .unwrap_err();
    let transport = assert_transport(&error, Status::Timeout);
    assert_eq!(transport.phase(), Phase::ReadHeader);
    assert!(!client.is_open(), "framed receive timeout poisons");

    // Later operations fail closed as NotConnected, never panic.
    let error = client
        .send(&Message::notify(OP, 0).unwrap(), b"late", TIMEOUT)
        .unwrap_err();
    assert_transport(&error, Status::NotConnected);
}

#[test]
fn peer_close_reflects_is_open_and_reconnect_works() {
    let server = TestServer::start(unique_endpoint("reconnect"), 2);

    let first_client = server.connect();
    let mut first_server_channel = server.next_channel();
    assert!(first_server_channel.is_open());
    drop(first_client);

    // Terminal peer-close surfaces on the server side and closes it.
    let deadline = Instant::now() + Duration::from_secs(5);
    while first_server_channel.is_open() {
        assert!(Instant::now() < deadline, "peer close not observed in 5s");
        match first_server_channel.wait_readable(Duration::from_millis(50)) {
            Ok(()) => panic!("no data expected after peer close"),
            Err(e) if e.is_timeout() => continue,
            Err(_) => break,
        }
    }
    assert!(!first_server_channel.is_open());

    // Same endpoint accepts a fresh client (reconnect after drop).
    let mut second_client = server.connect();
    let mut second_server_channel = server.next_channel();
    second_client
        .send(&Message::request(OP, 5).unwrap(), b"again", TIMEOUT)
        .unwrap();
    let mut buf = [0u8; 16];
    let (_header, payload) = second_server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(payload, b"again");
    second_server_channel
        .send(&Message::response(OP, 5).unwrap(), b"ok", TIMEOUT)
        .unwrap();
    let (_header, payload) = second_client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(payload, b"ok");
}

#[test]
fn payload_ownership_and_buffer_reuse() {
    let server = TestServer::start(unique_endpoint("owner"), 1);
    let mut client = server.connect();
    let mut server_channel = server.next_channel();

    // Send completes synchronously at the kernel boundary: mutating
    // the caller buffer after send() cannot alter delivered bytes.
    let mut owned = b"AAAA".to_vec();
    client
        .send(&Message::request(OP, 1).unwrap(), &owned, TIMEOUT)
        .unwrap();
    owned.copy_from_slice(b"BBBB");
    let mut buf = [0u8; 16];
    let (_h, payload) = server_channel.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(payload, b"AAAA");

    // One reusable buffer across receives; returned slices are
    // scoped to the buffer borrow and length-exact.
    server_channel
        .send(&Message::event(OP, 1).unwrap(), b"abcdef", TIMEOUT)
        .unwrap();
    let first: String = {
        let (_h, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
        String::from_utf8(payload.to_vec()).unwrap()
    };
    assert_eq!(first, "abcdef");
    server_channel
        .send(&Message::event(OP, 2).unwrap(), b"xy", TIMEOUT)
        .unwrap();
    let (_h, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert_eq!(
        payload, b"xy",
        "slice is length-scoped, stale bytes excluded"
    );
    assert_eq!(
        &buf[2..3],
        b"c",
        "caller buffer keeps prior bytes beyond len"
    );

    // Application-error flag rides a successful transport frame.
    server_channel
        .send(
            &Message::error_response(OP, 2).unwrap(),
            b"app-error",
            TIMEOUT,
        )
        .unwrap();
    let (header, payload) = client.receive(&mut buf, TIMEOUT).unwrap();
    assert!(header.is_error());
    assert_eq!(header.flags(), MessageFlags::ERROR);
    assert_eq!(payload, b"app-error");
    assert!(client.is_open(), "app error does not poison transport");
}

#[test]
fn endpoint_in_use_surfaces_typed_status() {
    let endpoint = unique_endpoint("inuse");
    let _server = vectoripc::Server::bind(&endpoint).unwrap();
    let error = vectoripc::Server::bind(&endpoint).unwrap_err();
    let transport = assert_transport(&error, Status::EndpointInUse);
    assert_eq!(transport.phase(), Phase::Listen);
}

#[test]
fn accept_timeout_is_distinguishable_and_server_survives() {
    let endpoint = unique_endpoint("acceptto");
    let mut server = vectoripc::Server::bind(&endpoint).unwrap();
    let error = server.accept(Duration::from_millis(60)).unwrap_err();
    let transport = assert_transport(&error, Status::Timeout);
    assert_eq!(transport.phase(), Phase::Accept);
    // Server remains usable after an accept timeout (poll loop).
    let thread = std::thread::spawn(move || {
        let channel = server.accept(TIMEOUT).expect("accept after timeouts");
        assert!(channel.is_open());
        channel
    });
    let client = Channel::connect(&endpoint, TIMEOUT).unwrap();
    let accepted = thread.join().unwrap();
    assert_eq!(accepted.peer_pid(), client.peer_pid());
    assert!(accepted.peer_pid() != 0);
}
