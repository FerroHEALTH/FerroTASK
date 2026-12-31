// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `deployment` table (`docs/architecture.md` sections 8.1 and 25.10).
//!
//! A deployment binds an approved artefact to what it serves. Its rows are
//! versioned: each change is a new version of one deployment id, written
//! with its control-plane journal entry in one transaction, and the current
//! deployment is its latest version. The entry carries the version whole,
//! settings included, so a replay after a restore writes it again under
//! its original entry ([`replay`]). [`readiness`] reads whether an
//! artefact may be deployed: approved for exactly the OPT hashes it names,
//! not retired, and halted neither globally nor itself. No specification
//! governs this: our own design.

use std::fmt;

use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{DeploymentKey, Sort};
use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::artefact::{ArtefactError, Use, admit};
use crate::halt::{HaltError, in_force};
use crate::journal::{JournalError, JournalSigner, SinkView, append};
use crate::page::{self, Window};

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
    /// The global halt is set, or safe mode holds it (section 25.10).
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
    /// A replayed journal entry does not read as a deployment version.
    #[error("the deployment's journal entry does not read")]
    Entry(#[source] serde_json::Error),
    /// A replayed journal entry names no 32-byte artefact hash.
    #[error("the deployment's journal entry names no artefact hash")]
    ArtefactHash,
    /// The halts in force could not be read.
    #[error("the halts in force could not be read")]
    Halt(#[source] HaltError),
    /// The artefact's approval could not be read.
    #[error("the artefact's approval could not be read")]
    Artefact(#[source] ArtefactError),
    /// A deployed artefact's kind is none this build reads.
    #[error("a deployed artefact's kind is none this build reads")]
    Kind,
    /// The deployment id names no deployment.
    #[error("no deployment {0} exists")]
    UnknownDeployment(DeploymentId),
    /// The deployment is withdrawn, so it takes no further version.
    #[error("the deployment {0} is withdrawn")]
    Withdrawn(DeploymentId),
    /// The deployment's latest version is not the one the change names.
    #[error("the deployment's latest version is {latest}, not {preceding}")]
    Stale {
        /// The version the change names as its predecessor.
        preceding: i32,
        /// The latest version.
        latest: i32,
    },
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
/// Returns [`DeploymentError::Artefact`] when the approval does not read,
/// [`DeploymentError::Halt`] when the halts do not read, and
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
    let halts = in_force(&mut *conn).await.map_err(DeploymentError::Halt)?;
    if halts.all() {
        return Ok(Err(Unready::HaltedGlobally));
    }
    if halts.halts(artefact_hash) {
        return Ok(Err(Unready::Halted));
    }
    Ok(Ok(()))
}

/// One version of a deployment to write.
#[derive(Debug)]
pub struct NewVersion<'a> {
    /// The deployment it versions; `None` makes a new deployment.
    pub deployment: Option<&'a DeploymentId>,
    /// The version the new one must follow, when the caller names one.
    pub preceding: Option<i32>,
    /// The artefact it binds.
    pub artefact_hash: &'a [u8; 32],
    /// What it serves: hooks, guideline sets, triggers, timeouts and
    /// windows, as a JSON object.
    pub settings: &'a RawValue,
    /// The subject of the person who set it.
    pub set_by: &'a str,
    /// Whether the version withdraws the deployment, which then serves
    /// nothing and takes no further version.
    pub withdrawn: bool,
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
#[derive(serde::Serialize, serde::Deserialize)]
struct Entry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    deployment_id: &'a str,
    version: i32,
    artefact_hash: String,
    #[serde(borrow)]
    settings: &'a RawValue,
    set_by: &'a str,
    withdrawn: bool,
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
/// entry signed by `signer` under the sink as `view` last saw it, in `tx`.
///
/// # Errors
///
/// Returns [`DeploymentError::UnknownDeployment`] when `new` names a
/// deployment that does not exist, [`DeploymentError::Withdrawn`] when it
/// is withdrawn, [`DeploymentError::Stale`] when its
/// latest version is not `new.preceding`, [`DeploymentError::Journal`] when the
/// entry cannot be written, which refuses the change, and
/// [`DeploymentError::Store`] when a statement fails.
pub async fn write(
    tx: &mut Transaction<'_, Postgres>,
    new: &NewVersion<'_>,
    signer: &dyn JournalSigner,
    view: SinkView,
) -> Result<Written, DeploymentError> {
    let (deployment, version) = match new.deployment {
        None => {
            let id: String = sqlx::query_scalar("SELECT gen_random_uuid()::text")
                .fetch_one(&mut **tx)
                .await?;
            (DeploymentId::new(id), 1)
        }
        Some(existing) => {
            let found: Option<(i32, bool)> = sqlx::query_as(
                "SELECT version, withdrawn FROM deployment WHERE deployment_id = $1::uuid \
                 ORDER BY version DESC LIMIT 1",
            )
            .bind(existing.as_str())
            .fetch_optional(&mut **tx)
            .await?;
            let (latest, withdrawn) =
                found.ok_or_else(|| DeploymentError::UnknownDeployment(existing.clone()))?;
            if withdrawn {
                return Err(DeploymentError::Withdrawn(existing.clone()));
            }
            if let Some(preceding) = new.preceding
                && preceding != latest
            {
                return Err(DeploymentError::Stale { preceding, latest });
            }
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
        settings: new.settings,
        set_by: new.set_by,
        withdrawn: new.withdrawn,
    })
    .map_err(DeploymentError::Frame)?;
    let appended = append(tx, signer, &entry, view).await?;
    insert(tx, &deployment, version, new, &appended.entry_hash).await?;
    Ok(Written {
        deployment,
        version,
        journal_seq: appended.seq,
    })
}

/// Inserts the row of `new` as `version` of `deployment`, written under the
/// journal entry `entry_hash`.
async fn insert(
    conn: &mut PgConnection,
    deployment: &DeploymentId,
    version: i32,
    new: &NewVersion<'_>,
    entry_hash: &[u8; 32],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, \
         withdrawn, journal_entry) VALUES ($1::uuid, $2, $3, $4::jsonb, $5, $6, $7)",
    )
    .bind(deployment.as_str())
    .bind(version)
    .bind(new.artefact_hash.as_slice())
    .bind(new.settings.get())
    .bind(new.set_by)
    .bind(new.withdrawn)
    .bind(entry_hash.as_slice())
    .execute(conn)
    .await?;
    Ok(())
}

