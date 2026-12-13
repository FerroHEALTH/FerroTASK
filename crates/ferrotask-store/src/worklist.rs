// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The open task executions `query_worklist` offers (PROC 2.0.0 draft,
//! "Worklist operations"; `docs/architecture.md` sections 7.7 and 11.3),
//! read as sets.
//!
//! The worklist is a view over the runtime state. Beside each task
//! execution's record its row keeps the columns the worklist filters,
//! orders and pages by: an index of its owner under the
//! deployment's worklist index key, so a caller's own tasks are found
//! before any subject key is opened, indexes of the parties its owner and
//! focus name, its priority and its due and available instants. A party a
//! filter names is matched by an index under a key derived from the
//! subject key, so an erasure leaves it matching nothing.
//!
//! A call reads the definitions of the artefacts with open tasks
//! ([`definitions`]), then names the subject keys of the tasks the caller
//! sees by role or by ownership ([`located`]), opening no record. Once the
//! caller's CDR names the keys it reads, [`page`] filters, orders, counts
//! and pages the tasks under those keys in one statement and opens only the
//! records of the page. No specification governs the read: our own design.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferrotask_engine::worklist::{self as rules, Priority};
use ferrotask_engine::{items, perform, phase};
use openehr_base::v1_3::base_types::identification::object_id::ObjectId;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::postgres::{PgArguments, PgRow, Postgres};
use sqlx::query::Query;
use sqlx::{PgPool, Row as _};
use uuid::Uuid;

use crate::artefact::ArtefactError;
use crate::execution::{self, ExecutionError, ItemRow, WorkPlanRow};
use crate::executor::ExecutorError;
use crate::seal::{CLEAR_INDEX_ALGORITHM, INDEX_ALGORITHM, Kek, SubjectKey, clear_index};

