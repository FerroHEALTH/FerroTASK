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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::p99;

    #[test]
    fn a_p99_reads_the_sample_at_its_rank_and_needs_100() {
        let samples: Vec<_> = (1..=200).map(Duration::from_millis).collect();
        assert_eq!(Some(Duration::from_millis(198)), p99(&samples));
        assert_eq!(None, p99(&samples[..99]));
    }
}
