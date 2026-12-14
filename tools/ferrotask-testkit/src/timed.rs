// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timed gates of the perf gate (`docs/architecture.md` section 16).
//!
//! A time depends on the runner's load, so a timed gate runs only in the
//! perf lane, on a runner that runs nothing else (`.github/workflows/
//! perf.yml`), where [`PERF_GATE`] admits it; the container suites skip it.
//! Each gate holds a p99 to its budget, read as the sample at rank
//! `ceil(0.99 n)` of at least 100. No specification governs the gate: our
//! own design.

use std::time::Duration;

/// The variable that admits the timed gates.
pub const PERF_GATE: &str = "FERROTASK_PERF";

/// The fewest samples a p99 is read from.
pub const P99_SAMPLES: usize = 100;

/// Returns whether the timed gates run.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "the test harness's run switches are environment variables of the test runner, which are no server configuration"
)]
pub fn timed_enabled() -> bool {
    std::env::var(PERF_GATE).is_ok_and(|value| value == "1")
}

/// Returns the p99 of `samples`, `None` below [`P99_SAMPLES`].
#[must_use]
pub fn p99(samples: &[Duration]) -> Option<Duration> {
    if samples.len() < P99_SAMPLES {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let rank = (sorted.len() * 99).div_ceil(100);
    sorted.get(rank.checked_sub(1)?).copied()
}

/// The share a deep call's median may exceed a shallow call's by.
pub const DEPTH_RATIO: f64 = 1.10;

/// The absolute allowance on top of [`DEPTH_RATIO`], which covers a shared
/// runner's jitter at a few milliseconds.
pub const DEPTH_ALLOWANCE: Duration = Duration::from_millis(1);

/// Returns the median of `samples`, the lower middle one of an even count;
/// `None` for none.
#[must_use]
pub fn median(samples: &[Duration]) -> Option<Duration> {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    sorted
        .get(sorted.len().checked_sub(1)?.div_euclid(2))
        .copied()
}

/// Whether a deep call costs what a shallow one does.
///
/// The median of `deep` is within [`DEPTH_RATIO`] of the median of
/// `shallow`, plus [`DEPTH_ALLOWANCE`]. Medians of interleaved samples see
/// the same runner load, where two p99s from separate runs do not.
///
/// # Errors
///
/// Returns what the medians are when the deep one is over the bound, or
/// when either set holds no sample.
pub fn depth_costs_nothing(shallow: &[Duration], deep: &[Duration]) -> Result<(), String> {
    let (Some(shallow), Some(deep)) = (median(shallow), median(deep)) else {
        return Err("no samples".to_owned());
    };
    let bound = shallow.mul_f64(DEPTH_RATIO) + DEPTH_ALLOWANCE;
    if deep <= bound {
        Ok(())
    } else {
        Err(format!(
            "the deep median {deep:?} is over {bound:?}, the shallow median {shallow:?} by 10% and 1 ms"
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{depth_costs_nothing, median, p99};

    /// Samples around `middle` microseconds, spread by a runner's jitter.
    fn around(middle: u64) -> Vec<Duration> {
        (0..101)
            .map(|n| Duration::from_micros(middle - 400 + n * 8))
            .collect()
    }

    #[test]
    fn a_median_reads_the_middle_sample() {
        let samples: Vec<_> = [5, 1, 3, 4, 2].map(Duration::from_millis).to_vec();
        assert_eq!(Some(Duration::from_millis(3)), median(&samples));
        assert_eq!(None, median(&[]));
    }

    // NOTE: #1006: the perf gate measured page 1 at 4.3 ms and keyset page 10 at 5.1 ms on one runner; offset paging made page 10 about 10 times page 1.
    #[test]
    fn depth_passes_runner_noise_and_fails_an_offset_page() {
        assert!(depth_costs_nothing(&around(4_300), &around(5_100)).is_ok());
        assert!(depth_costs_nothing(&around(4_300), &around(4_300)).is_ok());
        assert!(depth_costs_nothing(&around(4_300), &around(43_000)).is_err());
        assert!(depth_costs_nothing(&around(50_000), &around(56_000)).is_ok());
        assert!(depth_costs_nothing(&around(50_000), &around(500_000)).is_err());
        assert!(depth_costs_nothing(&[], &around(1_000)).is_err());
    }

    #[test]
    fn a_p99_reads_the_sample_at_its_rank_and_needs_100() {
        let samples: Vec<_> = (1..=200).map(Duration::from_millis).collect();
        assert_eq!(Some(Duration::from_millis(198)), p99(&samples));
        assert_eq!(None, p99(&samples[..99]));
    }
}
