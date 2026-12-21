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
//! stored under those hashes. [`work_plan`] and [`work_plan_of`] read a work
//! plan and [`task_definitions`] the Task Planning definitions a plan
//! refines, each parsed once per content hash per process and read from the
//! store only on a miss. The store holds a Task Planning artefact's content
//! hash to the SHA-256 of its bytes, so a parse kept under it never goes
//! stale. No specification governs this: our own design.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use serde::de::DeserializeOwned;
use sqlx::PgConnection;

use crate::artefact::{ApprovalState, ArtefactError, state};
use crate::page::{self, Window};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{DefinitionKey, Sort};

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
    /// A decision module's `authentication` member as RFC 8785 JSON, which
    /// the canonical bytes leave out.
    pub authentication: Option<Vec<u8>>,
    /// The identities it names as its authors.
    pub authors: Vec<String>,
    /// Who uploaded it.
    pub uploader: String,
    /// When it was uploaded, in microseconds since the Unix epoch.
    pub uploaded_at_micros: i64,
    /// Its approval state.
    pub state: ApprovalState,
    /// The lifecycle state it is in now: its latest `set_lifecycle_state`
    /// move, or the state its description declares, `None` when it
    /// declares none and was never moved.
    pub lifecycle_state: Option<LifecycleState>,
}

impl std::fmt::Debug for StoredArtefact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredArtefact")
            .field("content_hash", &hex::encode(self.content_hash))
            .field("kind", &self.kind)
            .field("declared_id", &self.declared_id)
            .field("state", &self.state)
            .field("lifecycle_state", &self.lifecycle_state)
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
    Option<Vec<u8>>,
    Vec<String>,
    String,
    i64,
    Option<String>,
);

/// The lifecycle state an artefact row is in now: its latest move, or the
/// state its description declares.
macro_rules! lifecycle_state {
    () => {
        "coalesce((SELECT state FROM artefact_lifecycle \
         WHERE artefact_lifecycle.artefact_hash = artefact.content_hash \
         ORDER BY lifecycle_id DESC LIMIT 1), declared_state)"
    };
}

const COLUMNS: &str = concat!(
    "content_hash, kind, declared_id, version_label, canonical, authentication, \
     authors, uploader, (extract(epoch FROM uploaded_at) * 1000000)::bigint, ",
    lifecycle_state!()
);

/// The content hash a row holds.
fn content_hash(hash: &[u8]) -> Result<[u8; 32], ArtefactError> {
    <[u8; 32]>::try_from(hash)
        .map_err(|_length| ArtefactError::State("an artefact hash of another length".to_owned()))
}

/// The artefact kind a row names.
fn kind_named(kind: &str) -> Result<ArtefactKind, ArtefactError> {
    ArtefactKind::named(kind).ok_or_else(|| ArtefactError::State(kind.to_owned()))
}

