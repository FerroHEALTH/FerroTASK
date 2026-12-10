// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `deployment` table (`docs/architecture.md` sections 8.1 and 25.10).
//!
//! A deployment binds an approved artefact to what it serves. Its rows are
//! versioned: each change is a new version of one deployment id, written
//! with its control-plane journal entry in one transaction, and the current
//! deployment is its latest version. [`readiness`] reads whether an
//! artefact may be deployed: approved for exactly the OPT hashes it names,
//! not retired, and halted neither globally nor itself. No specification
//! governs this: our own design.

use std::fmt;

use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::artefact::{ArtefactError, Use, admit};
use crate::journal::{JournalError, JournalSigner, append};

/// The id of a deployment, a UUID the store makes for its first version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeploymentId(String);

impl DeploymentId {
    /// Takes `id`, a deployment id as the store wrote it.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the id.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeploymentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why an artefact may not be deployed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unready {
    /// The store holds no artefact of that hash.
    Unknown,
    /// No approval covers the artefact with these OPT hashes, or the latest
    /// is a draft (section 10.2).
    NotApproved,
    /// The latest approval for these OPT hashes retired it (section 25.10).
    Retired,
    /// The global halt is set (section 25.10).
    HaltedGlobally,
    /// The artefact's own halt is set (section 25.10).
    Halted,
}

impl fmt::Display for Unready {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unknown => "no artefact of that hash is uploaded",
            Self::NotApproved => "the artefact is not approved for these OPTs",
            Self::Retired => "the artefact is retired",
            Self::HaltedGlobally => "the global halt is set",
            Self::Halted => "the artefact is halted",
        })
    }
}