/// A worklist read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorklistError {
    /// A record does not open or disagrees with its columns.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    /// A definition an execution runs does not read.
    #[error("a definition an execution runs does not read")]
    Definition(#[source] serde_json::Error),
    /// A task definition a definition refines does not read.
    #[error("a task definition does not read")]
    TaskDefinition(#[source] Box<ExecutorError>),
    /// A proposal or hold record does not read, or a party or code does
    /// not encode.
    #[error("a proposal, hold, party or code does not read")]
    Json(#[source] serde_json::Error),
    /// A `due_before`, `due_time` or `available_time` is no RFC 3339
    /// instant.
    #[error(transparent)]
    Order(#[from] rules::WorklistError),
    /// A statement failed.
    #[error("a worklist statement failed")]
    Store(#[from] sqlx::Error),
}

/// The index column of a task execution's owner.
const OWNER: &str = "item_execution.owner";

/// The index column of the party a task execution's owner refers to.
const OWNER_REF: &str = "item_execution.owner_ref";

/// The index column of a party an execution's subject or a task's focus
/// refers to.
const PARTY: &str = "worklist.party";

/// The bytes a party is indexed by: its namespace and its id.
fn party_key(namespace: &str, id: &ObjectId) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&(namespace, id))
}

/// A coded text as the worklist matches it: its terminology and code.
fn code(coded: &DvCodedText) -> Result<String, serde_json::Error> {
    term_code(
        &coded.defining_code.terminology_id.value,
        &coded.defining_code.code_string,
    )
}

/// The stored form of a task priority, the column `code` writes for a role.
fn priority_code(priority: &TerminologyCode) -> Result<String, serde_json::Error> {
    term_code(&priority.terminology_id, &priority.code_string)
}

fn term_code(terminology: &str, code_string: &str) -> Result<String, serde_json::Error> {
    serde_json::to_string(&(terminology, code_string))
}

/// An instant as its second and nanosecond columns, and whether the time
/// was no instant.
#[derive(Debug, Default)]
struct Instant {
    second: Option<i64>,
    nanosecond: Option<i32>,
    unread: bool,
}

impl Instant {
    fn of(time: Option<&str>) -> Self {
        match time.map(str::parse::<jiff::Timestamp>) {
            None => Self::default(),
            Some(Ok(at)) => Self {
                second: Some(at.as_second()),
                nanosecond: Some(at.subsec_nanosecond()),
                unread: false,
            },
            // NOTE: PROC 2.0.0 draft rule W1: a time that is no instant has no place in the order, so a query that selects it is refused.
            Some(Err(_not_an_instant)) => Self {
                second: None,
                nanosecond: None,
                unread: true,
            },
        }
    }
}

/// The worklist columns of an item execution's row.
#[derive(Debug, Default)]
pub(crate) struct TaskColumns {
    owner_index: Option<[u8; 32]>,
    owner_ref_index: Option<[u8; 32]>,
    focus_index: Option<[u8; 32]>,
    index_algorithm: Option<&'static str>,
    priority_code: Option<String>,
    priority_rank: Option<i16>,
    due: Instant,
    available: Instant,
}

/// Returns the worklist columns of `item`, whose record is sealed under
/// `key` or kept in the clear; a group execution has none.
///
/// # Errors
///
/// Returns [`ExecutionError::Json`] for a party or code that does not
/// encode.
pub(crate) fn task_columns(
    item: &ItemExecution,
    key: Option<&SubjectKey>,
) -> Result<TaskColumns, ExecutionError> {
    let ItemExecution::TaskExecution(task) = item else {
        return Ok(TaskColumns::default());
    };
    let deployment = |column: &str, value: &[u8]| match key {
        Some(key) => key.deployment_index(column, value),
        None => clear_index(column, value),
    };
    let subject = |column: &str, value: &[u8]| match key {
        Some(key) => key.index(column, value),
        None => clear_index(column, value),
    };
    let owner = task.owner.as_deref();
    let owner_index = owner
        .map(|owner| serde_json::to_vec(owner).map(|json| deployment(OWNER, &json)))
        .transpose()?;
    let owner_ref_index = owner
        .and_then(rules::party_ref)
        .map(|party| party_key(&party.namespace, &party.id).map(|key| deployment(OWNER_REF, &key)))
        .transpose()?;
    let focus_index = task
        .focus
        .as_deref()
        .and_then(rules::focus_party)
        .map(|(namespace, id)| party_key(namespace, id).map(|key| subject(PARTY, &key)))
        .transpose()?;
    let indexed = owner_index.is_some() || owner_ref_index.is_some() || focus_index.is_some();
    let algorithm = if key.is_some() {
        INDEX_ALGORITHM
    } else {
        CLEAR_INDEX_ALGORITHM
    };
    let priority = task.priority.as_deref();
    Ok(TaskColumns {
        owner_index,
        owner_ref_index,
        focus_index,
        index_algorithm: indexed.then_some(algorithm),
        priority_code: priority.map(priority_code).transpose()?,
        priority_rank: priority
            .and_then(Priority::of)
            .and_then(|priority| Priority::ALL.iter().position(|known| *known == priority))
            .and_then(|rank| i16::try_from(rank).ok()),
        due: Instant::of(task.due_time.as_deref().map(|time| time.value.as_str())),
        available: Instant::of(
            task.available_time
                .as_deref()
                .map(|time| time.value.as_str()),
        ),
    })
}

/// Binds `columns` as the next twelve parameters of `query`, in the order
/// of the `item_execution` columns from `owner_index` to
/// `available_unread`.
pub(crate) fn bind_task_columns<'q>(
    query: Query<'q, Postgres, PgArguments>,
    columns: &'q TaskColumns,
) -> Query<'q, Postgres, PgArguments> {
    query
        .bind(columns.owner_index.as_ref().map(<[u8; 32]>::as_slice))
        .bind(columns.owner_ref_index.as_ref().map(<[u8; 32]>::as_slice))
        .bind(columns.focus_index.as_ref().map(<[u8; 32]>::as_slice))
        .bind(columns.index_algorithm)
        .bind(columns.priority_code.as_deref())
        .bind(columns.priority_rank)
        .bind(columns.due.second)
        .bind(columns.due.nanosecond)
        .bind(columns.due.unread)
        .bind(columns.available.second)
        .bind(columns.available.nanosecond)
        .bind(columns.available.unread)
}

/// The index of the party a work plan execution's subject refers to, with
/// its algorithm.
#[derive(Debug)]
pub(crate) struct SubjectIndex {
    /// The index, for a subject that refers to a party.
    pub(crate) index: Option<[u8; 32]>,
    /// Its algorithm.
    pub(crate) algorithm: Option<&'static str>,
}

