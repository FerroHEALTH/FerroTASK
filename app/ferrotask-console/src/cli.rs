// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The command line: one binary, one subcommand per job.
//!
//! `serve` runs the console, `config check` reads and resolves the
//! configuration the way `serve` would and exits, and `healthcheck` asks the
//! console on this host for its readiness, for a container runtime with no
//! HTTP client of its own. `--version` reports the package version and the
//! commit the build names. No specification governs the command line: our own
//! design.

use std::sync::LazyLock;

use clap::Parser;
use ferrohealth_server::cli::{Common, ConfigArgs};

/// The `--version` text, the package version and the revision the release
/// lane names as `FERROTASK_GIT_SHA` at compile time.
static LONG_VERSION: LazyLock<String> =
    LazyLock::new(|| long_version(env!("CARGO_PKG_VERSION"), option_env!("FERROTASK_GIT_SHA")));

/// Returns the `--version` text of `version` built from `revision`, or
/// naming the revision unknown for a build that names none.
fn long_version(version: &str, revision: Option<&str>) -> String {
    // NOTE: no specification governs this: our own design; an empty revision names
    // none, so a local build never shows a blank commit.
    let revision = revision.filter(|revision| !revision.is_empty());
    format!("{version} (revision {})", revision.unwrap_or("unknown"))
}

/// The `ferrotask-console` command line.
#[derive(Debug, Parser, PartialEq, Eq)]
#[command(
    name = "ferrotask-console",
    version,
    long_version = LONG_VERSION.as_str(),
    about = "The FerroTASK operator console"
)]
pub struct Cli {
    /// `--config`, the file to read in place of the one
    /// `FERROTASK_CONSOLE_CONFIG` names, and the `--set key=value` pairs
    /// applied last.
    #[command(flatten)]
    pub config: ConfigArgs,
    /// The job to run: `serve`, `config check` or `healthcheck`, the jobs
    /// every FerroHEALTH binary shares.
    #[command(subcommand)]
    pub command: Common,
}

#[cfg(test)]
mod tests {
    use super::{Cli, long_version};
    use clap::{CommandFactory, Parser};
    use ferrohealth_server::cli::{Common, ConfigCommand};

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_job_parses_with_and_without_a_configuration_file() {
        for (args, command) in [
            (vec!["ferrotask-console", "serve"], Common::Serve),
            (
                vec!["ferrotask-console", "config", "check"],
                Common::Config {
                    command: ConfigCommand::Check,
                },
            ),
            (
                vec!["ferrotask-console", "healthcheck"],
                Common::Healthcheck,
            ),
        ] {
            let parsed = Cli::try_parse_from(&args).expect("the job parses");
            assert_eq!(command, parsed.command, "{args:?}");
            assert_eq!(None, parsed.config.config, "{args:?}");
        }
        let parsed =
            Cli::try_parse_from(["ferrotask-console", "serve", "--config", "console.toml"])
                .expect("the job parses");
        assert_eq!(Some("console.toml".into()), parsed.config.config);
    }

    #[test]
    fn the_long_version_names_the_revision_the_build_names() {
        assert_eq!(
            "1.2.3 (revision 0123456789abcdef0123456789abcdef01234567)",
            long_version("1.2.3", Some("0123456789abcdef0123456789abcdef01234567"))
        );
    }

    #[test]
    fn a_build_that_names_no_revision_reports_it_unknown() {
        assert_eq!("1.2.3 (revision unknown)", long_version("1.2.3", None));
        assert_eq!("1.2.3 (revision unknown)", long_version("1.2.3", Some("")));
    }

    #[test]
    fn the_version_flag_reports_the_package_version_and_the_revision() {
        let shown = Cli::command().render_long_version();
        assert!(
            shown.starts_with(&format!(
                "ferrotask-console {} (revision ",
                env!("CARGO_PKG_VERSION")
            )),
            "{shown}"
        );
    }
}
