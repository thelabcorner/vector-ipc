//! Channel ownership: one reader-side slot, one writer, RAII destroy.
//!
//! Native semantics preserved exactly (verified in
//! `vipc_win_pipe.c`): `wait_readable` and `receive` share a single
//! reader-side busy slot, `send` owns the writer slot, and the two
//! directions may run concurrently. A `wait_readable` timeout is
//! non-destructive; a framed `receive` timeout, any send failure,
//! and any protocol decode failure poison the channel
//! (`is_open() == false` afterwards, later calls report
//! `NotConnected`). A receive into an undersized buffer drains the
//! frame and reports [`Error::BufferTooSmall`] with the channel
//! still synchronized.

use std::ffi::c_void;
use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

use crate::deadline::duration_to_timeout_ms;
use crate::endpoint::Endpoint;
use crate::error::{check_status, TransportError};
use crate::message::{Message, MessageHeader};
use crate::{ensure_abi_version, Error, Phase, Status, MAX_PAYLOAD_BYTES};

fn cleared_error() -> vectoripc_sys::vipc_error {
    let mut error = vectoripc_sys::vipc_error::default();
    // SAFETY: `error` is a valid writable out-parameter.
    unsafe { vectoripc_sys::vipc_error_clear(&mut error) };
    error
}

/// Shared native channel handle.
///
/// Thread-safety proof for the explicit `Send`/`Sync` impls below:
/// the raw pointer is never exposed; every mutating
/// operation requires `&mut` on the unique [`Channel`], [`Reader`],
/// or [`Writer`] end, so at most one reader-side and one writer-side
/// call can be outstanding — matching the native Interlocked busy
/// slots. The only `&self` native call is `vipc_channel_is_open`,
/// which the native layer implements with atomic reads of the
/// pipe/poisoned fields. Peer pid/session are cached immutably at
/// construction, before the handle is shared. Destruction happens in
/// `Drop` only when this `Arc` is unique — i.e. after the
/// [`Channel`] or both split ends are gone — at which point no
/// `&mut` borrow (hence no in-flight operation) can exist.
/// The public ends are nevertheless deliberately `!Sync`
/// (via a `PhantomData<Cell<()>>` marker): a `&Channel` shared
/// across threads buys only `is_open`/peer reads, and products
/// should instead move ownership to the worker thread that
/// operates the channel.
struct ChannelInner {
    ptr: NonNull<vectoripc_sys::vipc_channel>,
    peer_pid: u32,
    peer_session_id: u32,
}

// SAFETY: `NonNull<vipc_channel>` is not auto-`Send`/`Sync`, so the
// traits are asserted manually on the proof above. The native
// handle carries no thread-local state: send/receive/wait_readable
// synchronize through Interlocked CAS busy slots (one reader-side,
// one writer-side), poisoned/pipe state is accessed atomically,
// and peer identity fields are set once before publication and
// read here only from Rust-side cached copies. Concurrent calls
// through a shared `ChannelInner` therefore only occur as the
// native-supported 1-reader + 1-writer pair (via the split ends),
// and destruction is unreachable while any end lives.
unsafe impl Send for ChannelInner {}
// SAFETY: see the `Send` proof. Shared `&ChannelInner` arises only
// inside `Arc` between the two split ends; the callable surface on
// `&self` is `is_open` (native atomic reads) plus cached peer
// fields, while all mutating operations require `&mut` on a unique
// public end.
unsafe impl Sync for ChannelInner {}

impl ChannelInner {
    fn from_handle(ptr: NonNull<vectoripc_sys::vipc_channel>) -> Self {
        // SAFETY: `ptr` is a fresh, exclusively owned native handle
        // not yet shared with any thread; peer fields are immutable
        // after channel creation in the native layer.
        let (peer_pid, peer_session_id) = unsafe {
            (
                vectoripc_sys::vipc_channel_peer_pid(ptr.as_ptr()),
                vectoripc_sys::vipc_channel_peer_session_id(ptr.as_ptr()),
            )
        };
        Self {
            ptr,
            peer_pid,
            peer_session_id,
        }
    }

    fn as_mut_ptr(&self) -> *mut vectoripc_sys::vipc_channel {
        self.ptr.as_ptr()
    }

    fn is_open(&self) -> bool {
        // SAFETY: native `vipc_channel_is_open` performs only atomic
        // reads and accepts a shared handle by design (const in C).
        unsafe { vectoripc_sys::vipc_channel_is_open(self.ptr.as_ptr()) != 0 }
    }

