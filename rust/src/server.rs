//! Listener ownership: single acceptor, RAII destroy.

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::time::Duration;

use crate::channel::Channel;
use crate::deadline::duration_to_timeout_ms;
use crate::endpoint::Endpoint;
use crate::error::{check_status, TransportError};
use crate::{ensure_abi_version, Error, Phase, Status};

/// A VectorIPC listener bound to an [`Endpoint`].
///
/// The native server is a *single acceptor*: [`Server::accept`]
/// takes `&mut self`, so concurrent accepts — and destruction
/// racing an in-flight accept — are unrepresentable in safe code.
/// Use a finite accept timeout as the shutdown boundary (poll the
/// product's stop condition between accepts), then drop the server
/// to close the listener; dropping it is also how a product
/// implements "disabled = no listener".
///
/// `Server` is `Send` (move it to a dedicated listener thread) and
/// intentionally not `Sync`.
pub struct Server {
    ptr: NonNull<vectoripc_sys::vipc_server>,
    endpoint: Endpoint,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: `NonNull<vipc_server>` is not auto-`Send`, so `Send` is
// asserted manually. The native server handle has no thread-local
// state and a single-acceptor design (native `accept_busy` CAS in
// `vipc_server_accept`); the safe API strengthens this to `&mut`
// for accept, so moving a `Server` to a dedicated listener thread
// cannot create concurrent operations. Destruction requires
// `&mut` (Drop), unreachable while an accept borrow is outstanding.
// `Sync` is deliberately not implemented (see the `Cell` marker).
unsafe impl Send for Server {}

impl Server {
    /// Binds a listener at `endpoint` (native `vipc_server_create`).
    ///
    /// # Errors
    /// [`Error::Transport`] (`EndpointInUse` when already bound in
    /// this session, `AccessDenied`, …) or [`Error::AbiMismatch`].
    pub fn bind(endpoint: &Endpoint) -> Result<Self, Error> {
        ensure_abi_version()?;
        let c_endpoint = endpoint.as_cstring();
        let mut out_server: *mut vectoripc_sys::vipc_server = std::ptr::null_mut();
        let mut error = vectoripc_sys::vipc_error::default();
        // SAFETY: endpoint is a valid C string; out/error are valid
        // writable out-parameters for this call.
        let status = unsafe {
            vectoripc_sys::vipc_error_clear(&mut error);
            vectoripc_sys::vipc_server_create(c_endpoint.as_ptr(), &mut out_server, &mut error)
        };
        check_status(status, &error)?;
        let ptr = NonNull::new(out_server).ok_or_else(|| {
            Error::Transport(TransportError::new(Status::Internal, Phase::Listen, 0))
        })?;
        Ok(Self {
            ptr,
            endpoint: endpoint.clone(),
            _not_sync: PhantomData,
        })
    }

    /// Accepts the next connection, waiting up to `timeout`.
    ///
    /// On timeout the native layer reports
    /// [`Status::Timeout`] and the server stays usable — loop on
    /// your own stop condition between calls.
    ///
    /// # Errors
    /// [`Error::Transport`] (including `Timeout`) or
    /// [`Error::InvalidTimeout`].
    pub fn accept(&mut self, timeout: Duration) -> Result<Channel, Error> {
        let timeout_ms = duration_to_timeout_ms(timeout)?;
        let mut out_channel: *mut vectoripc_sys::vipc_channel = std::ptr::null_mut();
        let mut error = vectoripc_sys::vipc_error::default();
        // SAFETY: `&mut self` guarantees exclusive access (no
        // concurrent accept or destroy); out/error are valid for
        // this call.
        let status = unsafe {
            vectoripc_sys::vipc_error_clear(&mut error);
            vectoripc_sys::vipc_server_accept(
                self.ptr.as_ptr(),
                timeout_ms,
                &mut out_channel,
                &mut error,
            )
        };
        check_status(status, &error)?;
        let ptr = NonNull::new(out_channel).ok_or_else(|| {
            Error::Transport(TransportError::new(Status::Internal, Phase::Accept, 0))
        })?;
        Ok(Channel::from_handle(ptr))
    }

    /// The endpoint this server is bound to.
    #[must_use]
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: `accept` requires `&mut self`, so no accept can be
        // in flight while `drop` (which also requires `&mut`) runs.
        // Accepted channels are independently owned handles and are
        // unaffected by listener destruction.
        unsafe { vectoripc_sys::vipc_server_destroy(self.ptr.as_ptr()) };
    }
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}
