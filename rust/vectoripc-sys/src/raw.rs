//! Raw FFI bindings for VectorIPC C ABI v1 (`VIPC/1.0`).
//!
//! This module is a thin, unsafe-by-nature `-sys` layer: it mirrors
//! `include/vectoripc/vipc.h` and `include/vectoripc/vipc_protocol.h`
//! symbol-for-symbol and constant-for-constant, and `build.rs` compiles
//! the vendored, pinned copies of those sources under `vendor/`
//! (upstream tag `v0.1.3`). It owns no protocol,
//! product, or lifecycle policy — operation IDs (`>= 0x100` are
//! application-owned), payload schemas, handshake/authentication, and
//! thread ownership all stay with the consumer, exactly as with the
//! C and C++17 surfaces.
//!
//! ABI invariants are locked at compile time below and re-verified by
//! the integration tests: `vipc_error` is 12 bytes
//! (`status=0`, `phase=4`, `platform_code=8`) and `vipc_message` is
//! 24 bytes (`kind=0`, `flags=4`, `operation=8`, `payload_size=12`,
//! `correlation_id=16`). Public scalar types are fixed-width `u32`;
//! nothing depends on C enum representation.
//!
//! The ExtendScript ExternalObject adapter is not part of this crate.
//!
//! # Lifecycle and concurrency semantics (from `vipc.h`, binding)
//!
//! - `vipc_server_accept` is single-acceptor; accepted channels may be
//!   handed to other threads and used concurrently with the accept loop.
//! - `vipc_server_destroy` must not race an in-flight
//!   `vipc_server_accept`; use a finite accept timeout to observe
//!   shutdown, let accept return, then destroy.
//! - One send and one reader-side operation may run concurrently. A
//!   receive or wait-readable call counts as the reader-side operation;
//!   overlapping reader-side calls return `VIPC_ERR_BUSY` immediately.
//! - `vipc_channel_destroy` must not race an in-flight send, receive,
//!   or wait-readable. Finite operation timeouts are the shutdown
//!   boundary: let active calls return/join before destroying.
//! - Every blocking operation takes a finite timeout
//!   (`<= VIPC_TIMEOUT_MAX_MS`); there is no unbounded wait.
//! - `vipc_channel_wait_readable` timeout is non-destructive (nothing
//!   consumed, channel open/synchronized); a definitive terminal
//!   failure closes the channel before returning. `vipc_channel_receive`
//!   timeout is destructive: the deadline expired mid-frame and the
//!   channel is poisoned, never reused.
//! - On `VIPC_ERR_BUFFER_TOO_SMALL`, VectorIPC drains the frame to
//!   preserve synchronization, sets `out_message.payload_size` to the
//!   required size and `*out_payload_size` to 0. The frame is consumed:
//!   the caller cannot retry the same payload with a larger buffer.
//!
//! String macros (`VIPC_PROTOCOL_NAME`, `VIPC_PROTOCOL_VERSION_STRING`,
//! `VIPC_VERSION_STRING`) mirror the C string literals byte-for-byte,
//! including the terminating NUL, as `&[u8]` constants.

#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_void};

// ---------------------------------------------------------------------------
// vipc_protocol.h — wire protocol VIPC/1.0
// ---------------------------------------------------------------------------

pub const VIPC_WIRE_MAJOR: u32 = 1;
pub const VIPC_WIRE_MINOR: u32 = 0;
pub const VIPC_PROTOCOL_NAME: &[u8] = b"VIPC\0";
pub const VIPC_PROTOCOL_VERSION_STRING: &[u8] = b"VIPC/1.0\0";
pub const VIPC_WIRE_HEADER_SIZE: u32 = 32;
pub const VIPC_MAX_PAYLOAD_BYTES: u32 = 16 * 1024 * 1024;
/// First application-owned operation ID. `0x00..=0xFF` is reserved.
pub const VIPC_APP_OPERATION_MIN: u32 = 0x0000_0100;

pub type vipc_message_kind = u32;
pub const VIPC_KIND_REQUEST: vipc_message_kind = 1;
pub const VIPC_KIND_RESPONSE: vipc_message_kind = 2;
pub const VIPC_KIND_NOTIFY: vipc_message_kind = 3;
pub const VIPC_KIND_EVENT: vipc_message_kind = 4;
pub const VIPC_KIND_CONTROL: vipc_message_kind = 5;

pub const VIPC_FLAG_NONE: u32 = 0;
pub const VIPC_FLAG_ERROR: u32 = 1 << 0;
pub const VIPC_FLAG_KNOWN_MASK: u32 = VIPC_FLAG_ERROR;

