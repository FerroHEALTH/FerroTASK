// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The command line: the family's `serve`, `config check` and
//! `healthcheck`, and `migrate`, which applies the store's migrations under
//! the schema owner's credential.

use clap::{Parser, Subcommand};
use ferrohealth_server::cli::{Common, ConfigArgs};

/// The `ferrotask` command line.
#[derive(Debug, Parser)]
#[command(name = "ferrotask", version, about = "The FerroTASK server")]
pub struct Cli {
    /// `--config` and `--set`, which every subcommand takes.
    #[command(flatten)]
    pub config: ConfigArgs,
    /// The job to run.
    #[command(subcommand)]
    pub command: Command,
}

/// The jobs of the binary.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// `serve`, `config check` and `healthcheck`.
    #[command(flatten)]
    Common(Common),
    /// Applies the store's pending migrations under the schema owner's
    /// credential (`store.owner_url_file`), then exits.
    Migrate,
}
