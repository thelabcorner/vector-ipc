//! Wire message descriptors.
//!
//! The 32-byte little-endian envelope is defined once by the native
//! protocol (`vipc_protocol_encode`/`vipc_protocol_decode`); this
//! module only wraps the in-memory descriptor values in validated
//! Rust types and delegates encoding to the native implementation.
//! There is deliberately no independent Rust reimplementation of
//! the wire format.

use crate::{Error, ProtocolStatus, APP_OPERATION_MIN, MAX_PAYLOAD_BYTES, WIRE_HEADER_SIZE};

/// Message kind (`vipc_message_kind`). Values 0 and `> 5` are
/// invalid in wire v1 and rejected fail-closed on decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum MessageKind {
    /// Expects a correlated response.
    Request = vectoripc_sys::VIPC_KIND_REQUEST,
    /// Result for a request; repeats its correlation ID.
    Response = vectoripc_sys::VIPC_KIND_RESPONSE,
    /// Fire-and-forget notification.
    Notify = vectoripc_sys::VIPC_KIND_NOTIFY,
    /// Unsolicited event, normally helper to client.
    Event = vectoripc_sys::VIPC_KIND_EVENT,
    /// Transport/runtime control plane reserved by VectorIPC.
    Control = vectoripc_sys::VIPC_KIND_CONTROL,
}

impl MessageKind {
    /// Raw native kind value.
    #[must_use]
    pub const fn to_raw(self) -> u32 {
        self as u32
    }
}

impl TryFrom<u32> for MessageKind {
    type Error = Error;

    fn try_from(raw: u32) -> Result<Self, Self::Error> {
        match raw {
            x if x == vectoripc_sys::VIPC_KIND_REQUEST => Ok(Self::Request),
            x if x == vectoripc_sys::VIPC_KIND_RESPONSE => Ok(Self::Response),
            x if x == vectoripc_sys::VIPC_KIND_NOTIFY => Ok(Self::Notify),
            x if x == vectoripc_sys::VIPC_KIND_EVENT => Ok(Self::Event),
            x if x == vectoripc_sys::VIPC_KIND_CONTROL => Ok(Self::Control),
            other => Err(Error::InvalidKind(other)),
        }
    }
}

impl std::fmt::Display for MessageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Notify => "notify",
            Self::Event => "event",
            Self::Control => "control",
        })
    }
}

/// Transport-level message flags. Wire v1 defines only
/// [`MessageFlags::ERROR`]; all other bits are reserved and a strict
/// decoder rejects them rather than guessing semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageFlags(u32);

impl MessageFlags {
    /// No flags.
    pub const NONE: Self = Self(vectoripc_sys::VIPC_FLAG_NONE);
    /// Payload is an application-level error result, not a transport
    /// failure.
    pub const ERROR: Self = Self(vectoripc_sys::VIPC_FLAG_ERROR);

    /// Strict construction: unknown bits are rejected.
    ///
    /// # Errors
    /// [`Error::InvalidFlags`] for any bit outside the known mask.
    pub const fn from_bits(raw: u32) -> Result<Self, Error> {
        if raw & !vectoripc_sys::VIPC_FLAG_KNOWN_MASK == 0 {
            Ok(Self(raw))
        } else {
            Err(Error::InvalidFlags(raw))
        }
    }

    /// Raw flag bits.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// True when no flags are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == vectoripc_sys::VIPC_FLAG_NONE
    }

    /// True when the application-error flag is set.
    #[must_use]
    pub const fn is_error(self) -> bool {
        self.0 & vectoripc_sys::VIPC_FLAG_ERROR != 0
    }

    /// Returns flags with the given bits added.
    #[must_use]
    pub const fn with(self, flags: Self) -> Self {
        Self(self.0 | flags.0)
    }

    /// Returns flags with the given bits removed.
    #[must_use]
    pub const fn without(self, flags: Self) -> Self {
        Self(self.0 & !flags.0)
    }
}

impl Default for MessageFlags {
    fn default() -> Self {
        Self::NONE
    }
}

/// Product-defined operation ID.
///
/// `0x0000_0000..=0x0000_00FF` are reserved for VectorIPC control
/// use; `0x0000_0100..=` are application-defined. VectorIPC itself
/// assigns no application operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OperationId(u32);

