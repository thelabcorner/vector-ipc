//! Minimal ping/pong over a real VectorIPC pipe.
//!
//! Run with: `cargo run --example ping_pong`
//! Binds `rsdk-example-ping`, connects from the same process,
//! exchanges one request/response, and exits.

use std::time::Duration;

use vectoripc::{Channel, Endpoint, Message, Server};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let endpoint = Endpoint::new("rsdk-example-ping")?;
    let mut server = Server::bind(&endpoint)?;

    let client_thread = std::thread::spawn(
        move || -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
            let endpoint = Endpoint::new("rsdk-example-ping")?;
            let mut client = Channel::connect(&endpoint, Duration::from_secs(5))?;
            client.send(
                &Message::request(0x100, 1)?,
                b"ping",
                Duration::from_secs(5),
            )?;
            let mut buf = [0u8; 64];
            let (header, payload) = client.receive(&mut buf, Duration::from_secs(5))?;
            assert_eq!(header.correlation_id(), 1);
            Ok(String::from_utf8(payload.to_vec())?)
        },
    );

    let mut accepted = server.accept(Duration::from_secs(5))?;
    let mut buf = [0u8; 64];
    let (header, payload) = accepted.receive(&mut buf, Duration::from_secs(5))?;
    assert_eq!(payload, b"ping");
    accepted.send(
        &Message::response(0x100, header.correlation_id())?,
        b"pong",
        Duration::from_secs(5),
    )?;

    let reply = client_thread.join().expect("client thread panicked")?;
    assert_eq!(reply, "pong");
    println!(
        "ping_pong ok: client received {reply:?} from peer pid {}",
        accepted.peer_pid()
    );
    Ok(())
}
