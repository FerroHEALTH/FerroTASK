// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask-bench`: the benchmarks of the execution store, against the
//! testkit's PostgreSQL with synthetic data only.
//!
//! `ferrotask-bench history --out <file>` measures the hash-chained
//! history of `docs/architecture.md` section 8.4: append latency against
//! the length of one execution's history, concurrent appends across many
//! executions, the verification of the long chain, the signer's head
//! checkpoint over every active chain, and the retention role's delete of
//! one whole expired segment of a 100,000-record chain. It writes the
//! results as JSON and exits non-zero when append p99 at the longest length
//! exceeds append p99 at the shortest by more than [`APPEND_GROWTH_LIMIT`].
//! No specification governs the benchmark: FerroTASK's own design (#430).
//!
//! `ferrotask-bench change --out <file>` measures change detection against
//! the testkit's seeded reference CDR as it grows: the change feed's lag
//! from commit to applied event at a fixed commit rate, and the AQL
//! poller's time per poll and rows per page (#431). It writes the results
//! as JSON; the trigger fan-out measures are named pending on their issues.
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a tool crate reports its measures on stdio"
)]

mod change;
mod history;
mod jobs;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// The largest ratio of append p99 at the longest history to append p99 at
/// the shortest that the benchmark accepts (#430: within 10 percent).
pub(crate) const APPEND_GROWTH_LIMIT: f64 = 1.10;

#[derive(Debug, Parser)]
#[command(
    name = "ferrotask-bench",
    about = "Benchmarks of the FerroTASK execution store"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// The execution history: append, concurrent append and verification.
    History(history::Options),
    /// Change detection: the change feed's lag and the AQL poller's cost
    /// against the seeded reference CDR.
    Change(change::Options),
}

/// The results file a run writes.
#[derive(Debug, clap::Args)]
pub(crate) struct Output {
    /// Where the results JSON is written.
    #[arg(long)]
    pub(crate) out: PathBuf,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("ferrotask-bench: the runtime does not start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = match cli.command {
        Command::History(options) => runtime.block_on(history::run(&options)).map_err(report),
        Command::Change(options) => runtime.block_on(change::run(&options)).map_err(report),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) | Err(()) => ExitCode::FAILURE,
    }
}

/// Prints `e` with its causes.
fn report(e: impl std::error::Error) {
    eprintln!("ferrotask-bench: {e}");
    let mut source = e.source();
    while let Some(cause) = source {
        eprintln!("  caused by: {cause}");
        source = cause.source();
    }
}
