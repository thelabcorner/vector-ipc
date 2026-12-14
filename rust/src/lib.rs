//! Safe, idiomatic Rust SDK over the VectorIPC C ABI v1 (`VIPC/1.0`).
//!
//! This crate is a thin ownership layer over `vectoripc-sys`. It adds
//! no wire format of its own: the 32-byte little-endian envelope,
//! frame validation, and all pipe I/O remain in the canonical native
//! implementation, and header encode/decode delegate to
//! `vipc_protocol_encode`/`vipc_protocol_decode`. Payloads are opaque
//! bytes; operation IDs (`>= 0x100`) and correlation IDs belong to the
//! application, exactly as in the C and C++17 surfaces.
//!
//! # Threading and lifecycle model
//!
//! The native contract permits at most one concurrent reader-side
//! operation (`receive` *or* `wait_readable`) and one concurrent
//! writer (`send`) per channel, and destruction must never race an
//! in-flight operation. The safe types make that shape structural:
//!
//! * [`Server::accept`] takes `&mut self` (single acceptor; no
//!   concurrent accept, and no drop while an accept is borrowed).
//! * [`Channel`] operations take `&mut self`; [`Channel::split`]
//!   yields exactly one [`Reader`] and one [`Writer`] sharing one
//!   native channel — move them to two threads for full duplex.
//! * Handles are destroyed by `Drop` only when no operation can be
//!   in flight (unique ownership / last split end).
//!
//! The SDK is synchronous and blocking. It spawns no threads, queues,
//! or async runtime; products place channels on explicit bounded
//! worker threads. Every operation takes a finite
//! [`std::time::Duration`] timeout (checked, `<= 24h`); there is no
//! unbounded-wait API.
//!
//! Ownership is move-based, so the concurrency rules are also
//! compile-time rules. This must not compile (channel moved into
//! `split`, then used again):
//!
//! ```compile_fail
//! # fn split_twice(channel: vectoripc::Channel) {
//! let (_reader, _writer) = channel.split();
//! let _ = channel.is_open();
//! # }
//! ```
//!
//! And a shared `&Channel` cannot be sent to another thread
//! (the ends are deliberately `!Sync`; move ownership instead):
//!
//! ```compile_fail
//! # fn share(channel: &vectoripc::Channel) {
//! # let _ = std::thread::spawn(move || { let _ = channel.is_open(); });
//! # }
//! ```
//!
//! # Security model (what the transport does and does not prove)
//!
//! On Windows the native server uses a current-user-only DACL,
//! `PIPE_REJECT_REMOTE_CLIENTS`, and a per-session pipe name
//! `\\.\pipe\VectorIPC.{sessionId}.{endpoint}`; clients open with
//! `SECURITY_IDENTIFICATION`. That authenticates *same user, same
//! session* only: there is no peer SID/image check and no application
//! token in the transport. [`Endpoint`] values are public product
//! names (ASCII token grammar, 1..=80 chars) — never embed secrets in
//! them. Applications that need stronger peer authentication must
//! run their own handshake in the payload (as Task's agent bridge
//! does with its per-enable token) and may use
//! [`Channel::peer_pid`]/[`Channel::peer_session_id`] as telemetry.
//!
//! # Errors: transport vs application
//!
//! Native failures surface as [`Error::Transport`] with the exact
//! `(status, phase, platform_code)` triple. Application-level
//! failures are payloads carrying [`MessageFlags::ERROR`] on a
//! well-formed frame — a different domain that callers interpret
//! themselves. Timeout semantics differ by operation and are
//! documented per method: a `wait_readable` timeout leaves the
//! channel synchronized, while a framed `receive` timeout poisons it.

mod channel;
mod deadline;
mod endpoint;
mod error;
mod message;
mod server;

pub use channel::{Channel, Reader, Writer};
pub use deadline::Deadline;
pub use endpoint::Endpoint;
pub use error::{Error, Phase, ProtocolStatus, Status, TransportError};
pub use message::{
    decode_header, encode_header, Message, MessageFlags, MessageHeader, MessageKind, OperationId,
};
pub use server::Server;

/// Native ABI version this SDK was built against (`VIPC_ABI_VERSION`).
pub const ABI_VERSION: u32 = vectoripc_sys::VIPC_ABI_VERSION;
/// Wire major version (`VIPC/1.0`).
pub const WIRE_MAJOR: u32 = vectoripc_sys::VIPC_WIRE_MAJOR;
/// Wire minor version (`VIPC/1.0`).
pub const WIRE_MINOR: u32 = vectoripc_sys::VIPC_WIRE_MINOR;
/// Fixed wire header size in bytes.
pub const WIRE_HEADER_SIZE: usize = vectoripc_sys::VIPC_WIRE_HEADER_SIZE as usize;
/// Hard native payload ceiling in bytes (16 MiB). Products should
/// configure substantially smaller limits; the SDK never allocates
/// this amount from an untrusted header.
pub const MAX_PAYLOAD_BYTES: u32 = vectoripc_sys::VIPC_MAX_PAYLOAD_BYTES;
/// First application-owned operation ID; `0x00..=0xFF` is reserved
/// for VectorIPC control use.
pub const APP_OPERATION_MIN: u32 = vectoripc_sys::VIPC_APP_OPERATION_MIN;
/// Maximum endpoint token length in characters.
pub const ENDPOINT_MAX: usize = vectoripc_sys::VIPC_ENDPOINT_MAX as usize;
/// Largest finite per-operation timeout the native library accepts.
pub const TIMEOUT_MAX_MS: u32 = vectoripc_sys::VIPC_TIMEOUT_MAX_MS;

const _: () = {
    assert!(core::mem::size_of::<vectoripc_sys::vipc_message>() == 24);
    assert!(core::mem::size_of::<vectoripc_sys::vipc_error>() == 12);
    assert!(WIRE_HEADER_SIZE == 32);
    assert!(MAX_PAYLOAD_BYTES == 16 * 1024 * 1024);
    assert!(APP_OPERATION_MIN == 0x100);
};

/// Returns the ABI version reported by the linked native library.
#[must_use]
pub fn abi_version() -> u32 {
    // SAFETY: pure accessor in the native library; no arguments.
    unsafe { vectoripc_sys::vipc_abi_version() }
}

/// Fails with [`Error::AbiMismatch`] unless the linked native library
/// reports [`ABI_VERSION`]. Checked automatically by
/// [`Server::bind`] and [`Channel::connect`].
pub fn ensure_abi_version() -> Result<(), Error> {
    let actual = abi_version();
    if actual == ABI_VERSION {
        Ok(())
    } else {
        Err(Error::AbiMismatch {
            expected: ABI_VERSION,
            actual,
        })
    }
}
