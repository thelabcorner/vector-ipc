//! Error taxonomy: transport failures vs application failures.
//!
//! [`TransportError`] carries the native `(status, phase,
//! platform_code)` triple verbatim. Application errors are *not*
//! transport errors: they travel as payloads flagged with
//! [`crate::MessageFlags::ERROR`] inside an otherwise successful
//! frame, and products interpret them.

use std::ffi::CStr;
use std::fmt;
use std::os::raw::c_char;

/// Native `vipc_status` codes (0..=20) plus an unknown-value escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Operation succeeded.
    Ok,
    /// Bad argument (including an invalid timeout `> 24h`).
    InvalidArgument,
    /// Endpoint token failed native validation.
    InvalidEndpoint,
    /// Native allocation failure.
    OutOfMemory,
    /// Operation unsupported on this platform.
    Unsupported,
    /// Channel/server not connected (or already poisoned/closed).
    NotConnected,
    /// A conflicting operation already holds the native slot.
    Busy,
    /// Finite deadline expired before completion.
    Timeout,
    /// Cancellation could not settle.
    CancelStuck,
    /// Access denied by pipe security.
    AccessDenied,
    /// No listener at the endpoint before the connect deadline.
    EndpointNotFound,
    /// Endpoint busy (all instances occupied) at the deadline.
    EndpointBusy,
    /// Endpoint already has a listener.
    EndpointInUse,
    /// Peer closed the channel.
    PeerClosed,
    /// Platform I/O failure (`platform_code` carries the OS error).
    Io,
    /// Wire magic mismatch.
    ProtocolMagic,
    /// Wire version unsupported.
    ProtocolVersion,
    /// Malformed frame rejected by the protocol layer.
    ProtocolInvalid,
    /// Payload exceeds the native 16 MiB ceiling.
    PayloadTooLarge,
    /// Receive buffer smaller than the frame payload (frame drained).
    BufferTooSmall,
    /// Internal native failure.
    Internal,
    /// Status value outside the ABI v1 range; preserved verbatim.
    Unknown(u32),
}