/// A deployment statement that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DeploymentError {
    /// The store refused a statement.
    #[error("a deployment statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal entry could not be written, which refuses the change.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The journal entry could not be framed.
    #[error("the deployment's journal entry could not be framed")]
    Frame(#[source] serde_json::Error),
    /// The artefact's approval could not be read.
    #[error("the artefact's approval could not be read")]
    Artefact(#[source] ArtefactError),
    /// The deployment id names no deployment.
    #[error("no deployment {0} exists")]
    UnknownDeployment(DeploymentId),
}

/// Returns whether the artefact `artefact_hash` may be deployed against the
/// OPTs `template_hashes`, in any order.
///
/// The artefact is admitted as [`artefact::admit`](crate::artefact::admit)
/// admits a deployment, under its shared lock, so a retirement waits for
/// the writing transaction; its latest approval must cover exactly these
/// OPT hashes, and neither halt may be set.
///
/// # Errors
///
/// Returns [`DeploymentError::Artefact`] when the approval does not read and
/// [`DeploymentError::Store`] when a read fails.
pub async fn readiness(
    conn: &mut PgConnection,
    artefact_hash: &[u8; 32],
    template_hashes: &[[u8; 32]],
) -> Result<Result<(), Unready>, DeploymentError> {
    match admit(&mut *conn, artefact_hash, Use::Deployment).await {
        Ok(()) => {}
        Err(ArtefactError::Unknown) => return Ok(Err(Unready::Unknown)),
        Err(ArtefactError::NotApproved) => return Ok(Err(Unready::NotApproved)),
        Err(ArtefactError::Retired) => return Ok(Err(Unready::Retired)),
        Err(other) => return Err(DeploymentError::Artefact(other)),
    }
    let templates: Vec<&[u8]> = template_hashes.iter().map(<[u8; 32]>::as_slice).collect();
    let covered: bool = sqlx::query_scalar(
        "SELECT template_hashes @> $2 AND template_hashes <@ $2 \
         AND cardinality(template_hashes) = cardinality($2) FROM approval \
         WHERE artefact_hash = $1 ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(artefact_hash.as_slice())
    .bind(&templates)
    .fetch_one(&mut *conn)
    .await?;
    if !covered {
        return Ok(Err(Unready::NotApproved));
    }
    let global: Option<bool> = sqlx::query_scalar(
        "SELECT halted FROM halt WHERE scope = 'global' ORDER BY halt_id DESC LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await?;
    if global == Some(true) {
        return Ok(Err(Unready::HaltedGlobally));
    }
    let own: Option<bool> = sqlx::query_scalar(
        "SELECT halted FROM halt WHERE scope = 'artefact' AND artefact_hash = $1 \
         ORDER BY halt_id DESC LIMIT 1",
    )
    .bind(artefact_hash.as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    if own == Some(true) {
        return Ok(Err(Unready::Halted));
    }
    Ok(Ok(()))
}

/// One version of a deployment to write.
#[derive(Debug)]
pub struct NewVersion<'a> {
    /// The deployment it versions; `None` makes a new deployment.
    pub deployment: Option<&'a DeploymentId>,
    /// The artefact it binds.
    pub artefact_hash: &'a [u8; 32],
    /// What it serves: hooks, guideline sets, triggers, timeouts and
    /// windows, as a JSON object.
    pub settings: &'a RawValue,
    /// The subject of the person who set it.
    pub set_by: &'a str,
}

/// A written deployment version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// The deployment id.
    pub deployment: DeploymentId,
    /// The version written.
    pub version: i32,
    /// The journal sequence of its entry.
    pub journal_seq: i64,
}

/// The journal entry of a deployment version.
#[derive(serde::Serialize)]
struct Entry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    deployment_id: &'a str,
    version: i32,
    artefact_hash: String,
    set_by: &'a str,
}

/// The advisory lock that serialises the versions of every deployment.
const WRITE_LOCK: i64 = 0x4654_4445_504c_4f01;

/// Takes the deployment write lock for the rest of `tx`, so a readiness read
/// and the write after it see no concurrent deployment change.
///
/// # Errors
///
/// Returns [`DeploymentError::Store`] when the lock statement fails.
pub async fn lock(tx: &mut Transaction<'_, Postgres>) -> Result<(), DeploymentError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(WRITE_LOCK)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Writes `new` as the next version of its deployment, with its journal
/// entry signed by `signer`, in `tx`.
///
/// # Errors
///
/// Returns [`DeploymentError::UnknownDeployment`] when `new` names a
/// deployment that does not exist, [`DeploymentError::Journal`] when the
/// entry cannot be written, which refuses the change, and
/// [`DeploymentError::Store`] when a statement fails.
pub async fn write(
    tx: &mut Transaction<'_, Postgres>,
    new: &NewVersion<'_>,
    signer: &dyn JournalSigner,
) -> Result<Written, DeploymentError> {
    let (deployment, version) = match new.deployment {
        None => {
            let id: String = sqlx::query_scalar("SELECT gen_random_uuid()::text")
                .fetch_one(&mut **tx)
                .await?;
            (DeploymentId::new(id), 1)
        }
        Some(existing) => {
            let latest: Option<i32> = sqlx::query_scalar(
                "SELECT max(version) FROM deployment WHERE deployment_id = $1::uuid",
            )
            .bind(existing.as_str())
            .fetch_one(&mut **tx)
            .await?;
            let latest =
                latest.ok_or_else(|| DeploymentError::UnknownDeployment(existing.clone()))?;
            let next = latest
                .checked_add(1)
                .ok_or_else(|| DeploymentError::UnknownDeployment(existing.clone()))?;
            (existing.clone(), next)
        }
    };
    let entry = serde_json::value::to_raw_value(&Entry {
        kind: "deployment",
        deployment_id: deployment.as_str(),
        version,
        artefact_hash: hex::encode(new.artefact_hash),
        set_by: new.set_by,
    })
    .map_err(DeploymentError::Frame)?;
    let journal_seq = append(tx, signer, &entry).await?;
    let entry_hash: Vec<u8> =
        sqlx::query_scalar("SELECT entry_hash FROM journal_outbox WHERE seq = $1")
            .bind(journal_seq)
            .fetch_one(&mut **tx)
            .await?;
    sqlx::query(
        "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, \
         journal_entry) VALUES ($1::uuid, $2, $3, $4::jsonb, $5, $6)",
    )
    .bind(deployment.as_str())
    .bind(version)
    .bind(new.artefact_hash.as_slice())
    .bind(new.settings.get())
    .bind(new.set_by)
    .bind(entry_hash)
    .execute(&mut **tx)
    .await?;
    Ok(Written {
        deployment,
        version,
        journal_seq,
    })
}

/// The current version of a deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    /// The version.
    pub version: i32,
    /// The artefact it binds.
    pub artefact_hash: Vec<u8>,
    /// What it serves, as JSON.
    pub settings: String,
}

/// Returns the current version of `deployment`, `None` when it has none.
///
/// # Errors
///
/// Returns [`DeploymentError::Store`] when the read fails.
pub async fn current(
    conn: &mut PgConnection,
    deployment: &DeploymentId,
) -> Result<Option<Current>, DeploymentError> {
    let row: Option<(i32, Vec<u8>, String)> = sqlx::query_as(
        "SELECT version, artefact_hash, settings::text FROM deployment \
         WHERE deployment_id = $1::uuid ORDER BY version DESC LIMIT 1",
    )
    .bind(deployment.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(version, artefact_hash, settings)| Current {
        version,
        artefact_hash,
        settings,
    }))
}
