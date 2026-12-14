//! Endpoint tokens: public product names, never OS pipe paths.

use std::ffi::CString;
use std::fmt;

use crate::{Error, ENDPOINT_MAX};

/// A validated VectorIPC endpoint token.
///
/// Grammar (enforced by the native `vipc_endpoint_is_valid`):
/// ASCII `[A-Za-z0-9._-]`, length 1..=80. The token is *not* a pipe
/// path — the native layer builds
/// `\\.\pipe\VectorIPC.{sessionId}.{endpoint}` itself — and it must
/// never contain secrets, because endpoint names are deterministic
/// and discoverable by same-session processes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Endpoint(String);

impl Endpoint {
    /// Validates `value` against the native endpoint grammar.
    ///
    /// # Errors
    /// [`Error::InvalidEndpoint`] if empty, longer than 80 chars, or
    /// containing any byte outside `[A-Za-z0-9._-]`.
    pub fn new(value: &str) -> Result<Self, Error> {
        if value.is_empty() || value.len() > ENDPOINT_MAX {
            return Err(Error::InvalidEndpoint);
        }
        let cstr = CString::new(value).map_err(|_| Error::InvalidEndpoint)?;
        // SAFETY: `cstr` is a valid NUL-terminated string for this call.
        let valid = unsafe { vectoripc_sys::vipc_endpoint_is_valid(cstr.as_ptr()) };
        if valid == 0 {
            return Err(Error::InvalidEndpoint);
        }
        Ok(Self(value.to_owned()))
    }

    /// The endpoint token as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the endpoint, returning its owned token.
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }

    pub(crate) fn as_cstring(&self) -> CString {
        // SAFETY of production: validated ASCII token can contain no
        // NUL, so CString construction cannot fail here.
        CString::new(self.0.as_str()).expect("validated endpoint contains no NUL")
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Endpoint({:?})", self.0)
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for Endpoint {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for Endpoint {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value).map(|_| Self(value))
    }
}