impl Status {
    /// Maps a raw native status code; unknown values never panic.
    #[must_use]
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            x if x == vectoripc_sys::VIPC_OK => Self::Ok,
            x if x == vectoripc_sys::VIPC_ERR_INVALID_ARGUMENT => Self::InvalidArgument,
            x if x == vectoripc_sys::VIPC_ERR_INVALID_ENDPOINT => Self::InvalidEndpoint,
            x if x == vectoripc_sys::VIPC_ERR_OUT_OF_MEMORY => Self::OutOfMemory,
            x if x == vectoripc_sys::VIPC_ERR_UNSUPPORTED => Self::Unsupported,
            x if x == vectoripc_sys::VIPC_ERR_NOT_CONNECTED => Self::NotConnected,
            x if x == vectoripc_sys::VIPC_ERR_BUSY => Self::Busy,
            x if x == vectoripc_sys::VIPC_ERR_TIMEOUT => Self::Timeout,
            x if x == vectoripc_sys::VIPC_ERR_CANCEL_STUCK => Self::CancelStuck,
            x if x == vectoripc_sys::VIPC_ERR_ACCESS_DENIED => Self::AccessDenied,
            x if x == vectoripc_sys::VIPC_ERR_ENDPOINT_NOT_FOUND => Self::EndpointNotFound,
            x if x == vectoripc_sys::VIPC_ERR_ENDPOINT_BUSY => Self::EndpointBusy,
            x if x == vectoripc_sys::VIPC_ERR_ENDPOINT_IN_USE => Self::EndpointInUse,
            x if x == vectoripc_sys::VIPC_ERR_PEER_CLOSED => Self::PeerClosed,
            x if x == vectoripc_sys::VIPC_ERR_IO => Self::Io,
            x if x == vectoripc_sys::VIPC_ERR_PROTOCOL_MAGIC => Self::ProtocolMagic,
            x if x == vectoripc_sys::VIPC_ERR_PROTOCOL_VERSION => Self::ProtocolVersion,
            x if x == vectoripc_sys::VIPC_ERR_PROTOCOL_INVALID => Self::ProtocolInvalid,
            x if x == vectoripc_sys::VIPC_ERR_PAYLOAD_TOO_LARGE => Self::PayloadTooLarge,
            x if x == vectoripc_sys::VIPC_ERR_BUFFER_TOO_SMALL => Self::BufferTooSmall,
            x if x == vectoripc_sys::VIPC_ERR_INTERNAL => Self::Internal,
            other => Self::Unknown(other),
        }
    }

    /// The raw native status code.
    #[must_use]
    pub fn to_raw(self) -> u32 {
        match self {
            Self::Ok => vectoripc_sys::VIPC_OK,
            Self::InvalidArgument => vectoripc_sys::VIPC_ERR_INVALID_ARGUMENT,
            Self::InvalidEndpoint => vectoripc_sys::VIPC_ERR_INVALID_ENDPOINT,
            Self::OutOfMemory => vectoripc_sys::VIPC_ERR_OUT_OF_MEMORY,
            Self::Unsupported => vectoripc_sys::VIPC_ERR_UNSUPPORTED,
            Self::NotConnected => vectoripc_sys::VIPC_ERR_NOT_CONNECTED,
            Self::Busy => vectoripc_sys::VIPC_ERR_BUSY,
            Self::Timeout => vectoripc_sys::VIPC_ERR_TIMEOUT,
            Self::CancelStuck => vectoripc_sys::VIPC_ERR_CANCEL_STUCK,
            Self::AccessDenied => vectoripc_sys::VIPC_ERR_ACCESS_DENIED,
            Self::EndpointNotFound => vectoripc_sys::VIPC_ERR_ENDPOINT_NOT_FOUND,
            Self::EndpointBusy => vectoripc_sys::VIPC_ERR_ENDPOINT_BUSY,
            Self::EndpointInUse => vectoripc_sys::VIPC_ERR_ENDPOINT_IN_USE,
            Self::PeerClosed => vectoripc_sys::VIPC_ERR_PEER_CLOSED,
            Self::Io => vectoripc_sys::VIPC_ERR_IO,
            Self::ProtocolMagic => vectoripc_sys::VIPC_ERR_PROTOCOL_MAGIC,
            Self::ProtocolVersion => vectoripc_sys::VIPC_ERR_PROTOCOL_VERSION,
            Self::ProtocolInvalid => vectoripc_sys::VIPC_ERR_PROTOCOL_INVALID,
            Self::PayloadTooLarge => vectoripc_sys::VIPC_ERR_PAYLOAD_TOO_LARGE,
            Self::BufferTooSmall => vectoripc_sys::VIPC_ERR_BUFFER_TOO_SMALL,
            Self::Internal => vectoripc_sys::VIPC_ERR_INTERNAL,
            Self::Unknown(raw) => raw,
        }
    }

    /// True only for [`Status::Ok`].
    #[must_use]
    pub fn is_ok(self) -> bool {
        self == Self::Ok
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&status_name(self.to_raw()))
    }
}

/// Native `vipc_phase` codes (0..=11) plus an unknown-value escape:
/// which stage of an operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No phase (cleared / not applicable).
    None,
    /// Endpoint validation/name construction.
    Endpoint,
    /// Security descriptor / pipe creation.
    Security,
    /// Listening setup.
    Listen,
    /// Accepting a connection.
    Accept,
    /// Connecting to a server.
    Connect,
    /// Writing the frame header.
    WriteHeader,
    /// Writing the payload.
    WritePayload,
    /// Reading the frame header.
    ReadHeader,
    /// Reading/draining the payload.
    ReadPayload,
    /// Cancellation settle.
    Cancel,
    /// Waiting for readability.
    WaitReadable,
    /// Phase value outside the ABI v1 range; preserved verbatim.
    Unknown(u32),
}

