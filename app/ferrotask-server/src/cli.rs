// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The command line of the `ferrotask` binary.
//!
//! It carries the family's `serve`, `config check` and `healthcheck`;
//! `migrate`, which applies the store's migrations under the schema owner's
//! credential and seeds the runtime settings; `erasure run`, the privacy
//! role's erasure; `keys journal-key`, which makes a journal key; and
//! `keys rotate-lookup`.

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
    /// The privacy role's erasures by crypto-shredding.
    Erasure {
        /// The job to run.
        #[command(subcommand)]
        command: ErasureCommand,
    },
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
    /// Re-indexes every subject key under the lookup key `--to`, which
    /// `keys.lookup` lists, and names it current; run as the application
    /// role (`store.url`) with the key-encryption key (`keys.kek`).
    RotateLookup {
        /// The id of the new current lookup key.
        #[arg(long)]
        to: String,
    },
}

/// The privacy role's erasure jobs.
#[derive(Debug, Subcommand)]
pub enum ErasureCommand {
    /// Erases one subject, or drains the erasure queue, as the privacy role
    /// (`store.url`) under the lookup keys (`keys.lookup`); it holds no
    /// key-encryption key and decrypts nothing.
    Run {
        /// The EHR id to erase, for a controller's GDPR Art 17 request.
        #[arg(long, conflicts_with = "pending", required_unless_present = "pending")]
        ehr: Option<String>,
        /// Drains the queued erasure requests.
        #[arg(long)]
        pending: bool,
    },
}