    fn send(&self, message: &Message, payload: &[u8], timeout: Duration) -> Result<(), Error> {
        let timeout_ms = duration_to_timeout_ms(timeout)?;
        if payload.len() > MAX_PAYLOAD_BYTES as usize {
            return Err(Error::PayloadTooLarge {
                size: payload.len().min(u32::MAX as usize) as u32,
                max: MAX_PAYLOAD_BYTES,
            });
        }
        let header = message.header(payload.len() as u32)?;
        let sys_message = header.to_sys();
        let mut error = cleared_error();
        let payload_ptr: *const c_void = if payload.is_empty() {
            // Never dereferenced: native send ignores the pointer
            // when payload_size == 0.
            NonNull::<u8>::dangling().as_ptr().cast::<c_void>()
        } else {
            payload.as_ptr().cast::<c_void>()
        };
        // SAFETY: handle is exclusively borrowed via the &mut end
        // that called us; `sys_message` outlives the call; payload
        // bytes (borrowed for the call) match `payload_size`.
        let status = unsafe {
            vectoripc_sys::vipc_channel_send(
                self.as_mut_ptr(),
                &sys_message,
                payload_ptr,
                timeout_ms,
                &mut error,
            )
        };
        check_status(status, &error)
    }

    fn receive<'a>(
        &self,
        buffer: &'a mut [u8],
        timeout: Duration,
    ) -> Result<(MessageHeader, &'a [u8]), Error> {
        let timeout_ms = duration_to_timeout_ms(timeout)?;
        // Saturate only for absurd (>4GiB) buffers; the native layer
        // writes at most payload_size (<= 16MiB) bytes, and only
        // when payload_size <= capacity, so saturation is safe.
        let capacity = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let mut sys_message = vectoripc_sys::vipc_message::default();
        let mut out_payload_size: u32 = 0;
        let mut error = cleared_error();
        // SAFETY: handle exclusively borrowed via the &mut end;
        // buffer is writable for `capacity` bytes (or empty with a
        // non-null dangling-aligned pointer the native layer does
        // not dereference when capacity is 0 / payload is drained).
        let status = unsafe {
            vectoripc_sys::vipc_channel_receive(
                self.as_mut_ptr(),
                &mut sys_message,
                buffer.as_mut_ptr().cast::<c_void>(),
                capacity,
                &mut out_payload_size,
                timeout_ms,
                &mut error,
            )
        };
        if status == vectoripc_sys::VIPC_OK {
            let header = MessageHeader::from_sys(&sys_message)?;
            let count = out_payload_size as usize;
            if count != header.payload_size() as usize {
                // Native invariant violation; fail closed rather
                // than fabricate a payload boundary.
                return Err(Error::Transport(TransportError::new(
                    Status::Internal,
                    Phase::ReadPayload,
                    0,
                )));
            }
            return Ok((header, &buffer[..count]));
        }
        if status == vectoripc_sys::VIPC_ERR_BUFFER_TOO_SMALL {
            // Frame was drained and consumed by the native layer;
            // the channel remains synchronized for the next frame.
            let header = MessageHeader::from_sys(&sys_message)?;
            return Err(Error::BufferTooSmall { header, capacity });
        }
        Err(Error::Transport(TransportError::from_native(&error)))
    }

    fn wait_readable(&self, timeout: Duration) -> Result<(), Error> {
        let timeout_ms = duration_to_timeout_ms(timeout)?;
        let mut error = cleared_error();
        // SAFETY: handle exclusively borrowed via the &mut end.
        let status = unsafe {
            vectoripc_sys::vipc_channel_wait_readable(self.as_mut_ptr(), timeout_ms, &mut error)
        };
        check_status(status, &error)
    }
}

impl Drop for ChannelInner {
    fn drop(&mut self) {
        // SAFETY: Drop runs only at unique Arc ownership (see type
        // docs): no &mut end borrow exists, so no native operation
        // can be in flight on this handle.
        unsafe { vectoripc_sys::vipc_channel_destroy(self.ptr.as_ptr()) };
    }
}

impl fmt::Debug for ChannelInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelInner")
            .field("peer_pid", &self.peer_pid)
            .field("peer_session_id", &self.peer_session_id)
            .field("is_open", &self.is_open())
            .finish_non_exhaustive()
    }
}