/// Returns the index of the party `execution`'s subject refers to, under a
/// key derived from `key` for a sealed record.
///
/// # Errors
///
/// Returns [`ExecutionError::Json`] for a party that does not encode.
pub(crate) fn subject_index(
    execution: &WorkPlanExecution,
    key: Option<&SubjectKey>,
) -> Result<SubjectIndex, ExecutionError> {
    let Some(party) = rules::party_ref(&execution.subject) else {
        return Ok(SubjectIndex {
            index: None,
            algorithm: None,
        });
    };
    let value = party_key(&party.namespace, &party.id)?;
    Ok(match key {
        Some(key) => SubjectIndex {
            index: Some(key.index(PARTY, &value)),
            algorithm: Some(INDEX_ALGORITHM),
        },
        None => SubjectIndex {
            index: Some(clear_index(PARTY, &value)),
            algorithm: Some(CLEAR_INDEX_ALGORITHM),
        },
    })
}

/// What a plan item gives the worklist: the `PERFORMER_SPEC` roles and
/// location of its task, and whether the task is coordination.
#[derive(Debug)]
struct Fact {
    artefact_hash: Vec<u8>,
    item_id: String,
    roles: String,
    location: Option<String>,
    coordination: bool,
}

/// The definitions of the artefacts with open tasks in the states asked
/// for, with the task definitions they refine.
#[derive(Debug)]
pub struct Definitions {
    plans: BTreeMap<Vec<u8>, Arc<WorkPlan>>,
    refined: Vec<TaskDefinition>,
    facts: Vec<Fact>,
}

/// The facts as the `bytea[]`, `text[]`, `text[]`, `text[]` and
/// `boolean[]` they are bound as.
type FactColumns<'a> = (
    Vec<&'a [u8]>,
    Vec<&'a str>,
    Vec<&'a str>,
    Vec<Option<&'a str>>,
    Vec<bool>,
);

impl Definitions {
    fn columns(&self) -> FactColumns<'_> {
        let mut columns: FactColumns<'_> = Default::default();
        for fact in &self.facts {
            columns.0.push(&fact.artefact_hash);
            columns.1.push(&fact.item_id);
            columns.2.push(&fact.roles);
            columns.3.push(fact.location.as_deref());
            columns.4.push(fact.coordination);
        }
        columns
    }
}

/// Reads the definition of every artefact with a task execution in one of
/// `states` and the task definitions they refine.
///
/// # Errors
///
/// Returns [`WorklistError::Definition`] or
/// [`WorklistError::TaskDefinition`] for a definition that does not read,
/// [`WorklistError::Json`] for a code that does not encode, and
/// [`WorklistError::Store`] when a read fails.
pub async fn definitions(
    pool: &PgPool,
    states: &[TaskState],
) -> Result<Definitions, WorklistError> {
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT a.content_hash FROM artefact a \
         WHERE a.kind = 'tp' AND EXISTS (SELECT 1 FROM work_plan_execution w \
           JOIN item_execution i ON i.execution_id = w.execution_id \
           WHERE w.artefact_hash = a.content_hash AND NOT i.is_group AND i.state = ANY($1)) \
         ORDER BY a.content_hash",
    )
    .bind(names(states))
    .fetch_all(pool)
    .await?;
    let mut plans = BTreeMap::new();
    let mut conn = pool.acquire().await?;
    for hash in rows {
        let key: [u8; 32] = hash
            .as_slice()
            .try_into()
            .map_err(|_length| ExecutionError::Inconsistent)?;
        let plan =
            crate::library::work_plan(&mut conn, &key)
                .await
                .map_err(|error| match error {
                    ArtefactError::Definition(error) => WorklistError::Definition(error),
                    ArtefactError::Store(error) => WorklistError::Store(error),
                    _ => WorklistError::Execution(ExecutionError::Inconsistent),
                })?;
        plans.insert(hash, plan);
    }
    drop(conn);
    let task_definitions = if plans.is_empty() {
        Vec::new()
    } else {
        let mut conn = pool.acquire().await?;
        crate::timing::task_definitions(
            &mut conn,
            &plans.values().map(AsRef::as_ref).collect::<Vec<_>>(),
        )
        .await
        .map_err(|error| WorklistError::TaskDefinition(Box::new(error)))?
    };
    let mut facts = Vec::new();
    for (hash, plan) in &plans {
        let mut seen = BTreeSet::new();
        for item in items::of(plan) {
            let item_id = phase::item_id(item);
            if !seen.insert(item_id) {
                continue;
            }
            let refined = perform::refined(item, &task_definitions);
            let performer = rules::performer(item, refined);
            let roles = performer
                .and_then(|performer| performer.roles.as_ref())
                .into_iter()
                .flatten()
                .map(code)
                .collect::<Result<Vec<_>, _>>()
                .map_err(WorklistError::Json)?;
            facts.push(Fact {
                artefact_hash: hash.clone(),
                item_id: item_id.to_owned(),
                roles: serde_json::to_string(&roles).map_err(WorklistError::Json)?,
                location: performer
                    .and_then(|performer| performer.location.as_deref())
                    .map(code)
                    .transpose()
                    .map_err(WorklistError::Json)?,
                coordination: rules::coordination(item, refined),
            });
        }
    }
    Ok(Definitions {
        plans,
        refined: task_definitions,
        facts,
    })
}