impl Phase {
    /// Maps a raw native phase code; unknown values never panic.
    #[must_use]
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            x if x == vectoripc_sys::VIPC_PHASE_NONE => Self::None,
            x if x == vectoripc_sys::VIPC_PHASE_ENDPOINT => Self::Endpoint,
            x if x == vectoripc_sys::VIPC_PHASE_SECURITY => Self::Security,
            x if x == vectoripc_sys::VIPC_PHASE_LISTEN => Self::Listen,
            x if x == vectoripc_sys::VIPC_PHASE_ACCEPT => Self::Accept,
            x if x == vectoripc_sys::VIPC_PHASE_CONNECT => Self::Connect,
            x if x == vectoripc_sys::VIPC_PHASE_WRITE_HEADER => Self::WriteHeader,
            x if x == vectoripc_sys::VIPC_PHASE_WRITE_PAYLOAD => Self::WritePayload,
            x if x == vectoripc_sys::VIPC_PHASE_READ_HEADER => Self::ReadHeader,
            x if x == vectoripc_sys::VIPC_PHASE_READ_PAYLOAD => Self::ReadPayload,
            x if x == vectoripc_sys::VIPC_PHASE_CANCEL => Self::Cancel,
            x if x == vectoripc_sys::VIPC_PHASE_WAIT_READABLE => Self::WaitReadable,
            other => Self::Unknown(other),
        }
    }

    /// The raw native phase code.
    #[must_use]
    pub fn to_raw(self) -> u32 {
        match self {
            Self::None => vectoripc_sys::VIPC_PHASE_NONE,
            Self::Endpoint => vectoripc_sys::VIPC_PHASE_ENDPOINT,
            Self::Security => vectoripc_sys::VIPC_PHASE_SECURITY,
            Self::Listen => vectoripc_sys::VIPC_PHASE_LISTEN,
            Self::Accept => vectoripc_sys::VIPC_PHASE_ACCEPT,
            Self::Connect => vectoripc_sys::VIPC_PHASE_CONNECT,
            Self::WriteHeader => vectoripc_sys::VIPC_PHASE_WRITE_HEADER,
            Self::WritePayload => vectoripc_sys::VIPC_PHASE_WRITE_PAYLOAD,
            Self::ReadHeader => vectoripc_sys::VIPC_PHASE_READ_HEADER,
            Self::ReadPayload => vectoripc_sys::VIPC_PHASE_READ_PAYLOAD,
            Self::Cancel => vectoripc_sys::VIPC_PHASE_CANCEL,
            Self::WaitReadable => vectoripc_sys::VIPC_PHASE_WAIT_READABLE,
            Self::Unknown(raw) => raw,
        }
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&phase_name(self.to_raw()))
    }
}

/// Native protocol-layer status codes (0..=7) from
/// `vipc_protocol_*`, plus an unknown-value escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolStatus {
    /// Header valid.
    Ok,
    /// Null/invalid argument to a protocol function.
    BadArgument,
    /// Magic is not `VIPC`.
    BadMagic,
    /// Major/minor version unsupported.
    BadVersion,
    /// Header size field is not 32.
    BadHeaderSize,
    /// Message kind outside 1..=5.
    BadKind,
    /// Unknown flag bits set (only `ERROR` is defined in wire v1).
    BadFlags,
    /// Payload size above the 16 MiB ceiling.
    PayloadTooLarge,
    /// Status value outside the wire v1 range; preserved verbatim.
    Unknown(u32),
}