/// A connected VectorIPC channel (client side, or an accepted
/// server-side connection).
///
/// Blocking synchronous API: place the channel on a bounded worker
/// thread owned by the product. Use [`Channel::split`] when one
/// thread must receive while another sends.
pub struct Channel {
    inner: Arc<ChannelInner>,
    _not_sync: PhantomData<std::cell::Cell<()>>,
}

impl Channel {
    /// Connects to a listening server at `endpoint`.
    ///
    /// Follows the native temp-handle pattern: on failure no channel
    /// exists and no handle is leaked.
    ///
    /// # Errors
    /// [`Error::Transport`] (`EndpointNotFound`/`EndpointBusy` at
    /// the deadline, `AccessDenied`, …), [`Error::InvalidTimeout`],
    /// or [`Error::AbiMismatch`].
    pub fn connect(endpoint: &Endpoint, timeout: Duration) -> Result<Self, Error> {
        ensure_abi_version()?;
        let timeout_ms = duration_to_timeout_ms(timeout)?;
        let c_endpoint = endpoint.as_cstring();
        let mut out_channel: *mut vectoripc_sys::vipc_channel = std::ptr::null_mut();
        let mut error = cleared_error();
        // SAFETY: endpoint is a valid C string; out/error are valid
        // writable out-parameters for this call.
        let status = unsafe {
            vectoripc_sys::vipc_client_connect(
                c_endpoint.as_ptr(),
                timeout_ms,
                &mut out_channel,
                &mut error,
            )
        };
        check_status(status, &error)?;
        let ptr = NonNull::new(out_channel).ok_or_else(|| {
            Error::Transport(TransportError::new(Status::Internal, Phase::Connect, 0))
        })?;
        Ok(Self::from_handle(ptr))
    }

    pub(crate) fn from_handle(ptr: NonNull<vectoripc_sys::vipc_channel>) -> Self {
        Self {
            inner: Arc::new(ChannelInner::from_handle(ptr)),
            _not_sync: PhantomData,
        }
    }

    /// Sends one framed message. The payload is borrowed for the
    /// call only; nothing is copied by this layer.
    ///
    /// Any failure poisons the native channel (see module docs).
    ///
    /// # Errors
    /// [`Error::Transport`], [`Error::PayloadTooLarge`] (payload
    /// over the 16 MiB ceiling, checked before any I/O), or
    /// [`Error::InvalidTimeout`].
    pub fn send(
        &mut self,
        message: &Message,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<(), Error> {
        self.inner.send(message, payload, timeout)
    }

    /// Receives one framed message into a caller-owned buffer,
    /// returning the header and the payload bytes borrowed from
    /// that buffer (zero-copy, reusable across calls).
    ///
    /// Do **not** idle-poll with repeated short `receive` calls:
    /// a timeout mid-frame consumes partial stream bytes and
    /// poisons the channel. Idle polling belongs on
    /// [`Channel::wait_readable`] (non-destructive timeout), with
    /// `receive` reserved for when readability is signalled (or a
    /// deliberate destructive wait with a full deadline).
    ///
    /// Which outcomes leave the channel usable:
    ///
    /// * `Ok` — usable, next frame may be received.
    /// * [`Error::BufferTooSmall`] — usable and synchronized; the
    ///   oversized frame was drained and consumed.
    /// * [`Error::InvalidTimeout`] — no I/O was attempted; usable.
    /// * any [`Error::Transport`] — the native channel has been
    ///   poisoned/closed by the failure; drop it and reconnect at
    ///   the product layer. ([`crate::Status::Timeout`] from a
    ///   framed receive is in this category, unlike `wait_readable`.)
    ///
    /// Buffer-too-small drains the frame: see
    /// [`Error::BufferTooSmall`]. A timeout here is *destructive*:
    /// the native layer poisons the channel, [`Channel::is_open`]
    /// reports `false`, and recovery means dropping this channel
    /// and reconnecting. (Contrast [`Channel::wait_readable`].)
    ///
    /// # Errors
    /// [`Error::Transport`], [`Error::BufferTooSmall`], or
    /// [`Error::InvalidTimeout`].
    pub fn receive<'a>(
        &mut self,
        buffer: &'a mut [u8],
        timeout: Duration,
    ) -> Result<(MessageHeader, &'a [u8]), Error> {
        self.inner.receive(buffer, timeout)
    }