/// The state names of `states`.
fn names(states: &[TaskState]) -> Vec<String> {
    states
        .iter()
        .map(|state| state.as_str().to_owned())
        .collect()
}

/// The caller as the worklist's statements match them: the index of their
/// party as a task's owner, sealed and clear, and the roles they hold.
#[derive(Debug)]
pub struct Viewing {
    owner_sealed: [u8; 32],
    owner_clear: [u8; 32],
    roles: Vec<String>,
}

impl Viewing {
    /// Returns the caller `party` holding `roles`, indexed under the
    /// worklist index key derived from `kek`.
    ///
    /// # Errors
    ///
    /// Returns [`WorklistError::Json`] for a party or role that does not
    /// encode.
    pub fn new(
        kek: &Kek,
        party: &PartyProxy,
        roles: &[DvCodedText],
    ) -> Result<Self, WorklistError> {
        let json = serde_json::to_vec(party).map_err(WorklistError::Json)?;
        Ok(Self {
            owner_sealed: kek.index(OWNER, &json),
            owner_clear: clear_index(OWNER, &json),
            roles: roles
                .iter()
                .map(code)
                .collect::<Result<_, _>>()
                .map_err(WorklistError::Json)?,
        })
    }
}

/// The task executions in the states asked for that the caller sees: they
/// own it, or its `PERFORMER_SPEC` names a role they hold. `$1` to `$5` are
/// the facts, `$6` the states, `$7` and `$8` the caller's sealed and clear
/// owner index and `$9` their roles.
const SEEN: &str = "FROM item_execution i \
     JOIN work_plan_execution w ON w.execution_id = i.execution_id \
     JOIN (SELECT u.artefact_hash, u.item_id, u.roles::jsonb AS roles, u.location, \
         u.coordination \
       FROM unnest($1::bytea[], $2::text[], $3::text[], $4::text[], $5::boolean[]) \
         AS u(artefact_hash, item_id, roles, location, coordination)) AS f \
       ON f.artefact_hash = w.artefact_hash AND f.item_id = i.item_id \
     WHERE NOT i.is_group AND i.state = ANY($6) \
       AND (i.owner_index = CASE WHEN i.key_id IS NULL THEN $8 ELSE $7 END \
         OR f.roles ?| $9::text[])";

/// Returns the subject keys of the task executions in one of `states` the
/// caller sees and of their work plan executions, opening no record.
///
/// # Errors
///
/// Returns [`WorklistError::Store`] when the read fails.
pub async fn located(
    pool: &PgPool,
    definitions: &Definitions,
    states: &[TaskState],
    viewing: &Viewing,
) -> Result<BTreeSet<Uuid>, WorklistError> {
    let facts = definitions.columns();
    let keys: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT k.key_id \
         FROM (SELECT i.key_id AS task_key, w.key_id AS execution_key {SEEN}) AS s \
         CROSS JOIN LATERAL (VALUES (s.task_key), (s.execution_key)) AS k(key_id) \
         WHERE k.key_id IS NOT NULL"
    )))
    .bind(facts.0)
    .bind(facts.1)
    .bind(facts.2)
    .bind(facts.3)
    .bind(facts.4)
    .bind(names(states))
    .bind(viewing.owner_sealed.as_slice())
    .bind(viewing.owner_clear.as_slice())
    .bind(&viewing.roles)
    .fetch_all(pool)
    .await?;
    Ok(keys.into_iter().collect())
}

