// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The command line of the `ferrotask` binary.
//!
//! It carries the family's `serve`, `config check` and `healthcheck`;
//! `migrate`, which applies the store's migrations under the schema owner's
//! credential and seeds the runtime settings; `anchor sign`, the signer
//! role's scheduled job; `verify`, which checks the history chains, their
//! anchors and the published heads; and `keys journal-key` and
//! `keys anchor-key`, which make a key.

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
    /// The signer role's jobs.
    Anchor {
        /// The job to run.
        #[command(subcommand)]
        command: AnchorCommand,
    },
    /// Checks the history chains against their signed anchors, the head
    /// checkpoints against their leaves and the heads the sink holds
    /// against the store, under the anchor certificates
    /// (`keys.anchor_file`, `keys.anchor_certificate_files`); exits 1 when
    /// anything does not verify.
    Verify,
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
    /// Writes a new RFC 9980 ML-DSA-65+Ed25519 anchor key, ASCII-armored,
    /// to standard output, for `keys.anchor_file`; it reads no
    /// configuration.
    AnchorKey,
}

/// The signer role's jobs.
#[derive(Debug, Subcommand)]
pub enum AnchorCommand {
    /// Anchors every history segment past its retention, writes a head
    /// checkpoint over every active chain head, and publishes every
    /// unpublished checkpoint to the sink (`journal.sink`), signed with the
    /// anchor key (`keys.anchor_file`). The deployment runs it hourly.
    Sign,
}