/// Stable ABI v1 message descriptor. This is *not* the wire header;
/// `vipc_protocol_encode`/`vipc_protocol_decode` map it explicitly
/// into the fixed 32-byte little-endian envelope.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct vipc_message {
    pub kind: vipc_message_kind,
    pub flags: u32,
    pub operation: u32,
    pub payload_size: u32,
    pub correlation_id: u64,
}

pub type vipc_protocol_status = u32;
pub const VIPC_PROTOCOL_OK: vipc_protocol_status = 0;
pub const VIPC_PROTOCOL_BAD_ARGUMENT: vipc_protocol_status = 1;
pub const VIPC_PROTOCOL_BAD_MAGIC: vipc_protocol_status = 2;
pub const VIPC_PROTOCOL_BAD_VERSION: vipc_protocol_status = 3;
pub const VIPC_PROTOCOL_BAD_HEADER_SIZE: vipc_protocol_status = 4;
pub const VIPC_PROTOCOL_BAD_KIND: vipc_protocol_status = 5;
pub const VIPC_PROTOCOL_BAD_FLAGS: vipc_protocol_status = 6;
pub const VIPC_PROTOCOL_PAYLOAD_TOO_LARGE: vipc_protocol_status = 7;

// ---------------------------------------------------------------------------
// vipc.h — C ABI v1
// ---------------------------------------------------------------------------

pub const VIPC_VERSION_MAJOR: u32 = 0;
pub const VIPC_VERSION_MINOR: u32 = 1;
pub const VIPC_VERSION_PATCH: u32 = 3;
pub const VIPC_VERSION_STRING: &[u8] = b"0.1.3\0";

pub const VIPC_ABI_VERSION: u32 = 1;
pub const VIPC_ENDPOINT_MAX: u32 = 80;
pub const VIPC_DEFAULT_PIPE_BUFFER_BYTES: u32 = 64 * 1024;
pub const VIPC_CANCEL_SETTLE_MS: u32 = 25;
pub const VIPC_TIMEOUT_MAX_MS: u32 = 24 * 60 * 60 * 1000;

pub type vipc_status = u32;
pub const VIPC_OK: vipc_status = 0;
pub const VIPC_ERR_INVALID_ARGUMENT: vipc_status = 1;
pub const VIPC_ERR_INVALID_ENDPOINT: vipc_status = 2;
pub const VIPC_ERR_OUT_OF_MEMORY: vipc_status = 3;
pub const VIPC_ERR_UNSUPPORTED: vipc_status = 4;
pub const VIPC_ERR_NOT_CONNECTED: vipc_status = 5;
pub const VIPC_ERR_BUSY: vipc_status = 6;
pub const VIPC_ERR_TIMEOUT: vipc_status = 7;
pub const VIPC_ERR_CANCEL_STUCK: vipc_status = 8;
pub const VIPC_ERR_ACCESS_DENIED: vipc_status = 9;
pub const VIPC_ERR_ENDPOINT_NOT_FOUND: vipc_status = 10;
pub const VIPC_ERR_ENDPOINT_BUSY: vipc_status = 11;
pub const VIPC_ERR_ENDPOINT_IN_USE: vipc_status = 12;
pub const VIPC_ERR_PEER_CLOSED: vipc_status = 13;
pub const VIPC_ERR_IO: vipc_status = 14;
pub const VIPC_ERR_PROTOCOL_MAGIC: vipc_status = 15;
pub const VIPC_ERR_PROTOCOL_VERSION: vipc_status = 16;
pub const VIPC_ERR_PROTOCOL_INVALID: vipc_status = 17;
pub const VIPC_ERR_PAYLOAD_TOO_LARGE: vipc_status = 18;
pub const VIPC_ERR_BUFFER_TOO_SMALL: vipc_status = 19;
pub const VIPC_ERR_INTERNAL: vipc_status = 20;

pub type vipc_phase = u32;
pub const VIPC_PHASE_NONE: vipc_phase = 0;
pub const VIPC_PHASE_ENDPOINT: vipc_phase = 1;
pub const VIPC_PHASE_SECURITY: vipc_phase = 2;
pub const VIPC_PHASE_LISTEN: vipc_phase = 3;
pub const VIPC_PHASE_ACCEPT: vipc_phase = 4;
pub const VIPC_PHASE_CONNECT: vipc_phase = 5;
pub const VIPC_PHASE_WRITE_HEADER: vipc_phase = 6;
pub const VIPC_PHASE_WRITE_PAYLOAD: vipc_phase = 7;
pub const VIPC_PHASE_READ_HEADER: vipc_phase = 8;
pub const VIPC_PHASE_READ_PAYLOAD: vipc_phase = 9;
pub const VIPC_PHASE_CANCEL: vipc_phase = 10;
pub const VIPC_PHASE_WAIT_READABLE: vipc_phase = 11;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct vipc_error {
    pub status: vipc_status,
    pub phase: vipc_phase,
    pub platform_code: u32,
}