/// One open task execution as the worklist reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenTask {
    /// The task execution.
    pub task: TaskExecution,
    /// Its row version.
    pub row_version: i64,
    /// The subject key its record is sealed under, if any.
    pub key_id: Option<Uuid>,
}

/// One work plan execution with its tasks on a page and what their entries
/// read.
#[derive(Debug, Clone, PartialEq)]
pub struct Offering {
    /// The work plan execution.
    pub execution: WorkPlanExecution,
    /// The subject key its record is sealed under, for an individual's
    /// execution.
    pub key_id: Option<Uuid>,
    /// The definition it runs.
    pub definition: WorkPlan,
    /// The task definitions its tasks refine.
    pub task_definitions: Vec<TaskDefinition>,
    /// Its task executions on the page, in the page's order.
    pub tasks: Vec<OpenTask>,
    /// Its `PROPOSAL`s in `pending`.
    pub proposals: Vec<Proposal>,
    /// Its `HOLD`s in `open`.
    pub holds: Vec<Hold>,
}

/// One page of the worklist.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The executions of the page's tasks, in the order of their first
    /// task on the page.
    pub offerings: Vec<Offering>,
    /// The page's tasks in the draft's order, each as the index of its
    /// offering and of the task in that offering.
    pub order: Vec<(usize, usize)>,
    /// Every task the caller sees that the filter selects.
    pub total: usize,
}

/// What one page selects.
#[derive(Debug, Clone, Copy)]
pub struct Selection<'a> {
    /// The `WORKLIST_FILTER`.
    pub filter: &'a WorklistFilter,
    /// The states it selects.
    pub states: &'a [TaskState],
    /// The caller.
    pub viewing: &'a Viewing,
    /// The key-encryption key the owner indexes derive from.
    pub kek: &'a Kek,
    /// The subject keys of the EHRs the caller reads, by key id.
    pub keys: &'a BTreeMap<Uuid, SubjectKey>,
    /// The tasks skipped before the page.
    pub offset: usize,
    /// The most tasks the page holds.
    pub limit: usize,
}

/// The key id a party in a record kept in the clear is matched under.
const CLEAR: Uuid = Uuid::nil();

/// A filter's members as the page statement binds them.
#[derive(Debug, Default)]
struct Filtering {
    roles: Option<Vec<String>>,
    location: Option<String>,
    owner: Option<([u8; 32], [u8; 32])>,
    unowned: bool,
    subject_keys: Option<Vec<Uuid>>,
    subject_indexes: Vec<Vec<u8>>,
    definitions: Option<Vec<String>>,
    priorities: Option<Vec<String>>,
    due_before: Option<(i64, i32)>,
    coordination_only: bool,
}

impl Filtering {
    fn of(selection: &Selection<'_>) -> Result<Self, WorklistError> {
        let filter = selection.filter;
        let codes = |coded: &[DvCodedText]| {
            coded
                .iter()
                .map(code)
                .collect::<Result<Vec<_>, _>>()
                .map_err(WorklistError::Json)
        };
        let mut filtering = Self {
            roles: filter.roles.as_deref().map(codes).transpose()?,
            location: filter
                .location
                .as_deref()
                .map(code)
                .transpose()
                .map_err(WorklistError::Json)?,
            unowned: filter.unowned == Some(true),
            definitions: filter
                .definitions
                .as_ref()
                .map(|wanted| wanted.iter().map(|id| id.value.clone()).collect()),
            priorities: filter
                .priorities
                .as_deref()
                .map(|wanted| {
                    wanted
                        .iter()
                        .map(priority_code)
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(WorklistError::Json)
                })
                .transpose()?,
            coordination_only: filter.coordination_only == Some(true),
            ..Self::default()
        };
        if let Some(wanted) = filter.owner.as_deref() {
            let value = party_key(&wanted.namespace, &wanted.id).map_err(WorklistError::Json)?;
            filtering.owner = Some((
                selection.kek.index(OWNER_REF, &value),
                clear_index(OWNER_REF, &value),
            ));
        }
        if let Some(wanted) = &filter.subjects {
            let mut keys = Vec::new();
            for party in wanted {
                let value = party_key(&party.namespace, &party.id).map_err(WorklistError::Json)?;
                keys.push(CLEAR);
                filtering
                    .subject_indexes
                    .push(clear_index(PARTY, &value).to_vec());
                for (key_id, key) in selection.keys {
                    keys.push(*key_id);
                    filtering
                        .subject_indexes
                        .push(key.index(PARTY, &value).to_vec());
                }
            }
            filtering.subject_keys = Some(keys);
        }
        if let Some(before) = filter.due_before.as_deref() {
            let before: jiff::Timestamp = before
                .value
                .parse()
                .map_err(|_not_an_instant| rules::WorklistError::Instant)?;
            filtering.due_before = Some((before.as_second(), before.subsec_nanosecond()));
        }
        Ok(filtering)
    }
}