/// The artefact a row holds, with its approval state.
async fn stored(
    conn: &mut PgConnection,
    row: ArtefactRow,
) -> Result<StoredArtefact, ArtefactError> {
    let (
        hash,
        kind,
        declared_id,
        version_label,
        canonical,
        authentication,
        authors,
        uploader,
        micros,
        lifecycle,
    ) = row;
    let content_hash = content_hash(&hash)?;
    Ok(StoredArtefact {
        content_hash,
        kind: kind_named(&kind)?,
        declared_id,
        version_label,
        canonical,
        authentication,
        authors,
        uploader,
        uploaded_at_micros: micros,
        state: state(conn, &content_hash).await?,
        lifecycle_state: lifecycle
            .map(|text| LifecycleState::named(&text).ok_or(ArtefactError::State(text)))
            .transpose()?,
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

/// The filters of `list_definitions` (PROC 2.0.0 draft, "Definition
/// operations"), each `None` when the request names none; every filter
/// given holds for each artefact listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// The namespace of the declared identifier, a definition's or a
    /// module's.
    pub namespace: Option<String>,
    /// The concept part of the declared identifier, in every version.
    pub concept: Option<String>,
    /// The definition class, which no decision module has.
    pub class: Option<DefinitionClass>,
    /// The lifecycle state the artefact is in now: its latest
    /// `set_lifecycle_state` move, or the state its description declares.
    pub lifecycle_state: Option<LifecycleState>,
    /// A complete `DEFINITION_ID` the Task Planning definition's
    /// `dependencies ()` name, as its upload recorded them.
    pub dependency: Option<String>,
    /// The kind of artefact, which tells the decision modules from the Task
    /// Planning definitions in the one listing both share.
    pub kind: Option<ArtefactKind>,
}

/// Returns the stored artefacts `filter` selects and `readable` admits that
/// `window` selects, in the order `sort` names, then in upload order and by
/// content hash.
///
/// `readable` answers for an artefact's kind and declared identifier
/// whether the caller may read it, and it decides before `window` applies,
/// so every page holds `window`'s count of readable artefacts until the
/// last, which is the only short one.
///
/// # Errors
///
/// As [`read`], and [`ArtefactError::Unknown`] when an artefact listed is
/// gone by the time its row is read.
pub async fn list(
    conn: &mut PgConnection,
    filter: &Filter,
    sort: Sort<DefinitionKey>,
    readable: impl Fn(ArtefactKind, &str) -> bool,
    window: Window,
) -> Result<Vec<StoredArtefact>, ArtefactError> {
    let direction = page::keyword(sort.direction);
    let lead = match sort.key {
        DefinitionKey::Uploaded => String::new(),
        DefinitionKey::Definition => format!("declared_id {direction}, "),
        DefinitionKey::Kind => format!("kind {direction}, "),
    };
    let selected: Vec<(Vec<u8>, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT content_hash, kind, declared_id FROM artefact \
         WHERE ($1::text IS NULL OR content_hash IN \
           (SELECT artefact_hash FROM artefact_dependency WHERE dependency = $1)) \
         AND ($2::text IS NULL OR namespace = $2) \
         AND ($3::text IS NULL OR concept = $3) \
         AND ($4::text IS NULL OR definition_class = $4) \
         AND ($5::text IS NULL OR {lifecycle} = $5) \
         AND ($6::text IS NULL OR kind = $6) \
         ORDER BY {lead}uploaded_at {direction}, content_hash {direction}",
        lifecycle = lifecycle_state!()
    )))
    .bind(filter.dependency.as_deref())
    .bind(filter.namespace.as_deref())
    .bind(filter.concept.as_deref())
    .bind(filter.class.map(DefinitionClass::as_str))
    .bind(filter.lifecycle_state.map(LifecycleState::as_str))
    .bind(filter.kind.map(ArtefactKind::name))
    .fetch_all(&mut *conn)
    .await?;
    // NOTE: PROC 2.0.0 draft, "Definition operations": `list_definitions` answers what the caller may read, and paging that set is ours (no specification governs this: our own design).
    let mut admitted = Vec::new();
    for (hash, kind, declared_id) in selected {
        if readable(kind_named(&kind)?, &declared_id) {
            admitted.push(hash);
        }
    }
    let mut listed = Vec::new();
    for hash in window.over(admitted) {
        let content_hash = content_hash(&hash)?;
        listed.push(
            read(conn, &content_hash)
                .await?
                .ok_or(ArtefactError::Unknown)?,
        );
    }
    Ok(listed)
}

/// A stored decision module, with the content of the OPTs it compiled
/// against.
#[derive(Clone)]
pub struct StoredModule {
    /// Its canonical bytes.
    pub canonical: Vec<u8>,
    /// Its `authentication` member as RFC 8785 JSON, which the canonical
    /// bytes leave out.
    pub authentication: Option<Vec<u8>>,
    /// The content of each OPT it compiled against.
    pub templates: Vec<Vec<u8>>,
}

impl std::fmt::Debug for StoredModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredModule").finish_non_exhaustive()
    }
}

/// The content hash, canonical bytes and `authentication` of a stored
/// decision module.
type ModuleRow = (Vec<u8>, Vec<u8>, Option<Vec<u8>>);

/// Returns every stored decision module, in upload order.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when a read fails.
pub async fn modules(conn: &mut PgConnection) -> Result<Vec<StoredModule>, ArtefactError> {
    let rows: Vec<ModuleRow> = sqlx::query_as(
        "SELECT content_hash, canonical, authentication FROM artefact WHERE kind = 'cds' \
         ORDER BY uploaded_at, content_hash",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut modules = Vec::with_capacity(rows.len());
    for (hash, canonical, authentication) in rows {
        let templates: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT t.content FROM artefact_template a JOIN template t \
             ON t.content_hash = a.template_hash WHERE a.artefact_hash = $1 \
             ORDER BY a.template_hash",
        )
        .bind(hash)
        .fetch_all(&mut *conn)
        .await?;
        modules.push(StoredModule {
            canonical,
            authentication,
            templates,
        });
    }
    Ok(modules)
}

/// Returns the artefact of `kind`, or of any kind, stored under the
/// complete identifier `declared_id`, the first one uploaded, `None` when
/// the store holds none.
///
/// # Errors
///
/// As [`read`].
pub async fn by_declared_id(
    conn: &mut PgConnection,
    kind: Option<ArtefactKind>,
    declared_id: &str,
) -> Result<Option<StoredArtefact>, ArtefactError> {
    let row: Option<ArtefactRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM artefact WHERE ($1::text IS NULL OR kind = $1) \
         AND declared_id = $2 ORDER BY uploaded_at, content_hash LIMIT 1"
    )))
    .bind(kind.map(ArtefactKind::name))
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

/// Definitions parsed so far, by their content hash, the SHA-256 of their
/// canonical bytes.
type Parsed<T> = LazyLock<Mutex<BTreeMap<[u8; 32], Arc<T>>>>;

