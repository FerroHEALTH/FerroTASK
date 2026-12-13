// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The stored artefacts as the REST API reads them (`docs/architecture.md`
//! sections 8.1 and 11.1).
//!
//! [`read`] and [`by_declared_id`] read one artefact with what its upload
//! recorded and its approval state, [`list`] every one, [`modules`] every
//! stored decision module with its OPTs, [`definitions`] reads every stored
//! Task Planning definition a new one may depend on, [`approved_templates`]
//! the OPT hashes the latest approval names, and [`templates`] the OPTs
//! stored under those hashes. [`work_plan_of`] reads the work plan an
//! execution runs through [`parsed`], which parses each definition once per
//! content hash per process: an artefact is immutable by its hash, so a
//! parsed one never goes stale. No specification governs this: our own
//! design.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use sqlx::PgConnection;

use crate::artefact::{ApprovalState, ArtefactError, state};
use crate::history::ArtefactKind;

/// An artefact as its upload stored it, with its approval state.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredArtefact {
    /// The SHA-256 of its canonical bytes.
    pub content_hash: [u8; 32],
    /// The kind of artefact.
    pub kind: ArtefactKind,
    /// The complete identifier it declares.
    pub declared_id: String,
    /// Its version label.
    pub version_label: String,
    /// Its canonical bytes.
    pub canonical: Vec<u8>,
    /// The identities it names as its authors.
    pub authors: Vec<String>,
    /// Who uploaded it.
    pub uploader: String,
    /// When it was uploaded, in microseconds since the Unix epoch.
    pub uploaded_at_micros: i64,
    /// Its approval state.
    pub state: ApprovalState,
}

impl std::fmt::Debug for StoredArtefact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredArtefact")
            .field("content_hash", &hex::encode(self.content_hash))
            .field("kind", &self.kind)
            .field("declared_id", &self.declared_id)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// The columns of an artefact row.
type ArtefactRow = (
    Vec<u8>,
    String,
    String,
    String,
    Vec<u8>,
    Vec<String>,
    String,
    i64,
);

const COLUMNS: &str = "content_hash, kind, declared_id, version_label, canonical, authors, \
     uploader, (extract(epoch FROM uploaded_at) * 1000000)::bigint";

/// The artefact a row holds, with its approval state.
async fn stored(
    conn: &mut PgConnection,
    row: ArtefactRow,
) -> Result<StoredArtefact, ArtefactError> {
    let (hash, kind, declared_id, version_label, canonical, authors, uploader, micros) = row;
    let content_hash = <[u8; 32]>::try_from(hash.as_slice())
        .map_err(|_length| ArtefactError::State("an artefact hash of another length".to_owned()))?;
    let kind = match kind.as_str() {
        "tp" => ArtefactKind::Tp,
        "cds" => ArtefactKind::Cds,
        _ => return Err(ArtefactError::State(kind)),
    };
    Ok(StoredArtefact {
        content_hash,
        kind,
        declared_id,
        version_label,
        canonical,
        authors,
        uploader,
        uploaded_at_micros: micros,
        state: state(conn, &content_hash).await?,
    })
}

/// Returns the artefact stored under `content_hash`, `None` when the store
/// holds none.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when a read fails and
/// [`ArtefactError::State`] for a row this build does not read.
pub async fn read(
    conn: &mut PgConnection,
    content_hash: &[u8; 32],
) -> Result<Option<StoredArtefact>, ArtefactError> {
    let row: Option<ArtefactRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM artefact WHERE content_hash = $1"
    )))
    .bind(content_hash.as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some(row) => Ok(Some(stored(conn, row).await?)),
        None => Ok(None),
    }
}

/// Returns every stored artefact, in upload order.
///
/// # Errors
///
/// As [`read`].
pub async fn list(conn: &mut PgConnection) -> Result<Vec<StoredArtefact>, ArtefactError> {
    let rows: Vec<ArtefactRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM artefact ORDER BY uploaded_at, content_hash"
    )))
    .fetch_all(&mut *conn)
    .await?;
    let mut listed = Vec::with_capacity(rows.len());
    for row in rows {
        listed.push(stored(conn, row).await?);
    }
    Ok(listed)
}

/// Returns the canonical bytes of every stored decision module, in upload
/// order, each with the content of the OPTs it compiled against.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when a read fails.
pub async fn modules(
    conn: &mut PgConnection,
) -> Result<Vec<(Vec<u8>, Vec<Vec<u8>>)>, ArtefactError> {
    let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT content_hash, canonical FROM artefact WHERE kind = 'cds' \
         ORDER BY uploaded_at, content_hash",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut modules = Vec::with_capacity(rows.len());
    for (hash, canonical) in rows {
        let templates: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT t.content FROM artefact_template a JOIN template t \
             ON t.content_hash = a.template_hash WHERE a.artefact_hash = $1 \
             ORDER BY a.template_hash",
        )
        .bind(hash)
        .fetch_all(&mut *conn)
        .await?;
        modules.push((canonical, templates));
    }
    Ok(modules)
}

