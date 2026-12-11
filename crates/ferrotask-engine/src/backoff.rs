// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Bounded exponential backoff with full jitter for the calls FerroTASK
//! retries while the CDR or the terminology server is down
//! (`docs/architecture.md` section 25.8).
//!
//! The ceiling before the attempt after the `n`th is the initial delay
//! doubled `n - 1` times, never above the cap, and the delay is a uniform
//! draw below that ceiling, so replicas that failed together do not retry
//! together. The budget bounds the attempts. A polling lane waits between
//! failed rounds by [`Backoff::rounds`] instead: never less than its round
//! interval, doubled per failed round in a row and jittered above that by
//! up to a tenth ([`Backoff::round_wait`]). The engine draws no random
//! number: the caller passes the draw, so a test fixes it. No specification
//! governs this: our own design.

use std::num::NonZeroU64;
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

/// The longest a polling lane waits between rounds after failures, unless
/// its round interval is longer.
pub const ROUND_CAP: Duration = Duration::from_secs(3600);

/// The most doublings of a round interval after failed rounds.
const ROUND_DOUBLINGS: u32 = 64;

impl Backoff {
    /// Returns the backoff of a lane polling every `seconds`: the interval
    /// doubled per failed round in a row, up to 64 times and [`ROUND_CAP`],
    /// never below the interval, over any number of rounds.
    #[must_use]
    pub fn rounds(seconds: NonZeroU64) -> Self {
        let interval = Duration::from_secs(seconds.get());
        Self {
            initial: interval,
            cap: interval
                .saturating_mul(ROUND_DOUBLINGS)
                .min(ROUND_CAP.max(interval)),
            attempts: u32::MAX,
        }
    }

    /// Returns the wait before the next round after `failures` failed
    /// rounds in a row: the interval after none, and otherwise the ceiling
    /// after `failures + 1` attempts plus the fraction `draw`, clamped to
    /// `[0, 1]`, of a tenth of it, so replicas do not retry in step.
    #[must_use]
    pub fn round_wait(&self, failures: u32, draw: f64) -> Duration {
        if failures == 0 {
            return self.initial;
        }
        let draw = if draw.is_nan() {
            0.0
        } else {
            draw.clamp(0.0, 1.0)
        };
        let delay = self.ceiling(failures.saturating_add(1));
        delay.saturating_add((delay / 10).mul_f64(draw))
    }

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
    use std::num::NonZeroU64;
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
    fn a_failed_round_backs_off_doubling_within_its_bound_and_jitter() {
        let seconds = |n| NonZeroU64::new(n).unwrap();
        let minute = Duration::from_secs(60);
        let rounds = Backoff::rounds(seconds(60));
        assert_eq!(
            minute,
            rounds.round_wait(0, 1.0),
            "no failure, no wait added"
        );
        assert_eq!(Duration::from_secs(120), rounds.round_wait(1, 0.0));
        assert_eq!(
            Duration::from_secs(126),
            rounds.round_wait(1, 0.5),
            "a tenth at most"
        );
        assert!(rounds.round_wait(1, 0.999_999) < Duration::from_secs(132));
        assert_eq!(super::ROUND_CAP, rounds.round_wait(40, 0.0), "bounded");
        let slow = Duration::from_secs(7200);
        assert_eq!(
            slow,
            Backoff::rounds(seconds(7200)).round_wait(3, 0.0),
            "never below the interval"
        );
        assert_eq!(
            Duration::from_secs(64),
            Backoff::rounds(seconds(1)).round_wait(40, 0.0),
            "at most 64 times the interval"
        );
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