/// The work plans parsed so far.
static PARSED: Parsed<WorkPlan> = LazyLock::new(Mutex::default);

/// The Task Planning definitions parsed so far.
static TASK_DEFINITIONS: Parsed<TaskDefinition> = LazyLock::new(Mutex::default);

/// The definition `cache` holds under `hash`, if it parsed one.
fn cached<T>(cache: &Parsed<T>, hash: &[u8; 32]) -> Option<Arc<T>> {
    cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(hash)
        .map(Arc::clone)
}

/// The definition `canonical` holds, parsed into `cache` under its content
/// hash `hash` the first time.
fn parse<T: DeserializeOwned>(
    cache: &Parsed<T>,
    hash: &[u8; 32],
    canonical: &[u8],
) -> Result<Arc<T>, serde_json::Error> {
    if let Some(found) = cached(cache, hash) {
        return Ok(found);
    }
    let found: Arc<T> = Arc::new(serde_json::from_slice(canonical)?);
    cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(*hash, Arc::clone(&found));
    Ok(found)
}

/// The work plan `canonical` holds, stored under the content hash `hash`,
/// parsed the first time the process meets that hash.
///
/// # Errors
///
/// Returns the parse error for bytes that hold no work plan.
pub fn parsed(hash: &[u8; 32], canonical: &[u8]) -> Result<Arc<WorkPlan>, serde_json::Error> {
    parse(&PARSED, hash, canonical)
}

/// The work plan stored under the content hash `hash`, read and parsed the
/// first time the process meets that hash.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails and
/// [`ArtefactError::Definition`] for a definition that is no work plan.
pub async fn work_plan(
    conn: &mut PgConnection,
    hash: &[u8; 32],
) -> Result<Arc<WorkPlan>, ArtefactError> {
    if let Some(plan) = cached(&PARSED, hash) {
        return Ok(plan);
    }
    let canonical: Vec<u8> =
        sqlx::query_scalar("SELECT canonical FROM artefact WHERE content_hash = $1")
            .bind(hash.as_slice())
            .fetch_one(conn)
            .await?;
    parsed(hash, &canonical).map_err(ArtefactError::Definition)
}

/// A stored content hash as 32 bytes.
fn hash(stored: &[u8]) -> Result<[u8; 32], ArtefactError> {
    <[u8; 32]>::try_from(stored)
        .map_err(|_length| ArtefactError::State("an artefact hash of another length".to_owned()))
}

/// The Task Planning definitions declaring a complete `DEFINITION_ID`
/// among `named`, in upload order, each parsed once per process.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when a read fails,
/// [`ArtefactError::State`] for a hash of another length and
/// [`ArtefactError::Definition`] for a definition that does not read.
pub async fn task_definitions(
    conn: &mut PgConnection,
    named: &[String],
) -> Result<Vec<Arc<TaskDefinition>>, ArtefactError> {
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT content_hash FROM artefact \
         WHERE kind = 'tp' AND declared_id = ANY($1) ORDER BY uploaded_at, content_hash",
    )
    .bind(named)
    .fetch_all(&mut *conn)
    .await?;
    let mut found = Vec::with_capacity(rows.len());
    let mut missing = Vec::new();
    for stored in &rows {
        let definition = cached(&TASK_DEFINITIONS, &hash(stored)?);
        if definition.is_none() {
            missing.push(stored.clone());
        }
        found.push(definition);
    }
    if !missing.is_empty() {
        let read: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT content_hash, canonical FROM artefact WHERE content_hash = ANY($1)",
        )
        .bind(&missing)
        .fetch_all(&mut *conn)
        .await?;
        let read: BTreeMap<Vec<u8>, Vec<u8>> = read.into_iter().collect();
        for (stored, slot) in rows.iter().zip(&mut found) {
            if slot.is_none() {
                let canonical = read.get(stored).ok_or_else(|| {
                    ArtefactError::State("an artefact went while it was read".to_owned())
                })?;
                *slot = Some(
                    parse(&TASK_DEFINITIONS, &hash(stored)?, canonical)
                        .map_err(ArtefactError::Definition)?,
                );
            }
        }
    }
    Ok(found.into_iter().flatten().collect())
}

/// Returns the content hash and the work plan the execution `execution_id`
/// runs, `None` for no such execution, parsed once per content hash
/// ([`parsed`]).
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails,
/// [`ArtefactError::State`] for a hash of another length and
/// [`ArtefactError::Definition`] for a definition that is no work plan.
pub async fn work_plan_of(
    conn: &mut PgConnection,
    execution_id: uuid::Uuid,
) -> Result<Option<([u8; 32], Arc<WorkPlan>)>, ArtefactError> {
    let row: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT artefact_hash FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(stored) = row else {
        return Ok(None);
    };
    let hash = hash(&stored)?;
    Ok(Some((hash, work_plan(conn, &hash).await?)))
}
