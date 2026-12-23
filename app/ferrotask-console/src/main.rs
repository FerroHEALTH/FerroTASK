// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `ferrotask-console` binary: it reads the console's file, signs in at
//! the provider it names, and runs the Laravel for Rust app. Three jobs run
//! before any of that: `--version`, `healthcheck`, the image's probe, and `config check`,
//! which checks the file and exits without reaching the provider.

use std::process::ExitCode;

fn main() -> ExitCode {
    let job: Vec<String> = std::env::args().skip(1).take(2).collect();
    match job
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["healthcheck"] => app::healthcheck::probe(),
        ["--version"] => version(),
        ["config", "check"] => {
            match app::config::Config::load().and_then(|config| config.resolve()) {
                Ok(_) => ExitCode::SUCCESS,
                Err(error) => report(&error),
            }
        }
        _ => match app::console::boot().and_then(app::console::run) {
            Ok(code) => code,
            Err(error) => report(&error),
        },
    }
}

/// Prints the version and the commit this binary was built from, which the
/// release rehearsal reads back from the packaged binary.
#[expect(
    clippy::print_stdout,
    reason = "`--version` answers on standard output, as every command line tool does"
)]
fn version() -> ExitCode {
    let commit = app::about::BUILD.commit;
    if commit.is_empty() {
        println!("ferrotask-console {}", env!("CARGO_PKG_VERSION"));
    } else {
        println!("ferrotask-console {} ({commit})", env!("CARGO_PKG_VERSION"));
    }
    ExitCode::SUCCESS
}

#[expect(
    clippy::print_stderr,
    reason = "a binary that cannot start says why on its standard error before any log runs"
)]
fn report(error: &app::config::error::Error) -> ExitCode {
    eprintln!("ferrotask-console: {error}");
    for cause in std::iter::successors(std::error::Error::source(error), |cause| cause.source()) {
        eprintln!("  {cause}");
    }
    ExitCode::FAILURE
}
