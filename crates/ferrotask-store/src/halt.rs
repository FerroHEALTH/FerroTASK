// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt switches of a recall (`docs/architecture.md` sections 8.1 and
//! 25.10).
//!
//! The `halt` table is append only: each halt and each release is a row
//! written with its journal entry in one transaction, and a switch's state
//! is its latest row whose entry no fork record superseded. Safe mode holds
//! the global halt on (section 25.1). A halt is taken while the sink cannot
//! be written and in safe mode before the replay; a release is not. No
//! specification governs this: our own design.

use std::collections::BTreeSet;

use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::journal::{
    Appended, EntryType, JournalError, JournalSigner, SinkView, append, safe_mode,
};

/// What a halt switch covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// Every artefact.
    Global,
    /// One artefact, by its SHA-256 content hash.
    Artefact([u8; 32]),
}

impl Scope {
    const fn name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Artefact(_) => "artefact",
        }
    }

    const fn hash(&self) -> Option<&[u8; 32]> {
        match self {
            Self::Global => None,
            Self::Artefact(hash) => Some(hash),
        }
    }
}

/// The halts in force.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Halts {
    /// Whether the global halt's switch is on.
    pub global: bool,
    /// Whether safe mode holds the global halt on.
    pub safe_mode: bool,
    /// The halted artefacts' content hashes.
    pub artefacts: BTreeSet<[u8; 32]>,
}

impl Halts {
    /// Returns whether every artefact is halted: the global switch or safe
    /// mode.
    #[must_use]
    pub const fn all(&self) -> bool {
        self.global || self.safe_mode
    }

    /// Returns whether the artefact with content hash `hash` is halted.
    #[must_use]
    pub fn halts(&self, hash: &[u8; 32]) -> bool {
        self.all() || self.artefacts.contains(hash)
    }
}

/// A halt write or read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HaltError {
    /// A statement failed.
    #[error("a halt statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal write failed, which refuses the change.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A halt entry could not be written or read.
    #[error("a halt journal entry could not be written or read")]
    Entry(#[source] serde_json::Error),
    /// A replayed entry names an artefact hash that is not 32 bytes of
    /// hexadecimal, or another scope.
    #[error("a replayed halt entry names no scope this build reads")]
    Scope,
}

/// A halt switch's journal entry.
#[derive(serde::Serialize, serde::Deserialize)]
struct Entry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    scope: &'a str,
    artefact_hash: Option<String>,
    set_by: &'a str,
    reason: &'a str,
}

/// One change of a halt switch: who makes it and why.
#[derive(Debug, Clone, Copy)]
pub struct Change<'a> {
    /// The switch.
    pub scope: Scope,
    /// Whether the change halts or releases.
    pub halted: bool,
    /// The subject of the person who makes it.
    pub set_by: &'a str,
    /// Why.
    pub reason: &'a str,
}

/// Writes `change` with its journal entry inside `tx`, checked against
/// `view`, and returns the entry.
///
/// # Errors
///
/// Returns [`HaltError::Journal`] when the journal refuses the change, a
/// release during a sink outage or in safe mode before the replay among
/// them, and [`HaltError::Store`] when the insert fails; the caller's
/// transaction then fails and nothing is stored.
pub async fn set(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    change: Change<'_>,
) -> Result<Appended, HaltError> {
    let kind = if change.halted {
        EntryType::Halt
    } else {
        EntryType::HaltRelease
    };
    let entry = RawValue::from_string(
        serde_json::to_string(&Entry {
            kind: kind.name(),
            scope: change.scope.name(),
            artefact_hash: change.scope.hash().map(hex::encode),
            set_by: change.set_by,
            reason: change.reason,
        })
        .map_err(HaltError::Entry)?,
    )
    .map_err(HaltError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    insert(tx, change, &appended).await?;
    Ok(appended)
}

async fn insert(
    tx: &mut PgConnection,
    change: Change<'_>,
    appended: &Appended,
) -> Result<(), HaltError> {
    sqlx::query(
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(change.scope.name())
    .bind(change.scope.hash().map(<[u8; 32]>::as_slice))
    .bind(change.halted)
    .bind(change.set_by)
    .bind(change.reason)
    .bind(appended.entry_hash.as_slice())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Reads the halts in force inside `tx`, so an acting transaction sees the
/// committed switches and safe mode.
///
/// # Errors
///
/// Returns [`HaltError::Store`] when a read fails.
pub async fn in_force(tx: &mut PgConnection) -> Result<Halts, HaltError> {
    let rows: Vec<(Option<Vec<u8>>, bool)> = sqlx::query_as(
        "SELECT DISTINCT ON (scope, artefact_hash) artefact_hash, halted FROM halt h \
         WHERE NOT EXISTS (SELECT 1 FROM journal_outbox o \
           WHERE o.entry_hash = h.journal_entry AND o.superseded_by IS NOT NULL) \
         ORDER BY scope, artefact_hash, halt_id DESC",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut halts = Halts {
        safe_mode: safe_mode(tx).await?.is_some(),
        ..Halts::default()
    };
    for (hash, halted) in rows {
        if !halted {
            continue;
        }
        match hash {
            None => halts.global = true,
            Some(hash) => {
                let hash: [u8; 32] = hash
                    .as_slice()
                    .try_into()
                    .map_err(|_not_32| sqlx::Error::Decode("a halt hash is 32 bytes".into()))?;
                halts.artefacts.insert(hash);
            }
        }
    }
    Ok(halts)
}

/// Applies the halt change of a replayed journal entry of type `kind` under
/// its original entry `appended` (`docs/architecture.md` section 25.1,
/// step 2).
///
/// # Errors
///
/// Returns [`HaltError::Entry`] or [`HaltError::Scope`] for an entry that
/// does not read as a halt change, and [`HaltError::Store`] when the
/// insert fails.
pub async fn replay(
    tx: &mut PgConnection,
    kind: EntryType,
    entry: &RawValue,
    appended: &Appended,
) -> Result<(), HaltError> {
    let read: Entry<'_> = serde_json::from_str(entry.get()).map_err(HaltError::Entry)?;
    let scope = match (read.scope, read.artefact_hash.as_deref()) {
        ("global", None) => Scope::Global,
        ("artefact", Some(hash)) => Scope::Artefact(
            hex::decode(hash)
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .ok_or(HaltError::Scope)?,
        ),
        _ => return Err(HaltError::Scope),
    };
    insert(
        tx,
        Change {
            scope,
            halted: kind == EntryType::Halt,
            set_by: read.set_by,
            reason: read.reason,
        },
        appended,
    )
    .await
}
