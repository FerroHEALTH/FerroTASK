// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executor of a PROC 2.0.0 work plan execution's phases, each one
//! transaction over the stored records.
//!
//! [`create`], [`activate`] and [`terminate`] run the draft's "Phases"
//! through [`ferrotask_engine::phase`], and [`add_discretionary`] runs
//! `add_discretionary_item` through [`ferrotask_engine::group::discretionary`]
//! (`docs/architecture.md` section 7.2). Each reads what the engine needs,
//! the halts in force among it, hands it to the pure engine function, and
//! stores the records it returns with their events through
//! [`crate::execution`], so a change and its history commit together. No
//! specification governs the transaction boundaries: our own design.

use ferrotask_engine::execution::Act;
use ferrotask_engine::group::Classification;
use ferrotask_engine::group::discretionary::{self, AdditionRefusal, Requester};
use ferrotask_engine::halt::Halts as EngineHalts;
use ferrotask_engine::history::{EventRefusal, Pending};
use ferrotask_engine::lifecycle::{self, Enclosing};
use ferrotask_engine::phase::{
    self, Activate, ActivateError, Create, CreateError, HandOffs, Place, Reached,
};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::halt::{self, HaltError};
use crate::history::Head;
use crate::seal::{IdSource, SealError, SubjectKey};
use crate::transition::Recording;