/// Returns the artefact of `kind` stored under the complete identifier
/// `declared_id`, the first one uploaded, `None` when the store holds none.
///
/// # Errors
///
/// As [`read`].
pub async fn by_declared_id(
    conn: &mut PgConnection,
    kind: ArtefactKind,
    declared_id: &str,
) -> Result<Option<StoredArtefact>, ArtefactError> {
    let row: Option<ArtefactRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM artefact WHERE kind = $1 AND declared_id = $2 \
         ORDER BY uploaded_at, content_hash LIMIT 1"
    )))
    .bind(kind.name())
    .bind(declared_id)
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some(row) => Ok(Some(stored(conn, row).await?)),
        None => Ok(None),
    }
}

/// Takes the lock on the complete identifier `declared_id` for the
/// transaction, so two uploads under one identifier are decided one after
/// the other.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the statement fails.
pub async fn lock_declared_id(
    conn: &mut PgConnection,
    declared_id: &str,
) -> Result<(), ArtefactError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2))")
        .bind(DECLARED_ID_LOCK)
        .bind(declared_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// The first key of the two-key advisory lock on one declared identifier.
pub const DECLARED_ID_LOCK: i32 = 0x4654_4944;

/// Returns the canonical bytes of every stored Task Planning definition, in
/// upload order.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn definitions(conn: &mut PgConnection) -> Result<Vec<Vec<u8>>, ArtefactError> {
    Ok(sqlx::query_scalar(
        "SELECT canonical FROM artefact WHERE kind = 'tp' ORDER BY uploaded_at, content_hash",
    )
    .fetch_all(conn)
    .await?)
}

/// Returns the OPT hashes the latest approval of `content_hash` names, in
/// its order, while that approval is in force; `None` for a draft or a
/// retired artefact.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails and
/// [`ArtefactError::State`] for a hash of another length.
pub async fn approved_templates(
    conn: &mut PgConnection,
    content_hash: &[u8; 32],
) -> Result<Option<Vec<[u8; 32]>>, ArtefactError> {
    let row: Option<(String, Vec<Vec<u8>>)> = sqlx::query_as(
        "SELECT state, template_hashes FROM approval WHERE artefact_hash = $1 \
         ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(content_hash.as_slice())
    .fetch_optional(conn)
    .await?;
    let Some((state, hashes)) = row else {
        return Ok(None);
    };
    if state != "approved" {
        return Ok(None);
    }
    hashes
        .into_iter()
        .map(|hash| {
            <[u8; 32]>::try_from(hash.as_slice())
                .map_err(|_length| ArtefactError::State("an OPT hash of another length".to_owned()))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Returns the template id and content of each OPT stored under
/// `hashes`, in the order given; `None` when the store holds one of them
/// under no hash.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn templates(
    conn: &mut PgConnection,
    hashes: &[[u8; 32]],
) -> Result<Option<Vec<(String, Vec<u8>)>>, ArtefactError> {
    let mut found = Vec::with_capacity(hashes.len());
    for hash in hashes {
        let row: Option<(String, Vec<u8>)> =
            sqlx::query_as("SELECT template_id, content FROM template WHERE content_hash = $1")
                .bind(hash.as_slice())
                .fetch_optional(&mut *conn)
                .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        found.push(row);
    }
    Ok(Some(found))
}

/// The work plans parsed so far, by content hash.
static PARSED: LazyLock<Mutex<BTreeMap<[u8; 32], Arc<WorkPlan>>>> = LazyLock::new(Mutex::default);

/// The work plan `canonical` holds, parsed the first time the process
/// meets `hash`.
///
/// # Errors
///
/// Returns the parse error for bytes that hold no work plan.
pub fn parsed(hash: [u8; 32], canonical: &[u8]) -> Result<Arc<WorkPlan>, serde_json::Error> {
    let mut parsed = PARSED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(plan) = parsed.get(&hash) {
        return Ok(Arc::clone(plan));
    }
    let plan = Arc::new(serde_json::from_slice(canonical)?);
    parsed.insert(hash, Arc::clone(&plan));
    Ok(plan)
}

/// Returns the work plan the execution `execution_id` runs, `None` for no
/// such execution; its canonical bytes are read only the first time the
/// process meets its content hash.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when a read fails,
/// [`ArtefactError::State`] for a hash of another length and
/// [`ArtefactError::Definition`] for a definition that is no work plan.
pub async fn work_plan_of(
    conn: &mut PgConnection,
    execution_id: uuid::Uuid,
) -> Result<Option<Arc<WorkPlan>>, ArtefactError> {
    let hash: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT artefact_hash FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(hash) = hash else {
        return Ok(None);
    };
    let hash = <[u8; 32]>::try_from(hash.as_slice())
        .map_err(|_length| ArtefactError::State("an artefact hash of another length".to_owned()))?;
    let known = PARSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&hash)
        .cloned();
    if let Some(plan) = known {
        return Ok(Some(plan));
    }
    let canonical: Vec<u8> =
        sqlx::query_scalar("SELECT canonical FROM artefact WHERE content_hash = $1")
            .bind(hash.as_slice())
            .fetch_one(&mut *conn)
            .await?;
    Ok(Some(
        parsed(hash, &canonical).map_err(ArtefactError::Definition)?,
    ))
}