/// One row of the page statement: the count and whether a selected time
/// is no instant, then a page task (none on the row of an empty page) with
/// its execution's artefact and row with the newest segment of its history,
/// and its pending proposals and open holds.
#[derive(Debug)]
struct PageRow {
    total: i64,
    unread: bool,
    task: Option<ItemRow>,
    artefact: Option<Vec<u8>>,
    execution: Option<WorkPlanRow>,
    proposals: Option<String>,
    holds: Option<String>,
}

impl PageRow {
    fn read(row: &PgRow) -> Result<Self, sqlx::Error> {
        let id: Option<Uuid> = row.try_get("item_execution_id")?;
        let execution_id: Option<Uuid> = row.try_get("execution_id")?;
        let state: Option<String> = row.try_get("state")?;
        let row_version: Option<i64> = row.try_get("row_version")?;
        let task = match (id, execution_id, state, row_version) {
            (Some(id), Some(execution_id), Some(state), Some(row_version)) => Some((
                id,
                execution_id,
                state,
                row.try_get("record")?,
                row.try_get("record_sealed")?,
                row.try_get("key_id")?,
                row.try_get("seal_algorithm")?,
                row_version,
            )),
            _ => None,
        };
        let status: Option<String> = row.try_get("execution_status")?;
        let execution_version: Option<i64> = row.try_get("execution_row_version")?;
        let execution = match (status, execution_version) {
            (Some(status), Some(row_version)) => Some((
                status,
                row.try_get("execution_record")?,
                row.try_get("execution_record_sealed")?,
                row.try_get("execution_key")?,
                row.try_get("execution_seal_algorithm")?,
                row_version,
                row.try_get("head")?,
            )),
            _ => None,
        };
        Ok(Self {
            total: row.try_get("total")?,
            unread: row.try_get("unread")?,
            task,
            artefact: row.try_get("artefact_hash")?,
            execution,
            proposals: row.try_get("proposals")?,
            holds: row.try_get("holds")?,
        })
    }
}