/// An executor step that was not taken; its transaction commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExecutorError {
    /// The halts in force could not be read.
    #[error("the halts in force could not be read")]
    Halt(#[from] HaltError),
    /// `create_execution` refused the request.
    #[error("the execution was not created")]
    Create(#[from] CreateError),
    /// `activate` refused the execution.
    #[error("the execution was not activated")]
    Activate(#[from] ActivateError),
    /// `add_discretionary_item` refused the addition.
    #[error("the discretionary item was not added")]
    Addition(#[from] AdditionRefusal),
    /// The definition's content hash is not 32 bytes of hexadecimal.
    #[error("the definition's content hash is no SHA-256 in hexadecimal")]
    ContentHash,
    /// The item execution named is no group execution.
    #[error("the item execution is no group execution")]
    NotAGroup,
    /// A state of an item execution is outside the `TASK_STATE` set.
    #[error("an item execution's state is outside TASK_STATE")]
    State(#[source] lifecycle::Refusal),
    /// The history model refused an event the engine built.
    #[error("the history model refused an event")]
    Event(#[from] EventRefusal),
    /// The records could not be read or written.
    #[error("the execution records could not be read or written")]
    Execution(#[from] ExecutionError),
    /// No seed for the step's record uids could be drawn.
    #[error("no record uid could be minted")]
    Mint(#[source] SealError),
    /// A statement failed.
    #[error("an executor statement failed")]
    Store(#[from] sqlx::Error),
}

/// Returns the engine's view of the halts in force.
async fn halts(tx: &mut PgConnection) -> Result<EngineHalts, HaltError> {
    let stored = halt::in_force(tx).await?;
    let mut halts = if stored.all() {
        EngineHalts::global()
    } else {
        EngineHalts::none()
    };
    for hash in &stored.artefacts {
        halts = halts.with_artefact(hex::encode(hash));
    }
    Ok(halts)
}

/// Returns a minter of new record uids for one step.
fn minter() -> Result<impl FnMut() -> HierObjectId, ExecutorError> {
    let mut ids = IdSource::new().map_err(ExecutorError::Mint)?;
    Ok(move || ids.next_id().into())
}

/// Admits each built event into the history model.
fn pending(events: Vec<ExecutionEvent>) -> Result<Vec<Pending>, EventRefusal> {
    events.into_iter().map(Pending::new).collect()
}

/// Returns the content hash of a definition version, given in hexadecimal.
fn content_hash(hex_hash: &str) -> Result<[u8; 32], ExecutorError> {
    hex::decode(hex_hash)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or(ExecutorError::ContentHash)
}

/// Runs `create_execution` for one subject and stores the new execution,
/// its first events and its parameter values, unless a halt in force halts
/// the definition.
///
/// The execution and its values are sealed under `recording.subject` for an
/// individual subject.
///
/// # Errors
///
/// Returns [`ExecutorError::Create`] for a request `create_execution`
/// refuses, a halted definition among them, [`ExecutorError::ContentHash`]
/// for a content hash that is no SHA-256, and another [`ExecutorError`]
/// when a read or write fails.
pub async fn create(
    pool: &PgPool,
    create: &Create<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let artefact = content_hash(create.content_hash)?;
    let mut tx = pool.begin().await?;
    let halts = halts(&mut tx).await?;
    let created = phase::create(create, &halts)?;
    let execution_id = execution::uuid(&created.execution.uid)?;
    let mut events = pending(created.events)?.into_iter();
    let first: Vec<Pending> = events.by_ref().take(1).collect();
    let mut head =
        execution::create(&mut tx, &artefact, &created.execution, first, recording).await?;
    let values: Vec<ContextValue> = created
        .values
        .into_iter()
        .map(|supplied| ContextValue {
            work_plan_execution: created.execution.uid.clone(),
            variable: supplied.name,
            scope: None,
            state: ValueState::Present,
            value: Some(Box::new(supplied.value)),
            as_of: create.act.at.clone(),
            source: None,
        })
        .collect();
    let rest: Vec<Pending> = events.collect();
    if !rest.is_empty() {
        head = execution::write(
            &mut tx,
            execution_id,
            &Change {
                values: values.iter().collect(),
                ..Change::default()
            },
            rest,
            recording,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(head)
}

/// Activates the `planned` execution `execution_id` of `definition`
/// ("Phases", Activation) and stores what activation creates, unless a
/// halt in force halts the definition.
///
/// `origin` is the value of `WORK_PLAN._timeline_origin_` the caller
/// evaluated. A sealed execution opens under `recording.subject`.
///
/// # Errors
///
/// Returns [`ExecutorError::Activate`] for an execution that is not
/// `planned` or a halted definition, and another [`ExecutorError`] when a
/// read or write fails.
pub async fn activate(
    pool: &PgPool,
    execution_id: Uuid,
    definition: &WorkPlan,
    origin: Option<Iso8601DateTime>,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::work_plan(&mut tx, execution_id, recording.subject).await?;
    let artefact = artefact_of(&mut tx, execution_id).await?;
    let halts = halts(&mut tx).await?;
    let mut mint = minter()?;
    let activated = phase::activate(
        &Activate {
            execution: &stored.record,
            definition,
            content_hash: &hex::encode(artefact),
            origin,
            act,
        },
        &halts,
        &mut mint,
    )?;
    let items = reached_items(&activated.reached);
    let change = Change {
        work_plan: Some((&activated.execution, stored.row_version)),
        plans: activated.plans.iter().map(Write::New).collect(),
        items: items.iter().map(Write::New).collect(),
        values: Vec::new(),
    };
    let head = execution::write(
        &mut tx,
        execution_id,
        &change,
        pending(activated.events)?,
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(head)
}

/// The content hash of the definition version an execution runs.
async fn artefact_of(tx: &mut PgConnection, execution_id: Uuid) -> Result<[u8; 32], ExecutorError> {
    let artefact: Vec<u8> =
        sqlx::query_scalar("SELECT artefact_hash FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_one(&mut *tx)
            .await?;
    <[u8; 32]>::try_from(artefact).map_err(|_bytes| ExecutorError::ContentHash)
}

/// The item executions a reach created, groups first.
fn reached_items(reached: &Reached) -> Vec<ItemExecution> {
    reached
        .groups
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .chain(reached.tasks.iter().cloned().map(ItemExecution::from))
        .collect()
}

/// Ends the execution `execution_id` at `at` once its top-level plans have
/// ended and no hand-off it started is open ("Phases", Termination), and
/// returns the status it ended in; `None` while it runs on.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when a read or write fails.
pub async fn terminate(
    pool: &PgPool,
    execution_id: Uuid,
    hand_offs: HandOffs,
    at: &Iso8601DateTime,
    recording: Recording<'_>,
) -> Result<Option<ExecutionStatus>, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::work_plan(&mut tx, execution_id, recording.subject).await?;
    let plans: Vec<_> = execution::plans(&mut tx, execution_id)
        .await?
        .into_iter()
        .map(|plan| plan.record)
        .collect();
    let Some(status) = phase::terminal_status(&stored.record, &plans, hand_offs) else {
        return Ok(None);
    };
    let (ended, event) = phase::terminate(&stored.record, status.clone(), at);
    execution::write(
        &mut tx,
        execution_id,
        &Change {
            work_plan: Some((&ended, stored.row_version)),
            ..Change::default()
        },
        vec![Pending::new(event)?],
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(status))
}

/// An `add_discretionary_item` on one group execution.
#[derive(Debug, Clone)]
pub struct Addition<'a> {
    /// The group execution.
    pub group: Uuid,
    /// The ordering of the group's definition.
    pub ordering: &'a GroupOrdering,
    /// The offer.
    pub offer: &'a DiscretionaryItem,
    /// The outcome of the offer's `applicability`, when it has one.
    pub applicability: Option<Classification>,
    /// Who asks.
    pub requester: Requester<'a>,
    /// The performer's act, whose caller is the event's actor.
    pub act: Act<'a>,
}

/// Adds a discretionary item to a group execution and stores the
/// `STRUCTURE_EVENT` `discretionary_added` with its actor (PROC 2.0.0
/// draft, `DISCRETIONARY_ITEM`; `STRUCTURE_EVENT`).
///
/// The item joins the group after its existing members: a parallel group
/// reaches it at once, and so does a sequential group whose members have
/// all ended; otherwise it is reached when the members before it end. Its
/// execution is created only when it is reached (rule E2), marked
/// `discretionary`.
///
/// # Errors
///
/// Returns [`ExecutorError::NotAGroup`] for an item execution that is no
/// group, [`ExecutorError::Addition`] for an addition the offer refuses,
/// and another [`ExecutorError`] when a read or write fails.
pub async fn add_discretionary(
    pool: &PgPool,
    addition: Addition<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, addition.group, key).await?;
    let ItemExecution::GroupExecution(group) = &stored.record else {
        return Err(ExecutorError::NotAGroup);
    };
    let enclosing = if lifecycle::outcome(&group.state)
        .map_err(ExecutorError::State)?
        .is_terminal()
    {
        Enclosing::Ended
    } else {
        Enclosing::Open
    };
    let item_id = discretionary::item_id(&addition.offer.item).to_owned();
    let earlier = group
        .added_items
        .iter()
        .flatten()
        .filter(|added| **added == item_id)
        .count();
    discretionary::admit(
        addition.offer,
        enclosing,
        addition.applicability,
        &addition.requester,
        u32::try_from(earlier).unwrap_or(u32::MAX),
    )?;
    let mut grown = group.as_ref().clone();
    grown.added_items.get_or_insert_with(Vec::new).push(item_id);
    let mut events = vec![Pending::new(ExecutionEvent::from(discretionary::added(
        addition.offer,
        grown.uid.clone(),
        addition.act.caller.actor.clone(),
        0,
        addition.act.at.clone(),
    )))?];
    let reaches_now = *addition.ordering == GroupOrdering::Parallel
        || members_ended(&mut tx, stored.execution_id, addition.group, key).await?;
    let mut reached = Reached::default();
    if reaches_now {
        let mut mint = minter()?;
        reached = phase::reach(
            &addition.offer.item,
            Place {
                plan_execution: &grown.plan_execution,
                parent: Some(&grown.uid),
            },
            &addition.act,
            &mut mint,
        );
        mark_discretionary(&mut reached);
    }
    let items = reached_items(&reached);
    let grown = ItemExecution::from(grown);
    let mut writes = vec![Write::Changed {
        record: &grown,
        row_version: stored.row_version,
    }];
    writes.extend(items.iter().map(Write::New));
    events.extend(pending(reached.events)?);
    let head = execution::write(
        &mut tx,
        stored.execution_id,
        &Change {
            items: writes,
            ..Change::default()
        },
        events,
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(head)
}

/// Whether every member execution of the group `group` has ended.
async fn members_ended(
    tx: &mut PgConnection,
    execution_id: Uuid,
    group: Uuid,
    key: Option<&SubjectKey>,
) -> Result<bool, ExecutorError> {
    let group = HierObjectId::from(group);
    for stored in execution::items(tx, execution_id, key).await? {
        let (parent, state) = match &stored.record {
            ItemExecution::GroupExecution(item) => (item.parent.as_ref(), &item.state),
            ItemExecution::TaskExecution(item) => (item.parent.as_ref(), &item.state),
        };
        if parent == Some(&group)
            && !lifecycle::outcome(state)
                .map_err(ExecutorError::State)?
                .is_terminal()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Marks the root of a reach, the added item, as added by a performer: its
/// record and its creation event.
fn mark_discretionary(reached: &mut Reached) {
    let Some(ExecutionEvent::TaskTransitionEvent(event)) = reached.events.first_mut() else {
        return;
    };
    let TaskTransitionEvent::ItemExecutionCreatedEvent(created) = event.as_mut() else {
        return;
    };
    created.discretionary = true;
    let root = created.item_execution.clone();
    for group in &mut reached.groups {
        if group.uid == root {
            group.discretionary = true;
        }
    }
    for task in &mut reached.tasks {
        if task.uid == root {
            task.discretionary = true;
        }
    }
}