/// Opaque server handle owned by the native library.
#[repr(C)]
pub struct vipc_server {
    _private: [u8; 0],
}

/// Opaque channel handle owned by the native library.
#[repr(C)]
pub struct vipc_channel {
    _private: [u8; 0],
}

// Compile-time ABI locks, mirroring the headers' static_asserts.
const _: () = {
    assert!(core::mem::size_of::<vipc_status>() == 4);
    assert!(core::mem::size_of::<vipc_phase>() == 4);
    assert!(core::mem::size_of::<vipc_message_kind>() == 4);
    assert!(core::mem::size_of::<vipc_protocol_status>() == 4);
    assert!(core::mem::align_of::<vipc_error>() == 4);
    assert!(core::mem::size_of::<vipc_error>() == 12);
    assert!(core::mem::offset_of!(vipc_error, status) == 0);
    assert!(core::mem::offset_of!(vipc_error, phase) == 4);
    assert!(core::mem::offset_of!(vipc_error, platform_code) == 8);
    assert!(core::mem::align_of::<vipc_message>() == 8);
    assert!(core::mem::size_of::<vipc_message>() == 24);
    assert!(core::mem::offset_of!(vipc_message, kind) == 0);
    assert!(core::mem::offset_of!(vipc_message, flags) == 4);
    assert!(core::mem::offset_of!(vipc_message, operation) == 8);
    assert!(core::mem::offset_of!(vipc_message, payload_size) == 12);
    assert!(core::mem::offset_of!(vipc_message, correlation_id) == 16);
};

// Plain `extern "C"` (not `unsafe extern`): this crate is edition 2021
// with rust-version 1.77, where `unsafe extern` blocks are unavailable.
// All items remain unsafe to call, exactly as in C.
extern "C" {
    // vipc_protocol.h
    pub fn vipc_protocol_validate(message: *const vipc_message) -> vipc_protocol_status;
    pub fn vipc_protocol_encode(
        message: *const vipc_message,
        out_header: *mut u8,
    ) -> vipc_protocol_status;
    pub fn vipc_protocol_decode(
        header: *const u8,
        out_message: *mut vipc_message,
    ) -> vipc_protocol_status;
    pub fn vipc_protocol_status_name(status: vipc_protocol_status) -> *const c_char;

    // vipc.h — status / error / endpoint
    pub fn vipc_abi_version() -> u32;
    pub fn vipc_status_name(status: vipc_status) -> *const c_char;
    pub fn vipc_phase_name(phase: vipc_phase) -> *const c_char;
    pub fn vipc_error_clear(error: *mut vipc_error);
    pub fn vipc_endpoint_is_valid(endpoint: *const c_char) -> c_int;

    // vipc.h — server lifecycle (single acceptor)
    pub fn vipc_server_create(
        endpoint: *const c_char,
        out_server: *mut *mut vipc_server,
        error: *mut vipc_error,
    ) -> vipc_status;
    pub fn vipc_server_destroy(server: *mut vipc_server);
    pub fn vipc_server_accept(
        server: *mut vipc_server,
        timeout_ms: u32,
        out_channel: *mut *mut vipc_channel,
        error: *mut vipc_error,
    ) -> vipc_status;

    // vipc.h — client connection
    pub fn vipc_client_connect(
        endpoint: *const c_char,
        timeout_ms: u32,
        out_channel: *mut *mut vipc_channel,
        error: *mut vipc_error,
    ) -> vipc_status;

    // vipc.h — channel lifecycle and framed I/O
    pub fn vipc_channel_destroy(channel: *mut vipc_channel);
    pub fn vipc_channel_is_open(channel: *const vipc_channel) -> c_int;
    pub fn vipc_channel_peer_pid(channel: *const vipc_channel) -> u32;
    pub fn vipc_channel_peer_session_id(channel: *const vipc_channel) -> u32;
    pub fn vipc_channel_wait_readable(
        channel: *mut vipc_channel,
        timeout_ms: u32,
        error: *mut vipc_error,
    ) -> vipc_status;
    pub fn vipc_channel_send(
        channel: *mut vipc_channel,
        message: *const vipc_message,
        payload: *const c_void,
        timeout_ms: u32,
        error: *mut vipc_error,
    ) -> vipc_status;
    pub fn vipc_channel_receive(
        channel: *mut vipc_channel,
        out_message: *mut vipc_message,
        payload_buffer: *mut c_void,
        payload_capacity: u32,
        out_payload_size: *mut u32,
        timeout_ms: u32,
        error: *mut vipc_error,
    ) -> vipc_status;
}