/// The page statement over [`SEEN`]: `$10` the readable key ids, `$11` to
/// `$22` the filter, `$23` and `$24` the offset and the limit.
fn page_statement() -> String {
    format!(
        "WITH seen AS ( \
           SELECT i.item_execution_id, i.execution_id, i.key_id, w.key_id AS execution_key, \
             i.owner_index, i.owner_ref_index, i.focus_index, i.priority_code, i.priority_rank, \
             i.due_second, i.due_nanosecond, i.due_unread, i.available_second, \
             i.available_nanosecond, i.available_unread, w.definition_id, w.subject_index, \
             f.roles, f.location, f.coordination \
           {SEEN} \
             AND (i.key_id IS NULL OR i.key_id IN (SELECT unnest($10::uuid[]))) \
             AND (w.key_id IS NULL OR w.key_id IN (SELECT unnest($10::uuid[]))) \
         ), matched AS ( \
           SELECT s.* FROM seen s \
           WHERE ($11::text[] IS NULL OR s.roles ?| $11::text[]) \
             AND ($12::text IS NULL OR s.location = $12) \
             AND ($13::bytea IS NULL \
               OR s.owner_ref_index = CASE WHEN s.key_id IS NULL THEN $14 ELSE $13 END) \
             AND (NOT $15 OR s.owner_index IS NULL) \
             AND ($16::uuid[] IS NULL OR EXISTS ( \
               SELECT 1 FROM unnest($16::uuid[], $17::bytea[]) AS p(key_id, party) \
               WHERE (p.key_id = coalesce(s.execution_key, '{CLEAR}') \
                   AND p.party = s.subject_index) \
                 OR (p.key_id = coalesce(s.key_id, '{CLEAR}') AND p.party = s.focus_index))) \
             AND ($18::text[] IS NULL OR s.definition_id = ANY($18)) \
             AND ($19::text[] IS NULL OR s.priority_code = ANY($19)) \
             AND ($20::bigint IS NULL OR (s.due_second, s.due_nanosecond) < ($20, $21::integer)) \
             AND (NOT $22 OR s.coordination) \
         ) \
         SELECT t.total, t.unread, p.item_execution_id, p.state, p.record, p.record_sealed, \
           p.key_id, p.seal_algorithm, p.row_version, p.execution_id, p.artefact_hash, \
           p.execution_status, p.execution_record, p.execution_record_sealed, \
           p.execution_key, p.execution_seal_algorithm, p.execution_row_version, p.head, \
           p.proposals, p.holds \
         FROM (SELECT count(*) AS total, \
             coalesce(bool_or(m.due_unread OR m.available_unread), false) \
               OR ($20::bigint IS NOT NULL AND EXISTS (SELECT 1 FROM seen s WHERE s.due_unread)) \
               AS unread \
           FROM matched m) t \
         LEFT JOIN LATERAL ( \
           SELECT row_number() OVER ( \
               ORDER BY top.priority_rank NULLS LAST, top.due_second NULLS LAST, \
                 top.due_nanosecond, top.available_second NULLS LAST, \
                 top.available_nanosecond, top.uid COLLATE \"C\") AS place, \
             top.item_execution_id, i.state, i.record::text AS record, i.record_sealed, \
             i.key_id, i.seal_algorithm, i.row_version, top.execution_id, w.artefact_hash, \
             w.status AS execution_status, w.record::text AS execution_record, \
             w.record_sealed AS execution_record_sealed, w.key_id AS execution_key, \
             w.seal_algorithm AS execution_seal_algorithm, w.row_version AS execution_row_version, \
             (SELECT h.segment_id FROM history_segment h WHERE h.instance_id = top.execution_id \
               ORDER BY h.first_seq DESC LIMIT 1) AS head, \
             (SELECT coalesce(json_agg(r.record ORDER BY r.proposal_id), '[]')::text \
               FROM proposal r WHERE r.execution_id = top.execution_id \
                 AND r.proposal_state = 'pending') AS proposals, \
             (SELECT coalesce(json_agg(o.record ORDER BY o.hold_id), '[]')::text \
               FROM hold o WHERE o.execution_id = top.execution_id AND o.hold_state = 'open') \
               AS holds \
           FROM ( \
             SELECT m.item_execution_id, m.execution_id, m.priority_rank, m.due_second, \
               m.due_nanosecond, m.available_second, m.available_nanosecond, \
               m.item_execution_id::text AS uid \
             FROM matched m \
             ORDER BY m.priority_rank NULLS LAST, m.due_second NULLS LAST, m.due_nanosecond, \
               m.available_second NULLS LAST, m.available_nanosecond, \
               m.item_execution_id::text COLLATE \"C\" \
             OFFSET $23 LIMIT $24 \
           ) top \
           JOIN item_execution i ON i.item_execution_id = top.item_execution_id \
           JOIN work_plan_execution w ON w.execution_id = top.execution_id \
         ) p ON true \
         ORDER BY p.place"
    )
}

