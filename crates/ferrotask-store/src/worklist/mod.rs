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
//! ([`definitions`]), then [`page`] selects the tasks the caller sees by
//! role or by ownership, filters them, walks them in the draft's order by
//! the `item_execution_worklist_order` index from the [`Place`] the page
//! starts after and stops at the page, in one statement that opens no
//! record. Only the subject keys of the page's
//! tasks are opened, and only the page's records with them. A caller
//! confined to one EHR's compartment is held to the subject keys of that
//! EHR, found by its blind lookup index, never by opening a key. The total
//! is counted only when asked for. No specification governs the read: our
//! own design.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferrotask_engine::worklist::{self as rules, Priority};
use ferrotask_engine::{perform, phase};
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
use sqlx::PgPool;
use sqlx::postgres::{PgArguments, Postgres};
use sqlx::query::Query;
use uuid::Uuid;

use crate::artefact::ArtefactError;
use crate::execution::ExecutionError;
use crate::executor::ExecutorError;
use crate::seal::{CLEAR_INDEX_ALGORITHM, INDEX_ALGORITHM, Kek, SubjectKey, clear_index};
use crate::subject::SubjectError;

mod statement;

use statement::{
    Filtering, Opened, PageRow, open_into, page_statement, row_offering, row_task, subject_keys,
};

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
    /// A subject key of the page does not open.
    #[error(transparent)]
    Subject(#[from] SubjectError),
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
    refined: Arc<[TaskDefinition]>,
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
/// Each artefact stops at its first such task, through the executions of
/// that artefact, so the read costs the artefacts and not the executions.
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
         WHERE a.kind = 'tp' AND (SELECT 1 FROM work_plan_execution w \
           JOIN item_execution i ON i.execution_id = w.execution_id \
           WHERE w.artefact_hash = a.content_hash AND NOT i.is_group AND i.state = ANY($1) \
           LIMIT 1) IS NOT NULL \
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
        let mut items = Vec::new();
        ferrotask_tp::derived::each_item(plan, &mut |item| items.push(item));
        for item in items {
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
        refined: task_definitions.into(),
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
    /// The definition it runs, shared with the page's other offerings of
    /// it.
    pub definition: Arc<WorkPlan>,
    /// The task definitions its tasks refine, shared by the page.
    pub task_definitions: Arc<[TaskDefinition]>,
    /// Its task executions on the page, in the page's order.
    pub tasks: Vec<OpenTask>,
    /// Its `PROPOSAL`s in `pending`.
    pub proposals: Vec<Proposal>,
    /// Its `HOLD`s in `open`.
    pub holds: Vec<Hold>,
}

/// One page of the worklist.
#[derive(Debug)]
pub struct Page {
    /// The executions of the page's tasks, in the order of their first
    /// task on the page.
    pub offerings: Vec<Offering>,
    /// The page's tasks in the draft's order, each as the index of its
    /// offering and of the task in that offering.
    pub order: Vec<(usize, usize)>,
    /// The place of each task of [`Page::order`], at the same position.
    pub places: Vec<Place>,
    /// Every task the caller sees that the filter selects, when the
    /// selection asked for the count.
    pub total: Option<usize>,
    /// The subject keys of the page's tasks and executions, by key id: the
    /// only keys the page opened.
    pub keys: BTreeMap<Uuid, SubjectKey>,
    /// The EHR id each opened key is the key of, by key id.
    pub ehrs: BTreeMap<Uuid, String>,
}

/// A task's place in the draft's order.
///
/// Its priority rank, due instant and available instant as seconds and
/// nanoseconds, each absent one folded past every present one as the
/// `item_execution_worklist_order` index folds it, and its uid.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Place {
    /// The priority rank.
    pub rank: i32,
    /// The due instant.
    pub due: (i64, i32),
    /// The available instant.
    pub available: (i64, i32),
    /// The task execution's uid.
    pub id: Uuid,
}

impl Place {
    /// The place before every task: a stored rank is never negative.
    pub const BEFORE: Self = Self {
        rank: i32::MIN,
        due: (i64::MIN, i32::MIN),
        available: (i64::MIN, i32::MIN),
        id: Uuid::nil(),
    };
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
    /// For a caller confined to one EHR's compartment, the subject keys
    /// of that EHR ([`compartment`]); `None` for a caller who is not.
    pub compartment: Option<&'a [Uuid]>,
    /// The place the page starts after; `None` for the first page.
    pub after: Option<Place>,
    /// The most tasks the page holds.
    pub limit: usize,
    /// Whether the page counts every task the selection selects, which
    /// reads them all.
    pub count: bool,
}

