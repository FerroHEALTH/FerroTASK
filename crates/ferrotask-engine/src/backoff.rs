// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Bounded exponential backoff with full jitter for the calls FerroTASK
//! retries while the CDR or the terminology server is down
//! (`docs/architecture.md` section 25.8).
//!
//! The ceiling before the attempt after the `n`th is the initial delay
//! doubled `n - 1` times, never above the cap, and the delay is a uniform
//! draw below that ceiling, so replicas that failed together do not retry
//! together. The budget bounds the attempts. The engine draws no random
//! number: the caller passes the draw, so a test fixes it. No specification
//! governs this: our own design.

use std::time::Duration;

/// A backoff that cannot be formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BackoffError {
    /// The initial delay is zero.
    #[error("the initial delay is zero")]
    ZeroInitial,
    /// The cap is below the initial delay.
    #[error("the cap is below the initial delay")]
    CapBelowInitial,
    /// The budget allows no attempt.
    #[error("the budget allows no attempt")]
    NoAttempt,
}

/// A bounded exponential backoff: the initial delay, the cap and the budget
/// of attempts, the first included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    initial: Duration,
    cap: Duration,
    attempts: u32,
}

impl Default for Backoff {
    /// Two seconds doubling to ten minutes, over five attempts.
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(2),
            cap: Duration::from_secs(600),
            attempts: 5,
        }
    }
}

impl Backoff {
    /// Takes the delay after the first failed attempt, the longest delay
    /// and the number of attempts, the first included.
    ///
    /// # Errors
    ///
    /// Returns [`BackoffError`] for a zero initial delay, a cap below it and
    /// a budget of no attempt.
    pub fn new(initial: Duration, cap: Duration, attempts: u32) -> Result<Self, BackoffError> {
        if initial.is_zero() {
            return Err(BackoffError::ZeroInitial);
        }
        if cap < initial {
            return Err(BackoffError::CapBelowInitial);
        }
        if attempts == 0 {
            return Err(BackoffError::NoAttempt);
        }
        Ok(Self {
            initial,
            cap,
            attempts,
        })
    }

    /// Returns the budget of attempts.
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }

    /// Returns the longest delay.
    #[must_use]
    pub const fn cap(&self) -> Duration {
        self.cap
    }

    /// Returns whether `made` attempts use up the budget.
    #[must_use]
    pub const fn exhausted(&self, made: u32) -> bool {
        made >= self.attempts
    }

    /// Returns the ceiling of the delay after `made` failed attempts: the
    /// initial delay doubled `made - 1` times, at most the cap.
    #[must_use]
    pub fn ceiling(&self, made: u32) -> Duration {
        let doublings = made.saturating_sub(1);
        2_u32
            .checked_pow(doublings)
            .and_then(|factor| self.initial.checked_mul(factor))
            .map_or(self.cap, |delay| delay.min(self.cap))
    }

    /// Returns the delay after `made` failed attempts for the uniform draw
    /// `draw`, clamped to `[0, 1]`: that fraction of the ceiling.
    #[must_use]
    pub fn delay(&self, made: u32, draw: f64) -> Duration {
        let draw = if draw.is_nan() {
            0.0
        } else {
            draw.clamp(0.0, 1.0)
        };
        self.ceiling(made).mul_f64(draw)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Backoff, BackoffError};

    fn backoff() -> Backoff {
        Backoff::new(Duration::from_secs(2), Duration::from_secs(60), 5).unwrap()
    }

    #[test]
    fn the_ceiling_doubles_up_to_the_cap() {
        let ceilings: Vec<u64> = (1..=8)
            .map(|made| backoff().ceiling(made).as_secs())
            .collect();
        assert_eq!(vec![2, 4, 8, 16, 32, 60, 60, 60], ceilings);
        assert_eq!(Duration::from_secs(60), backoff().ceiling(u32::MAX));
    }

    #[test]
    fn the_delay_is_the_draw_below_the_ceiling() {
        assert_eq!(Duration::ZERO, backoff().delay(3, 0.0));
        assert_eq!(Duration::from_secs(4), backoff().delay(3, 0.5));
        assert_eq!(Duration::from_secs(8), backoff().delay(3, 1.0));
        assert_eq!(Duration::from_secs(8), backoff().delay(3, 7.0));
        assert_eq!(Duration::ZERO, backoff().delay(3, f64::NAN));
    }

    #[test]
    fn the_budget_bounds_the_attempts() {
        assert!(!backoff().exhausted(4));
        assert!(backoff().exhausted(5));
        assert_eq!(
            Err(BackoffError::ZeroInitial),
            Backoff::new(Duration::ZERO, Duration::from_secs(1), 1)
        );
        assert_eq!(
            Err(BackoffError::CapBelowInitial),
            Backoff::new(Duration::from_secs(2), Duration::from_secs(1), 1)
        );
        assert_eq!(
            Err(BackoffError::NoAttempt),
            Backoff::new(Duration::from_secs(1), Duration::from_secs(1), 0)
        );
    }
}