impl OperationId {
    /// Creates an application operation ID (`>= 0x100`).
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] below [`APP_OPERATION_MIN`].
    pub const fn new_app(raw: u32) -> Result<Self, Error> {
        if raw >= APP_OPERATION_MIN {
            Ok(Self(raw))
        } else {
            Err(Error::InvalidOperation(raw))
        }
    }

    /// Creates a control operation ID (`< 0x100`, reserved range).
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] at or above [`APP_OPERATION_MIN`].
    pub const fn new_control(raw: u32) -> Result<Self, Error> {
        if raw < APP_OPERATION_MIN {
            Ok(Self(raw))
        } else {
            Err(Error::InvalidOperation(raw))
        }
    }

    /// Wraps a transported raw value without range guarantees.
    /// Used for received headers; call
    /// [`MessageHeader::validate`] / kind-range checks before
    /// dispatching on it.
    #[must_use]
    pub const fn from_raw_unchecked(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw operation value.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl std::fmt::Display for OperationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

pub(crate) const fn validate_operation(kind: MessageKind, operation: u32) -> Result<(), Error> {
    match kind {
        MessageKind::Control => {
            if operation < APP_OPERATION_MIN {
                Ok(())
            } else {
                Err(Error::InvalidOperation(operation))
            }
        }
        _ => {
            if operation >= APP_OPERATION_MIN {
                Ok(())
            } else {
                Err(Error::InvalidOperation(operation))
            }
        }
    }
}

/// A message to send: header fields except payload size, which is
/// derived from the payload slice at send time — a forged or stale
/// payload size is unrepresentable in this API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    kind: MessageKind,
    flags: MessageFlags,
    operation: OperationId,
    correlation_id: u64,
}

impl Message {
    /// Creates a message, validating the operation range for `kind`.
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if a control-kind operation is
    /// `>= 0x100` or a non-control operation is `< 0x100`.
    pub fn new(
        kind: MessageKind,
        operation: OperationId,
        correlation_id: u64,
    ) -> Result<Self, Error> {
        validate_operation(kind, operation.get())?;
        Ok(Self {
            kind,
            flags: MessageFlags::NONE,
            operation,
            correlation_id,
        })
    }

    /// A request expecting a correlated response.
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if `operation < 0x100`.
    pub fn request(operation: u32, correlation_id: u64) -> Result<Self, Error> {
        Self::new(
            MessageKind::Request,
            OperationId::new_app(operation)?,
            correlation_id,
        )
    }

    /// A successful response to a request.
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if `operation < 0x100`.
    pub fn response(operation: u32, correlation_id: u64) -> Result<Self, Error> {
        Self::new(
            MessageKind::Response,
            OperationId::new_app(operation)?,
            correlation_id,
        )
    }

    /// An application-error response (sets [`MessageFlags::ERROR`]).
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if `operation < 0x100`.
    pub fn error_response(operation: u32, correlation_id: u64) -> Result<Self, Error> {
        Ok(Self::response(operation, correlation_id)?.with_flags(MessageFlags::ERROR))
    }

    /// A fire-and-forget notification.
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if `operation < 0x100`.
    pub fn notify(operation: u32, correlation_id: u64) -> Result<Self, Error> {
        Self::new(
            MessageKind::Notify,
            OperationId::new_app(operation)?,
            correlation_id,
        )
    }

    /// An unsolicited event.
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if `operation < 0x100`.
    pub fn event(operation: u32, correlation_id: u64) -> Result<Self, Error> {
        Self::new(
            MessageKind::Event,
            OperationId::new_app(operation)?,
            correlation_id,
        )
    }

    /// A control-plane message (reserved operation range).
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] if `operation >= 0x100`.
    pub fn control(operation: u32, correlation_id: u64) -> Result<Self, Error> {
        Self::new(
            MessageKind::Control,
            OperationId::new_control(operation)?,
            correlation_id,
        )
    }

    /// Message kind.
    #[must_use]
    pub const fn kind(&self) -> MessageKind {
        self.kind
    }

    /// Transport flags.
    #[must_use]
    pub const fn flags(&self) -> MessageFlags {
        self.flags
    }

    /// Operation ID.
    #[must_use]
    pub const fn operation(&self) -> OperationId {
        self.operation
    }

    /// Correlation ID (transported, never interpreted by VectorIPC).
    #[must_use]
    pub const fn correlation_id(&self) -> u64 {
        self.correlation_id
    }

    /// Replaces the transport flags.
    #[must_use]
    pub const fn with_flags(mut self, flags: MessageFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Sets or clears the application-error flag.
    #[must_use]
    pub const fn with_error_flag(self, is_error: bool) -> Self {
        if is_error {
            self.with_flags(self.flags.with(MessageFlags::ERROR))
        } else {
            self.with_flags(self.flags.without(MessageFlags::ERROR))
        }
    }

    pub(crate) fn header(&self, payload_size: u32) -> Result<MessageHeader, Error> {
        MessageHeader::new(
            self.kind,
            self.flags,
            self.operation.get(),
            self.correlation_id,
            payload_size,
        )
    }
}

/// A received (or to-be-encoded) wire descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageHeader {
    kind: MessageKind,
    flags: MessageFlags,
    operation: u32,
    correlation_id: u64,
    payload_size: u32,
}