/// Writes again, under its original entry `entry_hash`, the deployment
/// version a replayed `deployment` entry carries, and returns whether it
/// was written (`docs/architecture.md` section 25.1, step 2).
///
/// A version naming an artefact the restored store does not hold, one
/// whose upload the replay refused as `changed_opt`, is not written, so
/// the deployment serves nothing.
///
/// # Errors
///
/// Returns [`DeploymentError::Entry`] or [`DeploymentError::ArtefactHash`]
/// for an entry that does not read, and [`DeploymentError::Store`] when a
/// statement fails.
pub async fn replay(
    conn: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, DeploymentError> {
    let read: Entry<'_> = serde_json::from_str(entry.get()).map_err(DeploymentError::Entry)?;
    let artefact_hash: [u8; 32] = hex::decode(&read.artefact_hash)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(DeploymentError::ArtefactHash)?;
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM artefact WHERE content_hash = $1)")
            .bind(artefact_hash.as_slice())
            .fetch_one(&mut *conn)
            .await?;
    if !held {
        return Ok(false);
    }
    insert(
        conn,
        &DeploymentId::new(read.deployment_id),
        read.version,
        &NewVersion {
            deployment: None,
            preceding: None,
            artefact_hash: &artefact_hash,
            settings: read.settings,
            set_by: read.set_by,
            withdrawn: read.withdrawn,
        },
        entry_hash,
    )
    .await?;
    Ok(true)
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
    /// The subject of the person who wrote it.
    pub set_by: String,
    /// When it was written, RFC 3339 in UTC.
    pub set_at: String,
    /// Whether it withdraws the deployment.
    pub withdrawn: bool,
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
    let row: Option<(i32, Vec<u8>, String, String, String, bool)> = sqlx::query_as(
        "SELECT version, artefact_hash, settings::text, set_by, \
         to_char(set_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), withdrawn \
         FROM deployment WHERE deployment_id = $1::uuid ORDER BY version DESC LIMIT 1",
    )
    .bind(deployment.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(
        |(version, artefact_hash, settings, set_by, set_at, withdrawn)| Current {
            version,
            artefact_hash,
            settings,
            set_by,
            set_at,
            withdrawn,
        },
    ))
}

