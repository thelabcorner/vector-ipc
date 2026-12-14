//! Finite-timeout conversion and end-to-end deadline budgeting.

use std::time::{Duration, Instant};

use crate::Error;

/// Converts a [`Duration`] to the native millisecond timeout.
///
/// Rounding is *up* (ceil) so a sub-millisecond duration never
/// degenerates into an accidental zero poll, and values above the
/// native 24h maximum are rejected before any native call. `ZERO`
/// is accepted and means "poll once, do not block".
pub(crate) fn duration_to_timeout_ms(timeout: Duration) -> Result<u32, Error> {
    let millis = timeout.as_millis();
    let ceil = millis + u128::from(timeout.subsec_nanos() % 1_000_000 != 0);
    if ceil > u128::from(vectoripc_sys::VIPC_TIMEOUT_MAX_MS) {
        return Err(Error::InvalidTimeout);
    }
    Ok(ceil as u32)
}

/// An end-to-end budget across multiple operations.
///
/// Native timeouts are per-operation. A product exchange such as
/// `wait_readable` followed by `receive`, or `send` followed by
/// `receive`, needs one shared deadline so the individual waits
/// cannot accumulate into an unbounded total: compute
/// [`Deadline::remaining`] before each step and pass it as that
/// step's timeout.
///
/// Budgets are capped at the native per-operation maximum (24h);
/// longer product exchanges should chain deadlines explicitly.
#[derive(Debug, Clone, Copy)]
pub struct Deadline {
    instant: Instant,
}

impl Deadline {
    /// Creates a deadline `budget` from now.
    ///
    /// # Errors
    /// [`Error::InvalidTimeout`] if `budget` exceeds 24h.
    pub fn from_now(budget: Duration) -> Result<Self, Error> {
        duration_to_timeout_ms(budget)?;
        let instant = Instant::now()
            .checked_add(budget)
            .ok_or(Error::InvalidTimeout)?;
        Ok(Self { instant })
    }

    /// Remaining budget, or `None` once expired.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let now = Instant::now();
        if now >= self.instant {
            None
        } else {
            Some(self.instant - now)
        }
    }

    /// True once the budget has been consumed.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.instant
    }

    /// Remaining budget as a per-operation timeout.
    ///
    /// # Errors
    /// [`Error::DeadlineExpired`] when no budget remains. Note the
    /// returned duration may still be rejected by an operation if it
    /// exceeds the native 24h cap — impossible here because
    /// [`Deadline::from_now`] already enforces it.
    pub fn timeout_for_operation(&self) -> Result<Duration, Error> {
        self.remaining().ok_or(Error::DeadlineExpired)
    }
}