    /// Waits until at least one byte is readable, without consuming
    /// stream data.
    ///
    /// A timeout here is non-destructive: no bytes were consumed and
    /// the channel remains synchronized and usable. Any other error
    /// is terminal — the native layer closes the channel, so check
    /// [`Channel::is_open`] before retrying anything.
    ///
    /// # Errors
    /// [`Error::Transport`] or [`Error::InvalidTimeout`].
    pub fn wait_readable(&mut self, timeout: Duration) -> Result<(), Error> {
        self.inner.wait_readable(timeout)
    }

    /// True while the native channel is open and not poisoned.
    /// Terminal peer-close and poisoned failures reflect here
    /// immediately.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.inner.is_open()
    }

    /// Peer process ID as reported by the native layer at
    /// connection time. Telemetry/diagnostics only — the transport
    /// performs no peer-image authentication.
    #[must_use]
    pub fn peer_pid(&self) -> u32 {
        self.inner.peer_pid
    }

    /// Peer Windows session ID at connection time (telemetry only).
    #[must_use]
    pub fn peer_session_id(&self) -> u32 {
        self.inner.peer_session_id
    }

    /// Splits this channel into its single [`Reader`] end and single
    /// [`Writer`] end, which may then run concurrently on two
    /// threads (full duplex). The native handle is destroyed only
    /// after both ends are dropped.
    #[must_use]
    pub fn split(self) -> (Reader, Writer) {
        let inner = self.inner.clone();
        (
            Reader {
                inner: Arc::clone(&inner),
                _not_sync: PhantomData,
            },
            Writer {
                inner,
                _not_sync: PhantomData,
            },
        )
    }
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel")
            .field("peer_pid", &self.peer_pid())
            .field("peer_session_id", &self.peer_session_id())
            .field("is_open", &self.is_open())
            .finish_non_exhaustive()
    }
}

/// The single reader-side end of a split [`Channel`].
///
/// `receive` and `wait_readable` are mutually exclusive by
/// construction (`&mut self` on the one existing `Reader`), matching
/// the native reader slot. Move it to a bounded worker thread.
pub struct Reader {
    inner: Arc<ChannelInner>,
    _not_sync: PhantomData<std::cell::Cell<()>>,
}

impl Reader {
    /// Receives one frame into a caller-owned reusable buffer.
    /// See [`Channel::receive`] for timeout/poison and
    /// buffer-too-small semantics.
    pub fn receive<'a>(
        &mut self,
        buffer: &'a mut [u8],
        timeout: Duration,
    ) -> Result<(MessageHeader, &'a [u8]), Error> {
        self.inner.receive(buffer, timeout)
    }

    /// Waits for readability without consuming bytes; timeout is
    /// non-destructive. See [`Channel::wait_readable`].
    pub fn wait_readable(&mut self, timeout: Duration) -> Result<(), Error> {
        self.inner.wait_readable(timeout)
    }

    /// True while the channel is open and not poisoned.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.inner.is_open()
    }

    /// Peer PID (telemetry only).
    #[must_use]
    pub fn peer_pid(&self) -> u32 {
        self.inner.peer_pid
    }

    /// Peer session ID (telemetry only).
    #[must_use]
    pub fn peer_session_id(&self) -> u32 {
        self.inner.peer_session_id
    }
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("peer_pid", &self.peer_pid())
            .field("peer_session_id", &self.peer_session_id())
            .field("is_open", &self.is_open())
            .finish_non_exhaustive()
    }
}

/// The single writer-side end of a split [`Channel`].
///
/// Move it to a bounded worker thread; it may run concurrently with
/// the [`Reader`] end (the native writer slot is independent).
pub struct Writer {
    inner: Arc<ChannelInner>,
    _not_sync: PhantomData<std::cell::Cell<()>>,
}

impl Writer {
    /// Sends one framed message. See [`Channel::send`].
    pub fn send(
        &mut self,
        message: &Message,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<(), Error> {
        self.inner.send(message, payload, timeout)
    }

    /// True while the channel is open and not poisoned.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.inner.is_open()
    }

    /// Peer PID (telemetry only).
    #[must_use]
    pub fn peer_pid(&self) -> u32 {
        self.inner.peer_pid
    }

    /// Peer session ID (telemetry only).
    #[must_use]
    pub fn peer_session_id(&self) -> u32 {
        self.inner.peer_session_id
    }
}

impl fmt::Debug for Writer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Writer")
            .field("peer_pid", &self.peer_pid())
            .field("peer_session_id", &self.peer_session_id())
            .field("is_open", &self.is_open())
            .finish_non_exhaustive()
    }
}
