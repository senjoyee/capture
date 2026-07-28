//! Monotonic time as a plain integer.
//!
//! The PTT state machine (§10.1) must be property-tested over random press/release
//! sequences spanning simulated minutes, in microseconds of wall clock. `Instant` cannot
//! express that: you cannot construct an arbitrary `Instant`, only add to one the clock
//! gave you. So the machine takes `Millis`, and conversion from `Instant` happens once,
//! at the edge, in the hook layer.

use std::time::{Duration, Instant};

/// Milliseconds since an arbitrary monotonic origin.
///
/// Only differences are meaningful; the origin carries no meaning and is not comparable
/// across `Clock` instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Millis(pub u64);

impl Millis {
    pub const ZERO: Millis = Millis(0);

    /// Elapsed time since `earlier`, saturating at zero.
    ///
    /// Saturating rather than wrapping: a caller that supplies out-of-order timestamps
    /// gets a zero-length interval, never a ~584-million-year one that would make a
    /// tap look like a hold.
    #[must_use]
    pub fn saturating_since(self, earlier: Millis) -> Duration {
        Duration::from_millis(self.0.saturating_sub(earlier.0))
    }

    #[must_use]
    pub fn plus(self, d: Duration) -> Millis {
        Millis(self.0.saturating_add(d.as_millis() as u64))
    }
}

/// Converts `Instant` to `Millis` against a fixed origin.
///
/// One of these lives in the hook layer. Tests do not use it — they pass `Millis`
/// directly, which is the entire point of the split.
#[derive(Debug, Clone)]
pub struct Clock {
    origin: Instant,
}

impl Clock {
    #[must_use]
    pub fn new() -> Self {
        Self { origin: Instant::now() }
    }

    #[must_use]
    pub fn now(&self) -> Millis {
        Millis(self.origin.elapsed().as_millis() as u64)
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturating_since_handles_reordered_timestamps() {
        assert_eq!(Millis(10).saturating_since(Millis(40)), Duration::ZERO);
        assert_eq!(Millis(40).saturating_since(Millis(10)), Duration::from_millis(30));
    }

    #[test]
    fn plus_saturates_at_the_ceiling() {
        assert_eq!(Millis(u64::MAX).plus(Duration::from_secs(1)), Millis(u64::MAX));
    }

    #[test]
    fn clock_is_monotonic() {
        let c = Clock::new();
        let a = c.now();
        let b = c.now();
        assert!(b >= a);
    }
}