/// Returns the content hash of every artefact a deployment has bound, each
/// with the hashes of the OPTs it compiled against, withdrawn deployments
/// and superseded versions included.
///
/// # Errors
///
/// Returns [`DeploymentError::Store`] when the read fails or a hash is of
/// another length.
pub async fn artefacts(
    conn: &mut PgConnection,
) -> Result<Vec<([u8; 32], Vec<[u8; 32]>)>, DeploymentError> {
    let rows: Vec<(Vec<u8>, Vec<Vec<u8>>)> = sqlx::query_as(
        "SELECT d.artefact_hash, \
         coalesce(array_agg(a.template_hash ORDER BY a.template_hash) \
           FILTER (WHERE a.template_hash IS NOT NULL), '{}') \
         FROM (SELECT DISTINCT artefact_hash FROM deployment) d \
         LEFT JOIN artefact_template a ON a.artefact_hash = d.artefact_hash \
         GROUP BY d.artefact_hash ORDER BY d.artefact_hash",
    )
    .fetch_all(conn)
    .await?;
    let hash = |bytes: Vec<u8>| {
        <[u8; 32]>::try_from(bytes.as_slice())
            .map_err(|length| DeploymentError::Store(sqlx::Error::Decode(Box::new(length))))
    };
    rows.into_iter()
        .map(|(artefact, templates)| {
            Ok((
                hash(artefact)?,
                templates.into_iter().map(hash).collect::<Result<_, _>>()?,
            ))
        })
        .collect()
}

/// One version of a deployment as its revision history lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// The version.
    pub version: i32,
    /// The subject of the person who wrote it.
    pub set_by: String,
    /// When it was written, RFC 3339 in UTC.
    pub set_at: String,
    /// Whether it withdraws the deployment.
    pub withdrawn: bool,
}

/// Returns every version of `deployment`, oldest first; empty when it has
/// none.
///
/// # Errors
///
/// Returns [`DeploymentError::Store`] when the read fails.
pub async fn revisions(
    conn: &mut PgConnection,
    deployment: &DeploymentId,
) -> Result<Vec<Revision>, DeploymentError> {
    let rows: Vec<(i32, String, String, bool)> = sqlx::query_as(
        "SELECT version, set_by, \
         to_char(set_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), withdrawn \
         FROM deployment WHERE deployment_id = $1::uuid ORDER BY version",
    )
    .bind(deployment.as_str())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(version, set_by, set_at, withdrawn)| Revision {
            version,
            set_by,
            set_at,
            withdrawn,
        })
        .collect())
}

/// One deployment at its latest version, as a listing names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The deployment id.
    pub deployment: DeploymentId,
    /// The kind of the artefact it binds.
    pub kind: ArtefactKind,
    /// The complete identifier of that artefact.
    pub declared_id: String,
    /// The latest version.
    pub current: Current,
}

