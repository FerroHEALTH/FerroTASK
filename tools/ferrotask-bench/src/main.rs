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
//!
//! `ferrotask-bench core --out <file>` measures the execution core at
//! hospital scale (#429): two scheduler replicas over one store holding
//! 50,000 executions and 500,000 armed timers fire a burst of 5,000 timers
//! due in one second, then a second burst with one replica killed halfway,
//! and scopes holding 1, 100 and 1,000 armed timers are left. It fails when
//! a timer of the killed burst fires twice or never.
//!
//! `ferrotask-bench definition --out <file>` measures what a PROC 2.0.0
//! work plan's structure costs (#428): generated definitions of link depth 1
//! to 64 and fan-out 1 and 8, referenced against nested, loaded, created
//! and activated through the store's executor, and 50,000 executions of a
//! reference definition activated with their bytes and rows.
//!
//! `ferrotask-bench probe --out <file>` measures the worklist's access
//! probe (#80): whether a caller reads each of 10, 100 and 1,000 EHRs, one
//! call after another and with calls in flight, against the seeded
//! reference CDR.
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a tool crate reports its measures on stdio"
)]

mod change;
mod core;
mod definition;
mod history;
mod jobs;
mod probe;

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
    /// The execution core: timer bursts on two replicas, a replica killed
    /// mid-burst, and scope leaves.
    Core(core::Options),
    /// Definition load and materialisation: referenced against nested
    /// plans, and executions created and activated at the reference load.
    Definition(definition::Options),
    /// The worklist access probe: whether the caller reads each EHR,
    /// against the seeded reference CDR.
    Probe(probe::Options),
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
        Command::Core(options) => runtime.block_on(core::run(&options)).map_err(report),
        Command::Definition(options) => runtime.block_on(definition::run(&options)).map_err(report),
        Command::Probe(options) => runtime.block_on(probe::run(&options)).map_err(report),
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