/// Reads one page of the tasks `selection` selects, in the draft's order.
///
/// A page holds the task executions in the selection's states that the
/// caller sees under the keys it reads and its filter selects, with the
/// number of them; only the page's records are opened.
///
/// # Errors
///
/// Returns [`WorklistError::Order`] for a `due_before` or a selected time
/// that is no instant, [`WorklistError::Execution`] for a record that does
/// not open or disagrees with its columns, [`WorklistError::Json`] for a
/// proposal or hold that does not read, and [`WorklistError::Store`] when
/// the read fails.
pub async fn page(
    pool: &PgPool,
    definitions: &Definitions,
    selection: &Selection<'_>,
) -> Result<Page, WorklistError> {
    let filtering = Filtering::of(selection)?;
    let facts = definitions.columns();
    let readable: Vec<Uuid> = selection.keys.keys().copied().collect();
    // NOTE: a page that starts or ends past i64::MAX tasks reads as one past the last task.
    let offset = i64::try_from(selection.offset).unwrap_or(i64::MAX);
    let limit = i64::try_from(selection.limit).unwrap_or(i64::MAX);
    let rows = sqlx::query(sqlx::AssertSqlSafe(page_statement()))
        .bind(facts.0)
        .bind(facts.1)
        .bind(facts.2)
        .bind(facts.3)
        .bind(facts.4)
        .bind(names(selection.states))
        .bind(selection.viewing.owner_sealed.as_slice())
        .bind(selection.viewing.owner_clear.as_slice())
        .bind(&selection.viewing.roles)
        .bind(readable)
        .bind(filtering.roles)
        .bind(filtering.location)
        .bind(filtering.owner.map(|(sealed, _)| sealed.to_vec()))
        .bind(filtering.owner.map(|(_, clear)| clear.to_vec()))
        .bind(filtering.unowned)
        .bind(filtering.subject_keys)
        .bind(filtering.subject_indexes)
        .bind(filtering.definitions)
        .bind(filtering.priorities)
        .bind(filtering.due_before.map(|(second, _)| second))
        .bind(filtering.due_before.map(|(_, nanosecond)| nanosecond))
        .bind(filtering.coordination_only)
        .bind(offset)
        .bind(limit)
        .fetch_all(pool)
        .await?
        .iter()
        .map(PageRow::read)
        .collect::<Result<Vec<_>, _>>()?;
    let (total, unread) = rows
        .first()
        .map_or((0, false), |row| (row.total, row.unread));
    if unread {
        return Err(rules::WorklistError::Instant.into());
    }
    let mut paged = Page {
        offerings: Vec::new(),
        order: Vec::new(),
        total: usize::try_from(total).map_err(|_negative| ExecutionError::Inconsistent)?,
    };
    let mut at: BTreeMap<Uuid, usize> = BTreeMap::new();
    for mut row in rows {
        let Some((execution_id, task)) = row_task(&mut row, selection.keys)? else {
            continue;
        };
        let index = if let Some(index) = at.get(&execution_id) {
            *index
        } else {
            paged.offerings.push(row_offering(
                execution_id,
                row,
                definitions,
                selection.keys,
            )?);
            let index = paged.offerings.len() - 1;
            at.insert(execution_id, index);
            index
        };
        let offering = paged
            .offerings
            .get_mut(index)
            .ok_or(ExecutionError::Inconsistent)?;
        offering.tasks.push(task);
        paged.order.push((index, offering.tasks.len() - 1));
    }
    Ok(paged)
}

/// The page task of `row`, opened with its key, with its execution id;
/// `None` on the row of an empty page.
fn row_task(
    row: &mut PageRow,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Option<(Uuid, OpenTask)>, WorklistError> {
    let Some(item) = row.task.take() else {
        return Ok(None);
    };
    let (execution_id, key_id) = (item.1, item.5);
    let stored = execution::item_from_row(item, key_id.and_then(|key_id| keys.get(&key_id)))?;
    let ItemExecution::TaskExecution(task) = stored.record else {
        return Err(ExecutionError::Inconsistent.into());
    };
    Ok(Some((
        execution_id,
        OpenTask {
            task: *task,
            row_version: stored.row_version,
            key_id,
        },
    )))
}

/// The execution `execution_id` of `row`, opened with its key, with its
/// definition and its pending proposals and open holds, and no task yet.
fn row_offering(
    execution_id: Uuid,
    row: PageRow,
    definitions: &Definitions,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Offering, WorklistError> {
    let (Some(artefact), Some(execution)) = (row.artefact, row.execution) else {
        return Err(ExecutionError::Inconsistent.into());
    };
    let key_id = execution.3;
    let key = key_id.and_then(|key_id| keys.get(&key_id));
    let stored = execution::work_plan_from_row(execution_id, execution, key)?;
    let definition = definitions
        .plans
        .get(&artefact)
        .ok_or(ExecutionError::Inconsistent)?
        .as_ref()
        .clone();
    Ok(Offering {
        execution: stored.record,
        key_id,
        definition,
        task_definitions: definitions.refined.clone(),
        tasks: Vec::new(),
        proposals: records(row.proposals.as_deref())?,
        holds: records(row.holds.as_deref())?,
    })
}

/// Reads the JSON array of records `json`.
fn records<T: serde::de::DeserializeOwned>(json: Option<&str>) -> Result<Vec<T>, WorklistError> {
    serde_json::from_str(json.unwrap_or("[]")).map_err(WorklistError::Json)
}