impl MessageHeader {
    /// Creates a header, validating operation range for `kind` and
    /// the native payload ceiling.
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] / [`Error::PayloadTooLarge`].
    pub fn new(
        kind: MessageKind,
        flags: MessageFlags,
        operation: u32,
        correlation_id: u64,
        payload_size: u32,
    ) -> Result<Self, Error> {
        validate_operation(kind, operation)?;
        if payload_size > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadTooLarge {
                size: payload_size,
                max: MAX_PAYLOAD_BYTES,
            });
        }
        Ok(Self {
            kind,
            flags,
            operation,
            correlation_id,
            payload_size,
        })
    }

    /// Re-validates all invariants (kind/flags are typed, so this
    /// chiefly re-checks operation-range and payload-ceiling).
    ///
    /// # Errors
    /// [`Error::InvalidOperation`] / [`Error::PayloadTooLarge`].
    pub fn validate(&self) -> Result<(), Error> {
        validate_operation(self.kind, self.operation)?;
        if self.payload_size > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadTooLarge {
                size: self.payload_size,
                max: MAX_PAYLOAD_BYTES,
            });
        }
        Ok(())
    }

    /// Message kind.
    #[must_use]
    pub const fn kind(&self) -> MessageKind {
        self.kind
    }

    /// Transport flags.
    #[must_use]
    pub const fn flags(&self) -> MessageFlags {
        self.flags
    }

    /// True when the application-error flag is set.
    #[must_use]
    pub const fn is_error(&self) -> bool {
        self.flags.is_error()
    }

    /// Raw transported operation value.
    #[must_use]
    pub const fn operation(&self) -> u32 {
        self.operation
    }

    /// Operation as a typed ID. Range was validated at construction;
    /// for headers built by [`MessageHeader::new`] this is always in
    /// its kind's documented range.
    #[must_use]
    pub const fn operation_id(&self) -> OperationId {
        OperationId(self.operation)
    }

    /// Correlation ID (transported verbatim).
    #[must_use]
    pub const fn correlation_id(&self) -> u64 {
        self.correlation_id
    }

    /// Payload byte count following the header.
    #[must_use]
    pub const fn payload_size(&self) -> u32 {
        self.payload_size
    }

    pub(crate) fn to_sys(self) -> vectoripc_sys::vipc_message {
        vectoripc_sys::vipc_message {
            kind: self.kind.to_raw(),
            flags: self.flags.bits(),
            operation: self.operation,
            payload_size: self.payload_size,
            correlation_id: self.correlation_id,
        }
    }

    pub(crate) fn from_sys(message: &vectoripc_sys::vipc_message) -> Result<Self, Error> {
        // Wire-faithful conversion: kind/flags/payload-cap are
        // checked fail-closed (mirroring the native decoder), but
        // the operation *range* is preserved verbatim. The native
        // transport enforces no op ranges; kind/op conformance
        // policy (e.g. `kind == REQUEST && operation >= 0x100`)
        // belongs to the application layer, which reads the header
        // first and then decides (dispatch, error response, or
        // close). Callers wanting SDK-side range enforcement use
        // `validate()` explicitly.
        let kind = MessageKind::try_from(message.kind)?;
        let flags = MessageFlags::from_bits(message.flags)?;
        if message.payload_size > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadTooLarge {
                size: message.payload_size,
                max: MAX_PAYLOAD_BYTES,
            });
        }
        Ok(Self {
            kind,
            flags,
            operation: message.operation,
            correlation_id: message.correlation_id,
            payload_size: message.payload_size,
        })
    }
}

/// Encodes a header into the fixed 32-byte little-endian wire
/// envelope using the native `vipc_protocol_encode`.
///
/// # Errors
/// [`Error::Protocol`] for native protocol failures, or a
/// validation error from [`MessageHeader::validate`].
pub fn encode_header(header: &MessageHeader) -> Result<[u8; WIRE_HEADER_SIZE], Error> {
    header.validate()?;
    let sys_message = (*header).to_sys();
    let mut out = [0u8; WIRE_HEADER_SIZE];
    // SAFETY: `sys_message` is a valid descriptor; `out` has exactly
    // VIPC_WIRE_HEADER_SIZE writable bytes; no overlap.
    let status = unsafe { vectoripc_sys::vipc_protocol_encode(&sys_message, out.as_mut_ptr()) };
    if status == vectoripc_sys::VIPC_PROTOCOL_OK {
        Ok(out)
    } else {
        Err(Error::Protocol(ProtocolStatus::from_raw(status)))
    }
}

/// Decodes a 32-byte wire header using the native
/// `vipc_protocol_decode`, then converts fail-closed into
/// [`MessageHeader`] (unknown kind/flags are rejected, never
/// reinterpreted). The operation value is preserved verbatim for
/// application-layer conformance decisions; call
/// [`MessageHeader::validate`] to enforce SDK operation ranges.
///
/// # Errors
/// [`Error::Protocol`] for native decode failures (bad magic,
/// version, header size, kind, flags, or oversized payload), or a
/// conversion error for values the safe layer refuses (bad
/// kind/flags conversions).
pub fn decode_header(bytes: &[u8; WIRE_HEADER_SIZE]) -> Result<MessageHeader, Error> {
    let mut sys_message = vectoripc_sys::vipc_message::default();
    // SAFETY: `bytes` is exactly one native header; `sys_message` is
    // a valid writable descriptor.
    let status = unsafe { vectoripc_sys::vipc_protocol_decode(bytes.as_ptr(), &mut sys_message) };
    if status != vectoripc_sys::VIPC_PROTOCOL_OK {
        return Err(Error::Protocol(ProtocolStatus::from_raw(status)));
    }
    MessageHeader::from_sys(&sys_message)
}