/// Returns the subject keys of the EHR whose blind lookup indexes are
/// `ehr_indexes`, the keys a caller confined to that EHR's compartment is
/// held to, opening none.
///
/// # Errors
///
/// Returns [`WorklistError::Store`] when the read fails.
pub async fn compartment(
    pool: &PgPool,
    ehr_indexes: &[Vec<u8>],
) -> Result<Vec<Uuid>, WorklistError> {
    Ok(
        sqlx::query_scalar("SELECT key_id FROM subject_key WHERE ehr_index = ANY($1)")
            .bind(ehr_indexes)
            .fetch_all(pool)
            .await?,
    )
}

/// Reads one page of the tasks `selection` selects, in the draft's order.
///
/// A page holds the task executions in the selection's states that the
/// caller sees and its filter selects, with their number when the
/// selection asks for it; only the subject keys and records of the page's
/// tasks are opened, except that a filter naming subjects opens the keys
/// its indexes are derived from.
///
/// # Errors
///
/// Returns [`WorklistError::Order`] for a `due_before` or a selected time
/// that is no instant, [`WorklistError::Execution`] for a record that does
/// not open or disagrees with its columns, [`WorklistError::Subject`] for a
/// subject key that does not open, [`WorklistError::Json`] for a proposal
/// or hold that does not read, and [`WorklistError::Store`] when the read
/// fails.
pub async fn page(
    pool: &PgPool,
    definitions: &Definitions,
    selection: &Selection<'_>,
) -> Result<Page, WorklistError> {
    let subject_keys = subject_keys(pool, definitions, selection).await?;
    let filtering = Filtering::of(selection, &subject_keys)?;
    let facts = definitions.columns();
    let after = selection.after.unwrap_or(Place::BEFORE);
    // NOTE: a page of more than i64::MAX tasks reads as one of i64::MAX.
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
        .bind(selection.compartment)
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
        .bind(after.rank)
        .bind(after.due.0)
        .bind(after.due.1)
        .bind(after.available.0)
        .bind(after.available.1)
        .bind(after.id)
        .bind(limit)
        .bind(selection.count)
        .fetch_all(pool)
        .await?
        .iter()
        .map(PageRow::read)
        .collect::<Result<Vec<_>, _>>()?;
    let (total, unread) = rows
        .first()
        .map_or((None, false), |row| (row.total, row.unread));
    if unread {
        return Err(rules::WorklistError::Instant.into());
    }
    let total = match total {
        Some(total) => {
            Some(usize::try_from(total).map_err(|_negative| ExecutionError::Inconsistent)?)
        }
        None if selection.count => Some(0),
        None => None,
    };
    let mut opened = Opened::default();
    for row in &rows {
        let task_key = row.task.as_ref().and_then(|task| task.5);
        let execution_key = row.execution.as_ref().and_then(|execution| execution.3);
        open_into(&mut opened, selection.kek, task_key, row.task_key.as_ref())?;
        open_into(
            &mut opened,
            selection.kek,
            execution_key,
            row.execution_key.as_ref(),
        )?;
    }
    paged(rows, definitions, opened, total)
}

/// The page of `rows` with the keys `opened` opened them under.
fn paged(
    rows: Vec<PageRow>,
    definitions: &Definitions,
    opened: Opened,
    total: Option<usize>,
) -> Result<Page, WorklistError> {
    let Opened { keys, ehrs } = opened;
    let mut paged = Page {
        offerings: Vec::new(),
        order: Vec::new(),
        places: Vec::new(),
        total,
        keys: BTreeMap::new(),
        ehrs,
    };
    let mut at: BTreeMap<Uuid, usize> = BTreeMap::new();
    for mut row in rows {
        let Some(place) = row.place else {
            continue;
        };
        let Some((execution_id, task)) = row_task(&mut row, &keys)? else {
            continue;
        };
        let index = if let Some(index) = at.get(&execution_id) {
            *index
        } else {
            paged
                .offerings
                .push(row_offering(execution_id, row, definitions, &keys)?);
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
        paged.places.push(place);
    }
    paged.keys = keys;
    Ok(paged)
}
