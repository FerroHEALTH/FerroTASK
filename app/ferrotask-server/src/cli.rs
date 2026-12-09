// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The command line of the `ferrotask` binary.
//!
//! It carries the family's `serve`, `config check` and `healthcheck`;
//! `migrate`, which applies the store's migrations under the schema owner's
//! credential and seeds the runtime settings; and `keys journal-key`, which
//! makes a journal key.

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
    /// credential (`store.owner_url_file`), then seeds and migrates the
    /// runtime settings under the journal key (`keys.journal_file`).
    Migrate,
    /// Key material the bootstrap file names.
    Keys {
        /// The key to make.
        #[command(subcommand)]
        command: KeysCommand,
    },
}

/// The keys `ferrotask keys` makes.
#[derive(Debug, Subcommand)]
pub enum KeysCommand {
    /// Writes a new RFC 9980 ML-DSA-65+Ed25519 journal key, ASCII-armored,
    /// to standard output, for `keys.journal_file`; it reads no
    /// configuration.
    JournalKey,
}