/// Returns the deployments `window` selects that are not withdrawn, each at
/// its latest version, in the order `sort` names, the deployment id last.
///
/// The order is over the latest versions the statement chooses, so no
/// index holds it; the deployments are one row for each artefact an
/// operator deploys.
///
/// # Errors
///
/// Returns [`DeploymentError::Kind`] for an artefact kind this build does
/// not read and [`DeploymentError::Store`] when the read fails.
pub async fn listed(
    conn: &mut PgConnection,
    sort: Sort<DeploymentKey>,
    window: Window,
) -> Result<Vec<Listed>, DeploymentError> {
    type Row = (String, String, String, i32, Vec<u8>, String, String, String);
    let direction = page::keyword(sort.direction);
    let lead = match sort.key {
        DeploymentKey::Deployment => String::new(),
        DeploymentKey::Definition => format!("a.declared_id {direction}, "),
        DeploymentKey::Time => format!("d.set_at {direction}, "),
    };
    let rows: Vec<Row> = window
        .bind(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT d.deployment_id::text, a.kind, a.declared_id, d.version, d.artefact_hash, \
             d.settings::text, d.set_by, \
             to_char(d.set_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
             FROM (SELECT DISTINCT ON (deployment_id) * FROM deployment \
                   ORDER BY deployment_id, version DESC) d \
             JOIN artefact a ON a.content_hash = d.artefact_hash WHERE NOT d.withdrawn \
             ORDER BY {lead}d.deployment_id {direction} OFFSET $1 LIMIT $2",
        ))))
        .fetch_all(&mut *conn)
        .await?;
    rows.into_iter()
        .map(
            |(deployment, kind, declared_id, version, artefact_hash, settings, set_by, set_at)| {
                Ok(Listed {
                    deployment: DeploymentId::new(deployment),
                    kind: ArtefactKind::named(&kind).ok_or(DeploymentError::Kind)?,
                    declared_id,
                    current: Current {
                        version,
                        artefact_hash,
                        settings,
                        set_by,
                        set_at,
                        withdrawn: false,
                    },
                })
            },
        )
        .collect()
}

/// The deployment version a new work plan execution is created through.
///
/// A work plan definition is used through a deployment (the governance
/// profile, "Deployments"), so the store records it on the execution and
/// refuses one that is not the deployment's live latest version of the
/// definition the execution runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deployed {
    /// The deployment.
    pub deployment: DeploymentId,
    /// Its version the caller read.
    pub version: i32,
}

/// Every deployment whose latest version binds the artefact
/// `artefact_hash`, withdrawn ones among them, each with that version,
/// ordered by deployment id.
///
/// # Errors
///
/// Returns [`DeploymentError::Store`] when the read fails.
pub async fn of_artefact(
    conn: &mut PgConnection,
    artefact_hash: &[u8; 32],
) -> Result<Vec<(DeploymentId, Current)>, DeploymentError> {
    type Row = (String, i32, Vec<u8>, String, String, String, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT d.deployment_id::text, d.version, d.artefact_hash, d.settings::text, d.set_by, \
         to_char(d.set_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), d.withdrawn \
         FROM (SELECT DISTINCT ON (deployment_id) * FROM deployment \
               ORDER BY deployment_id, version DESC) d \
         WHERE d.artefact_hash = $1 ORDER BY d.deployment_id",
    )
    .bind(artefact_hash.as_slice())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(deployment, version, artefact_hash, settings, set_by, set_at, withdrawn)| {
                (
                    DeploymentId::new(deployment),
                    Current {
                        version,
                        artefact_hash,
                        settings,
                        set_by,
                        set_at,
                        withdrawn,
                    },
                )
            },
        )
        .collect())
}

/// Takes the deployment write lock in shared mode for the rest of the
/// caller's transaction, so no deployment version is written between a
/// read of a deployment and a write that relies on it, while two such
/// reads do not wait for each other.
///
/// # Errors
///
/// Returns the [`sqlx::Error`] of the lock statement.
pub(crate) async fn lock_shared(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
        .bind(WRITE_LOCK)
        .execute(conn)
        .await?;
    Ok(())
}

/// Why a deployment does not serve a new work plan execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undeployed {
    /// No deployment of that id exists.
    Unknown,
    /// The deployment is withdrawn.
    Withdrawn,
    /// A later version of the deployment was written since it was read.
    Changed,
    /// The deployment's latest version binds another definition version.
    OtherDefinition,
}

impl fmt::Display for Undeployed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unknown => "no such deployment exists",
            Self::Withdrawn => "the deployment is withdrawn",
            Self::Changed => "the deployment changed since it was read",
            Self::OtherDefinition => "the deployment binds another definition version",
        })
    }
}