impl ProtocolStatus {
    /// Maps a raw protocol status code; unknown values never panic.
    #[must_use]
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            x if x == vectoripc_sys::VIPC_PROTOCOL_OK => Self::Ok,
            x if x == vectoripc_sys::VIPC_PROTOCOL_BAD_ARGUMENT => Self::BadArgument,
            x if x == vectoripc_sys::VIPC_PROTOCOL_BAD_MAGIC => Self::BadMagic,
            x if x == vectoripc_sys::VIPC_PROTOCOL_BAD_VERSION => Self::BadVersion,
            x if x == vectoripc_sys::VIPC_PROTOCOL_BAD_HEADER_SIZE => Self::BadHeaderSize,
            x if x == vectoripc_sys::VIPC_PROTOCOL_BAD_KIND => Self::BadKind,
            x if x == vectoripc_sys::VIPC_PROTOCOL_BAD_FLAGS => Self::BadFlags,
            x if x == vectoripc_sys::VIPC_PROTOCOL_PAYLOAD_TOO_LARGE => Self::PayloadTooLarge,
            other => Self::Unknown(other),
        }
    }

    /// The raw protocol status code.
    #[must_use]
    pub fn to_raw(self) -> u32 {
        match self {
            Self::Ok => vectoripc_sys::VIPC_PROTOCOL_OK,
            Self::BadArgument => vectoripc_sys::VIPC_PROTOCOL_BAD_ARGUMENT,
            Self::BadMagic => vectoripc_sys::VIPC_PROTOCOL_BAD_MAGIC,
            Self::BadVersion => vectoripc_sys::VIPC_PROTOCOL_BAD_VERSION,
            Self::BadHeaderSize => vectoripc_sys::VIPC_PROTOCOL_BAD_HEADER_SIZE,
            Self::BadKind => vectoripc_sys::VIPC_PROTOCOL_BAD_KIND,
            Self::BadFlags => vectoripc_sys::VIPC_PROTOCOL_BAD_FLAGS,
            Self::PayloadTooLarge => vectoripc_sys::VIPC_PROTOCOL_PAYLOAD_TOO_LARGE,
            Self::Unknown(raw) => raw,
        }
    }
}

impl fmt::Display for ProtocolStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "protocol error {}", protocol_status_name(self.to_raw()))
    }
}

fn status_name(raw: u32) -> String {
    // SAFETY: native name functions return NUL-terminated string
    // literals; copied immediately under the null guard.
    let ptr = unsafe { vectoripc_sys::vipc_status_name(raw) };
    c_str_string(ptr)
}

fn phase_name(raw: u32) -> String {
    // SAFETY: see `status_name`.
    let ptr = unsafe { vectoripc_sys::vipc_phase_name(raw) };
    c_str_string(ptr)
}

fn protocol_status_name(raw: u32) -> String {
    // SAFETY: see `status_name`.
    let ptr = unsafe { vectoripc_sys::vipc_protocol_status_name(raw) };
    c_str_string(ptr)
}

fn c_str_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return "unknown".to_owned();
    }
    // SAFETY: caller guarantees a NUL-terminated native literal.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// A native transport failure with its exact diagnostic triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportError {
    status: Status,
    phase: Phase,
    platform_code: u32,
}

impl TransportError {
    /// Builds a transport error from its parts (mostly for tests and
    /// product-side mapping; SDK operations construct it from the
    /// native `vipc_error` out-parameter).
    #[must_use]
    pub const fn new(status: Status, phase: Phase, platform_code: u32) -> Self {
        Self {
            status,
            phase,
            platform_code,
        }
    }

    pub(crate) fn from_native(error: &vectoripc_sys::vipc_error) -> Self {
        Self {
            status: Status::from_raw(error.status),
            phase: Phase::from_raw(error.phase),
            platform_code: error.platform_code,
        }
    }

    /// Native status code.
    #[must_use]
    pub const fn status(&self) -> Status {
        self.status
    }

    /// Operation phase that failed.
    #[must_use]
    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// Platform (OS) error code reported by the native layer, or 0
    /// when the failure is purely protocol/argument level.
    #[must_use]
    pub const fn platform_code(&self) -> u32 {
        self.platform_code
    }

    /// True when the finite deadline expired.
    #[must_use]
    pub fn is_timeout(&self) -> bool {
        self.status == Status::Timeout
    }

    /// True when a conflicting reader/writer slot was occupied.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.status == Status::Busy
    }

    /// True when the peer is gone / channel is no longer usable.
    #[must_use]
    pub fn is_disconnected(&self) -> bool {
        matches!(
            self.status,
            Status::NotConnected | Status::PeerClosed | Status::Io
        )
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "transport error {} (status {}, phase {}, platform_code {})",
            c_str_string(unsafe { vectoripc_sys::vipc_status_name(self.status.to_raw()) }),
            self.status.to_raw(),
            self.phase,
            self.platform_code
        )
    }
}

impl std::error::Error for TransportError {}

/// Top-level SDK error.
#[derive(Debug)]
pub enum Error {
    /// Native transport failure; see [`TransportError`].
    Transport(TransportError),
    /// Receive buffer was smaller than a valid frame's payload. The
    /// native layer has already *drained and consumed* that frame:
    /// it cannot be re-received, but the channel stays synchronized
    /// for the next frame. `header.payload_size` is the required
    /// size; the SDK never allocates it from the untrusted header —
    /// grow your own bounded buffer only under product policy.
    BufferTooSmall {
        /// Header of the drained frame (payload_size = required).
        header: crate::MessageHeader,
        /// Capacity of the buffer that was too small.
        capacity: u32,
    },
    /// Endpoint token failed native validation.
    InvalidEndpoint,
    /// Timeout `Duration` exceeds the native 24h finite maximum.
    InvalidTimeout,
    /// A previously computed [`crate::Deadline`] has expired.
    DeadlineExpired,
    /// Message kind raw value outside 1..=5 (fail-closed).
    InvalidKind(u32),
    /// Flag bits outside the wire-v1 known mask (only `ERROR`).
    InvalidFlags(u32),
    /// Operation ID outside its kind's documented range
    /// (control `< 0x100`, application `>= 0x100`).
    InvalidOperation(u32),
    /// Payload larger than the configured/native ceiling.
    PayloadTooLarge {
        /// Offending payload size in bytes.
        size: u32,
        /// Ceiling that was exceeded, in bytes.
        max: u32,
    },
    /// Protocol header encode/decode/validate failure.
    Protocol(ProtocolStatus),
    /// Linked native library reports a different ABI version.
    AbiMismatch {
        /// ABI version this SDK expects.
        expected: u32,
        /// ABI version reported by the native library.
        actual: u32,
    },
}

impl Error {
    /// The underlying transport error, if this is one.
    #[must_use]
    pub const fn as_transport(&self) -> Option<&TransportError> {
        match self {
            Self::Transport(e) => Some(e),
            _ => None,
        }
    }

    /// True for native deadline expiry at any phase.
    #[must_use]
    pub fn is_timeout(&self) -> bool {
        self.as_transport().is_some_and(TransportError::is_timeout)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "{e}"),
            Self::BufferTooSmall { header, capacity } => write!(
                f,
                "receive buffer too small: required {} bytes, capacity {capacity} bytes (frame drained and consumed)",
                header.payload_size()
            ),
            Self::InvalidEndpoint => f.write_str("invalid endpoint token"),
            Self::InvalidTimeout => {
                f.write_str("timeout exceeds the native 24h finite maximum")
            }
            Self::DeadlineExpired => f.write_str("deadline expired"),
            Self::InvalidKind(raw) => write!(f, "invalid message kind {raw}"),
            Self::InvalidFlags(raw) => write!(f, "unknown message flags {raw:#x}"),
            Self::InvalidOperation(raw) => {
                write!(f, "operation {raw:#x} outside its kind's range")
            }
            Self::PayloadTooLarge { size, max } => {
                write!(f, "payload {size} bytes exceeds maximum {max} bytes")
            }
            Self::Protocol(status) => write!(f, "{status}"),
            Self::AbiMismatch { expected, actual } => write!(
                f,
                "ABI version mismatch: expected {expected}, native reports {actual}"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TransportError> for Error {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

pub(crate) fn check_status(
    status: vectoripc_sys::vipc_status,
    error: &vectoripc_sys::vipc_error,
) -> Result<(), Error> {
    if status == vectoripc_sys::VIPC_OK {
        Ok(())
    } else {
        Err(Error::Transport(TransportError::from_native(error)))
    }
}
