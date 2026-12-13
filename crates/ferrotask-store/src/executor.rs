// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executor of a PROC 2.0.0 work plan execution's phases, each one
//! transaction over the stored records.
//!
//! [`create`], [`update`], [`activate`] and [`terminate`] run the draft's "Phases"
//! through [`ferrotask_engine::phase`], [`add_discretionary`] runs
//! `add_discretionary_item` through [`ferrotask_engine::group::discretionary`]
//! (`docs/architecture.md` section 7.2), and [`transition`] runs the task
//! operation `transition` through [`ferrotask_engine::perform`] (section
//! 8.2). Each reads what the engine needs,
//! the halts in force among it, hands it to the pure engine function, and
//! stores the records it returns with their events through
//! [`crate::execution`], so a change and its history commit together. No
//! specification governs the transaction boundaries: our own design.

use ferrotask_engine::arm::{self, ArmError, NoAppointments, RecordTimers, Timeline};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::condition::outcome;
use ferrotask_engine::execution::{
    self as execution_ops, Act, Attempt, Concept, EndError, Ended, Ending, Loaded, OpenTask,
    Replace as ExecutionReplace, ReplaceError, Retry as ExecutionRetry, RetryError, Work,
};
use ferrotask_engine::focus;
use ferrotask_engine::group::discretionary::{self, AdditionRefusal, Requester};
use ferrotask_engine::halt::Halts as EngineHalts;
use ferrotask_engine::history::{EventRefusal, Pending};
use ferrotask_engine::lifecycle::{self, Commits, Enclosing};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::hold as engine_hold;
use ferrotask_engine::patient;
use ferrotask_engine::perform::{self, Rights, TransitionRefusal};
use ferrotask_engine::phase::{
    self, Activate, ActivateError, Create, CreateError, HandOffs, OriginError, Place, Reached,
    Supplied, Update, UpdateError,
};
use ferrotask_engine::repeat::instances;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Replacement, Write};
use crate::halt::{self, HaltError};
use crate::history::Head;
use crate::moves::{self as store_moves, MoveError};
use crate::scope::{self, ScopeError};
use crate::seal::{IdSource, SealError, SubjectKey, random_id};
use crate::timer::{self, NewTimer, TimerError};
use crate::transition::{Applied, Recording};
use crate::unit::Unit;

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
    /// `update_execution` refused the update.
    #[error("the execution was not updated")]
    Update(#[from] UpdateError),
    /// `activate` refused the execution.
    #[error("the execution was not activated")]
    Activate(#[from] ActivateError),
    /// The definition's `timeline_origin` gives the timeline no origin.
    #[error("the timeline origin was not evaluated")]
    Origin(#[from] OriginError),
    /// An offer's `applicability` could not be evaluated.
    #[error("the offer's applicability could not be evaluated")]
    Applicability(#[source] Box<outcome::OutcomeError>),
    /// `add_discretionary_item` refused the addition.
    #[error("the discretionary item was not added")]
    Addition(#[from] AdditionRefusal),
    /// `suspend_execution`, `resume_execution` or `mark_execution_in_error`
    /// refused the execution.
    #[error("the execution's status was not changed")]
    Control(#[from] ferrotask_engine::control::ControlError),
    /// A choice group's guards could not be evaluated.
    #[error("a choice group's guards could not be evaluated")]
    Guards(#[source] Box<ferrotask_engine::group::guards::GuardError>),
    /// The choice group's definition cannot take the choice.
    #[error("the choice was not made")]
    Choice(#[source] ferrotask_engine::group::choice::ChoiceError),
    /// A performer's choice against the rule was refused.
    #[error("the override was refused")]
    Override(#[source] ferrotask_engine::group::choice::OverrideRefusal),
    /// A proposal step was refused.
    #[error("the proposal step was refused")]
    Proposal(#[source] ferrotask_engine::moves::proposal::ProposalRefusal),
    /// `notify` refused the notification.
    #[error("the notification was refused")]
    Notify(#[from] arm::events::NotifyRefusal),
    /// The definition's content hash is not 32 bytes of hexadecimal.
    #[error("the definition's content hash is no SHA-256 in hexadecimal")]
    ContentHash,
    /// The item execution named is no group execution.
    #[error("the item execution is no group execution")]
    NotAGroup,
    /// The item execution named is no task execution.
    #[error("the item execution is no task execution")]
    NotATask,
    /// `replace_execution` was asked of [`end`], which [`replace`] runs.
    #[error("a replacement is run by replace")]
    NotAnEnd,
    /// `retry` refused the task execution.
    #[error("the task execution was not retried")]
    Retry(#[source] Box<RetryError>),
    /// `cancel_execution` or `abandon_execution` refused the execution.
    #[error("the execution was not ended")]
    End(#[source] Box<EndError>),
    /// `replace_execution` refused the replacement.
    #[error("the execution was not replaced")]
    Replace(#[source] Box<ReplaceError>),
    /// A scope of the ended execution could not be left.
    #[error("a scope of the execution could not be left")]
    Scope(#[from] ScopeError),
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
    /// A parallel repeat's instances or a focus could not be resolved.
    #[error("the reached executions could not be resolved")]
    Reach(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A timer of a reached item could not be computed.
    #[error("a timer of a reached item could not be computed")]
    Arm(#[from] ArmError),
    /// A timer could not be armed.
    #[error("a timer could not be armed")]
    Timer(#[from] TimerError),
    /// The watches a reached item needs could not be named.
    #[error("the watches of a reached item could not be named")]
    Arming(#[source] Box<ferrotask_engine::change::arming::ArmingError>),
    /// A watch could not be armed.
    #[error("a watch could not be armed")]
    Watch(#[from] crate::watch::WatchError),
    /// The act's instant is no RFC 3339 instant.
    #[error("the act's instant is no instant")]
    Instant(#[source] jiff::Error),
    /// `transition` refused the move.
    #[error("the task execution was not moved")]
    Transition(#[from] TransitionRefusal),
    /// The item execution's row version is not the one the caller expects:
    /// a concurrent change committed first.
    #[error("the item execution changed under the operation")]
    Conflict {
        /// The row version the caller expected.
        expected: i64,
    },
    /// The task's item is not in the definition the caller gave.
    #[error("the task's item is not in its definition")]
    NotInDefinition,
    /// The open hold on the task could not be released.
    #[error("the hold on the task was not released")]
    Hold(#[source] Box<MoveError>),
    /// The execution's definition or the instants its items were reached
    /// could not be read.
    #[error("the execution's definition could not be read")]
    Read(#[source] Box<crate::rearm::RearmError>),
    /// A task definition the definition's tasks refine is no
    /// `TASK_DEFINITION`.
    #[error("a task definition does not read")]
    TaskDefinition(#[source] serde_json::Error),
    /// A timer's kind names no timer of an item.
    #[error("a timer's kind names no timer of an item")]
    Slot(#[source] arm::UnknownSlot),
    /// A stored instant is out of range.
    #[error("a stored instant is out of range")]
    Clock,
    /// A timeout the engine refuses to apply.
    #[error("the timeout was not applied")]
    Timeout(#[source] Box<arm::timeout::TimeoutError>),
    /// An exit the engine refuses.
    #[error("the exit was not applied")]
    Exit(#[source] Box<ferrotask_engine::exit::ExitError>),
    /// A sequential repeat's next iteration cannot be computed.
    #[error("the next iteration was not created")]
    Sequential(#[source] Box<ferrotask_engine::repeat::sequential::SequentialError>),
    /// A sequential repeat's `until_condition` cannot be evaluated.
    #[error("the until_condition was not evaluated")]
    Until(#[source] Box<ferrotask_engine::repeat::until::UntilError>),
    /// A precondition or an exit condition cannot be evaluated.
    #[error("a condition was not evaluated")]
    Condition(#[source] Box<outcome::OutcomeError>),
    /// A state trigger cannot be evaluated.
    #[error("a state trigger was not evaluated")]
    Trigger(#[source] Box<ferrotask_engine::condition::armed::TriggerError>),
    /// A `confirmation` outside its set.
    #[error("a confirmation policy was not read")]
    Confirmation(#[source] Box<ferrotask_engine::moves::confirmation::PolicyRefusal>),
    /// The steps after one move did not come to rest.
    #[error("the moves after a move did not come to rest")]
    Unsettled,
    /// An engine move after a reach or an end that the engine cannot take.
    #[error("the engine's move after a reach or an end was not taken")]
    Advance(#[source] Box<ferrotask_engine::advance::AdvanceError>),
    /// A step would create a record on FerroTASK's own account, and no
    /// service identity is configured to attribute it to.
    #[error("no service identity is configured to attribute an engine-created record to")]
    NoServiceIdentity,
}

impl From<RetryError> for ExecutorError {
    fn from(error: RetryError) -> Self {
        Self::Retry(Box::new(error))
    }
}

impl From<EndError> for ExecutorError {
    fn from(error: EndError) -> Self {
        Self::End(Box::new(error))
    }
}

impl From<ReplaceError> for ExecutorError {
    fn from(error: ReplaceError) -> Self {
        Self::Replace(Box::new(error))
    }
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
pub(crate) fn minter() -> Result<impl FnMut() -> HierObjectId, ExecutorError> {
    let mut ids = IdSource::new().map_err(ExecutorError::Mint)?;
    Ok(move || ids.next_id().into())
}

/// Admits each built event into the history model.
pub(crate) fn pending(events: Vec<ExecutionEvent>) -> Result<Vec<Pending>, EventRefusal> {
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
    let mut tx = pool.begin().await?;
    let head = create_in(&mut tx, create, recording).await?;
    tx.commit().await?;
    Ok(head)
}

/// Runs [`create`] inside the caller's transaction `tx`, which the caller
/// commits, so several executions are created all or none (PROC 2.0.0
/// draft, `create_execution` with one or more subjects).
///
/// # Errors
///
/// As [`create`]; the caller rolls `tx` back on an error.
pub async fn create_in(
    tx: &mut PgConnection,
    create: &Create<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let artefact = content_hash(create.content_hash)?;
    let halts = halts(&mut *tx).await?;
    let created = phase::create(create, &halts)?;
    let execution_id = execution::uuid(&created.execution.uid)?;
    let mut events = pending(created.events)?.into_iter();
    let first: Vec<Pending> = events.by_ref().take(1).collect();
    let mut head = execution::create(tx, &artefact, &created.execution, first, recording).await?;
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
            tx,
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
    Ok(head)
}

/// An `update_execution` of the `planned` execution `execution`.
#[derive(Debug, Clone)]
pub struct Updating<'a> {
    /// The execution.
    pub execution: Uuid,
    /// Its definition.
    pub definition: &'a WorkPlan,
    /// The parameter values it sets.
    pub parameters: &'a [Supplied],
    /// The new `based_on`.
    pub based_on: Option<Vec<LocatableRef>>,
    /// The new `encounter`.
    pub encounter: Option<ObjectRef>,
    /// The new `timeline_origin`.
    pub timeline_origin: Option<Iso8601DateTime>,
    /// Who updates it, when and why.
    pub act: Act<'a>,
}

/// Runs `update_execution` on a `planned` execution and stores the record,
/// the parameter values and the events that record them (rule E28).
///
/// # Errors
///
/// Returns [`ExecutorError::Update`] for an update the draft refuses, an
/// execution that is no longer `planned` among them, and another
/// [`ExecutorError`] when a read or write fails; nothing is then changed.
pub async fn update(
    pool: &PgPool,
    updating: Updating<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::work_plan(&mut tx, updating.execution, recording.subject).await?;
    let updated = phase::update(&Update {
        execution: &stored.record,
        definition: updating.definition,
        parameters: updating.parameters,
        based_on: updating.based_on,
        encounter: updating.encounter,
        timeline_origin: updating.timeline_origin,
        act: updating.act.clone(),
    })?;
    let values: Vec<ContextValue> = updated
        .values
        .into_iter()
        .map(|supplied| ContextValue {
            work_plan_execution: updated.execution.uid.clone(),
            variable: supplied.name,
            scope: None,
            state: ValueState::Present,
            value: Some(Box::new(supplied.value)),
            as_of: updating.act.at.clone(),
            source: None,
        })
        .collect();
    let head = execution::write(
        &mut tx,
        updating.execution,
        &Change {
            work_plan: Some((&updated.execution, stored.row_version)),
            values: values.iter().collect(),
            ..Change::default()
        },
        pending(updated.events)?,
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(head)
}

/// Activates the `planned` execution `execution_id` of `definition`
/// ("Phases", Activation) and stores what activation creates, unless a
/// halt in force halts the definition.
///
/// The definition's `WORK_PLAN._timeline_origin_` is evaluated over the
/// execution's context values ([`phase::origin`]). A sealed execution
/// opens under `recording.subject`. The instances of each parallel repeat
/// reached are created with their
/// `instance_variable` values, and every focus is resolved through `cdr`
/// ([`ferrotask_engine::repeat::instances`], [`ferrotask_engine::focus`]).
/// The CDR is asked between the read and the write, and the write
/// compares the execution's row version, so a concurrent change is
/// refused rather than overwritten. With `expected`, an execution whose
/// row version is another is refused before anything is read further.
///
/// # Errors
///
/// Returns [`ExecutorError::Conflict`] when the row version is not
/// `expected`, [`ExecutorError::Activate`] for an execution that is not
/// `planned` or a halted definition, [`ExecutorError::Origin`] for a
/// `timeline_origin` that gives no instant, [`ExecutorError::Reach`] for
/// a repeat or a focus that cannot be resolved, and another
/// [`ExecutorError`] when a read or write fails.
pub async fn activate<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    execution_id: Uuid,
    expected: Option<i64>,
    definition: &WorkPlan,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::work_plan(&mut tx, execution_id, recording.subject).await?;
    if let Some(expected) = expected
        && stored.row_version != expected
    {
        return Err(ExecutorError::Conflict { expected });
    }
    let artefact = artefact_of(&mut tx, execution_id).await?;
    let halts = halts(&mut tx).await?;
    let stored_values = execution::values(&mut tx, execution_id, recording.subject).await?;
    let task_definitions = crate::timing::task_definitions(&mut tx, definition).await?;
    tx.commit().await?;
    let values = supplied(&stored_values);
    let origin = phase::origin(definition, &stored.record, &values)?;
    let now = instant(act.at)?;
    let reach_act = act.clone();
    let mut mint = minter()?;
    let mut activated = phase::activate(
        &Activate {
            execution: &stored.record,
            definition,
            task_definitions: &task_definitions,
            content_hash: &hex::encode(artefact),
            origin,
            act,
        },
        &halts,
        &mut mint,
    )?;
    let bound = instances::reached(
        cdr,
        definition,
        &values,
        &mut activated.reached,
        instances::Reach {
            work_plan_execution: &stored.record.uid,
            act: &reach_act,
            task_definitions: &task_definitions,
            now: &now,
        },
        &mut mint,
    )
    .await
    .map_err(|error| ExecutorError::Reach(Box::new(error)))?;
    focus::reached(cdr, definition, &values, &mut activated.reached, &now)
        .await
        .map_err(|error| ExecutorError::Reach(Box::new(error)))?;
    focus::stamp(&mut activated.events, &activated.reached);
    let timeline = Timeline::of(&activated.execution)?;
    let armed = arm::stamp(
        &mut activated.reached,
        &mut activated.events,
        arm::Plans {
            known: &activated.plans,
            started: &activated.plans,
        },
        definition,
        now.timestamp(),
        &timeline,
        &NoAppointments,
    )?;
    let items = reached_items(&activated.reached);
    let change = Change {
        work_plan: Some((&activated.execution, stored.row_version)),
        plans: activated.plans.iter().map(Write::New).collect(),
        items: items.iter().map(Write::New).collect(),
        values: bound.iter().collect(),
    };
    let mut events = activated.events;
    events.append(&mut activated.reached.events);
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let head = unit
        .write(execution_id, &change, pending(events)?, recording)
        .await?;
    let key = recording.subject;
    arm_reach(&mut unit, execution_id, definition, &armed, &items, key).await?;
    let reached: Vec<HierObjectId> = activated
        .reached
        .tasks
        .iter()
        .map(|task| task.uid.clone())
        .collect();
    let mut enabled =
        crate::advance::enable_reached(&mut unit, execution_id, &reached, &now, recording).await?;
    enabled
        .extend(crate::choice::settle_open(&mut unit, cdr, execution_id, &now, recording).await?);
    if enabled.is_empty() {
        tx.commit().await?;
        return Ok(head);
    }
    after_moves(&mut unit, cdr, execution_id, enabled, &now, recording).await?;
    let head = crate::history::last(&mut unit, execution_id)
        .await
        .map_err(ExecutionError::from)?
        .unwrap_or(head);
    tx.commit().await?;
    Ok(head)
}

/// The live scope `timer` of the record `record` is armed in: the
/// record's own, or for the event of an event choice group's branch, that
/// branch's scope inside the group's ("Timing and events", Arming).
pub(crate) async fn timer_scope(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: &RecordTimers,
    timer: &arm::Timer,
) -> Result<scope::ScopeId, ExecutorError> {
    let uid = execution::uuid(&record.record)?;
    if let arm::Slot::Branch(index) = timer.slot {
        let branch = record
            .branches
            .get(index)
            .ok_or(ExecutionError::Inconsistent)?;
        return Ok(scope::branch(tx, execution_id, uid, branch).await?);
    }
    Ok(scope::live_of(tx, execution_id, uid)
        .await?
        .ok_or(ExecutionError::Inconsistent)?
        .id)
}

/// Arms the timers of each record a reach created in that record's scope,
/// in the transaction that created it ("Timing and events", Arming).
pub(crate) async fn arm_timers(
    tx: &mut PgConnection,
    execution_id: Uuid,
    armed: &[RecordTimers],
) -> Result<(), ExecutorError> {
    for record in armed {
        for timer in &record.timers {
            let scope = timer_scope(tx, execution_id, record, timer).await?;
            timer::arm(
                tx,
                &NewTimer {
                    execution_id,
                    scope,
                    kind: &timer.slot.to_string(),
                    due_at: timer.due,
                    rule: None,
                    idempotency_key: &timer.key(&record.record),
                },
            )
            .await?;
        }
    }
    Ok(())
}

/// Arms the timers and the watches of the records a reach created, each in
/// its record's scope, in the transaction that created them ("Timing and
/// events", Arming; "Data requirements and change detection").
///
/// # Errors
///
/// As [`arm_timers`] and [`crate::watch::arm_reached`].
pub(crate) async fn arm_reach(
    tx: &mut PgConnection,
    execution_id: Uuid,
    definition: &WorkPlan,
    armed: &[RecordTimers],
    items: &[ItemExecution],
    key: Option<&SubjectKey>,
) -> Result<(), ExecutorError> {
    arm_timers(tx, execution_id, armed).await?;
    Box::pin(crate::watch::arm_reached(
        tx,
        execution_id,
        definition,
        items,
        key,
    ))
    .await
}

/// The stored execution-wide values as the engine reads them.
pub(crate) fn supplied(values: &[ContextValue]) -> Vec<Supplied> {
    values
        .iter()
        .filter(|value| value.scope.is_none())
        .filter_map(|value| {
            Some(Supplied {
                name: value.variable.clone(),
                r#type: String::new(),
                value: value.value.as_deref()?.clone(),
            })
        })
        .collect()
}

/// The instant of an act, in UTC.
pub(crate) fn instant(at: &Iso8601DateTime) -> Result<jiff::ZonedDateTime, ExecutorError> {
    at.value
        .parse::<jiff::Timestamp>()
        .and_then(|timestamp| timestamp.in_tz("UTC"))
        .map_err(ExecutorError::Instant)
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
    /// The row version of the group's scope the caller read.
    pub scope_version: i64,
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
    let group_scope = scope::live_of(&mut tx, stored.execution_id, addition.group)
        .await?
        .ok_or(ExecutionError::Inconsistent)?;
    scope::touch(&mut tx, group_scope.id, addition.scope_version).await?;
    let applicability = match addition.offer.applicability.as_deref() {
        Some(expression) => {
            let state = Unit::new(&mut tx).state(stored.execution_id, key).await?;
            let values = execution::values(&mut tx, stored.execution_id, key).await?;
            let visible = crate::timing::read_by(&state, Some(&group.uid), &values);
            Some(
                outcome::evaluate(&state.definition, expression, &visible)
                    .map_err(|error| ExecutorError::Applicability(Box::new(error)))?,
            )
        }
        None => None,
    };
    discretionary::admit(
        addition.offer,
        enclosing,
        applicability,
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
        let task_definitions = crate::timing::refined_by(&mut tx, &addition.offer.item).await?;
        let mut mint = minter()?;
        reached = phase::reach(
            &addition.offer.item,
            &task_definitions,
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

/// The task executions of a work plan execution, each with its row
/// version.
pub(crate) type Tasks = Vec<(TaskExecution, i64)>;

/// Retries the terminal task execution `task` as a new execution of its
/// item, and returns the new execution's uid (PROC 2.0.0 draft, "Retry";
/// rule E5).
///
/// The old execution keeps its state, and the new one takes the next execution number of the item in
/// its plan execution, with `retry_of` naming the old one. Both stay in
/// the history.
///
/// # Errors
///
/// Returns [`ExecutorError::NotATask`] for an item execution that is no
/// task, [`ExecutorError::Conflict`] when its row version is not
/// `expected`, [`ExecutorError::Retry`] for a retry the draft refuses, and
/// another [`ExecutorError`] when a read or write fails.
pub async fn retry(
    pool: &PgPool,
    task: Uuid,
    expected: i64,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<Uuid, ExecutorError> {
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, task, key).await?;
    let ItemExecution::TaskExecution(old) = &stored.record else {
        return Err(ExecutorError::NotATask);
    };
    if stored.row_version != expected {
        return Err(ExecutorError::Conflict { expected });
    }
    let place = retry_place(&mut tx, stored.execution_id, old, key).await?;
    let new_id = random_id().map_err(ExecutorError::Mint)?;
    let retried = execution_ops::retry(&ExecutionRetry {
        old,
        execution: &place.status,
        enclosing: place.enclosing,
        attempt: place.attempt,
        number: place.number,
        uid: new_id.into(),
        act,
    })?;
    let record = ItemExecution::from(retried.execution);
    execution::write(
        &mut tx,
        stored.execution_id,
        &Change {
            items: vec![Write::New(&record)],
            ..Change::default()
        },
        vec![Pending::new(ExecutionEvent::from(
            TaskTransitionEvent::from(retried.event),
        ))?],
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(new_id)
}

/// Where a new execution of `old`'s item goes: the status of its work plan
/// execution, whether its enclosing group or plan is open, whether a later
/// execution already retries it, and the next execution number.
struct RetryPlace {
    status: ExecutionStatus,
    enclosing: Enclosing,
    attempt: Attempt,
    number: i32,
}

/// Reads in `tx` where a new execution of `old`'s item goes.
async fn retry_place(
    tx: &mut PgConnection,
    execution_id: Uuid,
    old: &TaskExecution,
    key: Option<&SubjectKey>,
) -> Result<RetryPlace, ExecutorError> {
    let work_plan = execution::work_plan(tx, execution_id, key).await?;
    let items = execution::items(tx, execution_id, key).await?;
    let heads: Vec<_> = items.iter().map(|item| item_parts(&item.record)).collect();
    let enclosing = if let Some(parent) = &old.parent {
        let state = heads
            .iter()
            .find(|head| head.0 == parent)
            .map(|head| head.3)
            .ok_or(ExecutionError::Inconsistent)?;
        open_or_ended(state)?
    } else {
        let plans = execution::plans(tx, execution_id).await?;
        let plan = plans
            .iter()
            .find(|plan| plan.record.uid == old.plan_execution)
            .ok_or(ExecutionError::Inconsistent)?;
        if matches!(
            plan.record.status,
            ExecutionStatus::Planned | ExecutionStatus::Active | ExecutionStatus::Suspended
        ) {
            Enclosing::Open
        } else {
            Enclosing::Ended
        }
    };
    let attempt = if heads.iter().any(|head| head.4 == Some(&old.uid)) {
        Attempt::Retried
    } else {
        Attempt::Latest
    };
    let number = heads
        .iter()
        .filter(|head| head.1 == &old.plan_execution && head.2 == old.item_id)
        .map(|head| head.5)
        .max()
        .unwrap_or(old.execution_number)
        .checked_add(1)
        .ok_or(ExecutionError::Inconsistent)?;
    Ok(RetryPlace {
        status: work_plan.record.status,
        enclosing,
        attempt,
        number,
    })
}

/// Creates again in `tx` the item of `task`, which a person marked
/// `entered_in_error`, when the item is required and its group is open,
/// and returns the new execution (PROC 2.0.0 draft, "Entered in error").
///
/// # Errors
///
/// Returns an [`ExecutorError`] when the records cannot be read or
/// written, or the definition does not hold the item.
pub(crate) async fn recreate_in_error(
    unit: &mut Unit<'_>,
    execution_id: Uuid,
    task: &TaskExecution,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<TaskExecution>, ExecutorError> {
    let state = unit.state(execution_id, recording.subject).await?;
    let item =
        phase::plan_item(&state.definition, &task.item_id).ok_or(ExecutorError::NotInDefinition)?;
    if state
        .tasks()
        .any(|(other, _)| other.retry_of.as_ref() == Some(&task.uid))
    {
        return Ok(None);
    }
    let enclosing = match &task.parent {
        Some(parent) => {
            let (group, _) = state.group(parent).ok_or(ExecutionError::Inconsistent)?;
            open_or_ended(&group.state)?
        }
        None => {
            let plan = state
                .plans
                .iter()
                .find(|plan| plan.record.uid == task.plan_execution)
                .ok_or(ExecutionError::Inconsistent)?;
            if matches!(
                plan.record.status,
                ExecutionStatus::Planned | ExecutionStatus::Active | ExecutionStatus::Suspended
            ) {
                Enclosing::Open
            } else {
                Enclosing::Ended
            }
        }
    };
    let number = state
        .tasks()
        .filter(|(other, _)| {
            other.plan_execution == task.plan_execution && other.item_id == task.item_id
        })
        .map(|(other, _)| other.execution_number)
        .max()
        .unwrap_or(task.execution_number)
        .checked_add(1)
        .ok_or(ExecutionError::Inconsistent)?;
    let at = Iso8601DateTime {
        value: now.timestamp().to_string(),
    };
    let Some(made) = execution_ops::recreate(&execution_ops::Recreate {
        old: task,
        execution: &state.work_plan.record.status,
        required: ferrotask_engine::advance::necessity(item),
        enclosing,
        number,
        uid: random_id().map_err(ExecutorError::Mint)?.into(),
        at: &at,
    })?
    else {
        return Ok(None);
    };
    let record = ItemExecution::from(made.execution.clone());
    unit.write(
        execution_id,
        &Change {
            items: vec![Write::New(&record)],
            ..Change::default()
        },
        vec![Pending::new(ExecutionEvent::from(
            TaskTransitionEvent::from(made.event),
        ))?],
        recording,
    )
    .await?;
    Ok(Some(made.execution))
}

/// The uid, plan execution, item id, state, `retry_of` and number of an
/// item execution.
type ItemParts<'a> = (
    &'a HierObjectId,
    &'a HierObjectId,
    &'a str,
    &'a TaskState,
    Option<&'a HierObjectId>,
    i32,
);

fn item_parts(item: &ItemExecution) -> ItemParts<'_> {
    match item {
        ItemExecution::GroupExecution(group) => (
            &group.uid,
            &group.plan_execution,
            &group.item_id,
            &group.state,
            group.retry_of.as_ref(),
            group.execution_number,
        ),
        ItemExecution::TaskExecution(task) => (
            &task.uid,
            &task.plan_execution,
            &task.item_id,
            &task.state,
            task.retry_of.as_ref(),
            task.execution_number,
        ),
    }
}

fn open_or_ended(state: &TaskState) -> Result<Enclosing, ExecutorError> {
    Ok(
        if lifecycle::outcome(state)
            .map_err(ExecutorError::State)?
            .is_terminal()
        {
            Enclosing::Ended
        } else {
            Enclosing::Open
        },
    )
}

/// How the end of an execution reads an open task's work: who does it and
/// whether it commits to an EHR, from the task's definition.
pub type Classify<'a> = &'a (dyn Fn(&TaskExecution) -> (Work, Commits) + Sync);

/// The records an end changes, read for [`end`] and [`replace`].
pub(crate) struct EndRead {
    pub(crate) work_plan: execution::Stored<WorkPlanExecution>,
    pub(crate) plans: Vec<execution::Stored<TaskPlanExecution>>,
    pub(crate) tasks: Tasks,
    pub(crate) groups: Vec<(GroupExecution, i64)>,
}

pub(crate) async fn read_for_end(
    tx: &mut PgConnection,
    execution_id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<EndRead, ExecutorError> {
    let work_plan = execution::work_plan(tx, execution_id, key).await?;
    let plans = execution::plans(tx, execution_id).await?;
    let mut tasks = Vec::new();
    let mut groups = Vec::new();
    for stored in execution::items(tx, execution_id, key).await? {
        match stored.record {
            ItemExecution::TaskExecution(task) => tasks.push((*task, stored.row_version)),
            ItemExecution::GroupExecution(group) => groups.push((*group, stored.row_version)),
        }
    }
    Ok(EndRead {
        work_plan,
        plans,
        tasks,
        groups,
    })
}

/// The change an engine end makes, with each record under the row version
/// it was read at.
fn end_change<'a>(read: &'a EndRead, ended: &'a Ended, tasks: &'a [ItemExecution]) -> Change<'a> {
    let plans = ended
        .plans
        .iter()
        .filter_map(|plan| {
            read.plans
                .iter()
                .find(|stored| stored.record.uid == plan.uid)
                .map(|stored| Write::Changed {
                    record: plan,
                    row_version: stored.row_version,
                })
        })
        .collect();
    let items = tasks
        .iter()
        .filter_map(|task| {
            let (uid, ..) = item_parts(task);
            read.tasks
                .iter()
                .find(|(stored, _)| &stored.uid == uid)
                .map(|(_, row_version)| Write::Changed {
                    record: task,
                    row_version: *row_version,
                })
        })
        .collect();
    Change {
        work_plan: Some((&ended.execution, read.work_plan.row_version)),
        plans,
        items,
        values: Vec::new(),
    }
}

/// The open tasks of `read`, classified for an end.
pub(crate) fn open_tasks<'a>(
    read: &'a EndRead,
    classify: Classify<'_>,
) -> Result<Vec<OpenTask<'a>>, ExecutorError> {
    let mut open = Vec::new();
    for (task, _) in &read.tasks {
        if matches!(open_or_ended(&task.state)?, Enclosing::Open) {
            let (work, commits) = classify(task);
            open.push(OpenTask {
                execution: task,
                work,
                commits,
            });
        }
    }
    Ok(open)
}

/// Leaves every live scope of `execution_id` that no other encloses, with
/// what it holds, at history sequence `seq`.
pub(crate) async fn leave_scopes(
    tx: &mut PgConnection,
    execution_id: Uuid,
    seq: i64,
) -> Result<(), ExecutorError> {
    for row in scope::scopes(tx, execution_id).await? {
        if row.left_at_seq.is_none() && row.enclosing.is_none() {
            scope::leave(tx, row.id, row.row_version, seq).await?;
        }
    }
    Ok(())
}

/// Ends the running execution `execution_id` by `cancel_execution` or
/// `abandon_execution` (PROC 2.0.0 draft, "Ending an execution").
///
/// The execution and its open plans take `cancelled` or `abandoned`, each
/// open task ends as the draft gives (a person's started task under a
/// `HOLD`), and every open scope of the execution is left with the timers
/// and subscriptions armed in it.
///
/// # Errors
///
/// Returns [`ExecutorError::NotAnEnd`] for `replace_execution`, which
/// [`replace`] runs, [`ExecutorError::End`] for an execution that has
/// ended, and another [`ExecutorError`] when a read or write fails.
pub async fn end(
    pool: &PgPool,
    execution_id: Uuid,
    ending: &Ending,
    classify: Classify<'_>,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    if matches!(ending, Ending::Replace(_)) {
        return Err(ExecutorError::NotAnEnd);
    }
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let read = read_for_end(&mut tx, execution_id, key).await?;
    let open = open_tasks(&read, classify)?;
    let mut mint = minter()?;
    let ended = execution_ops::end(
        &read.work_plan.record,
        &read
            .plans
            .iter()
            .map(|plan| plan.record.clone())
            .collect::<Vec<_>>(),
        &open,
        ending,
        &act,
        &mut mint,
    )?;
    let tasks: Vec<ItemExecution> = ended
        .tasks
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .collect();
    for hold in &ended.holds {
        crate::moves::insert_hold(&mut tx, execution_id, hold)
            .await
            .map_err(|error| ExecutionError::Hold(Box::new(error)))?;
    }
    let head = execution::write(
        &mut tx,
        execution_id,
        &end_change(&read, &ended, &tasks),
        pending(ended.events.clone())?,
        recording,
    )
    .await?;
    leave_scopes(&mut tx, execution_id, head.seq).await?;
    tx.commit().await?;
    Ok(head)
}

/// A `replace_execution` of a running execution by one of a newer version
/// of its definition.
#[derive(Debug, Clone)]
pub struct Replacing<'a> {
    /// The running execution.
    pub execution: Uuid,
    /// The newer definition version.
    pub definition: &'a DefinitionId,
    /// Its content hash.
    pub artefact: &'a [u8; 32],
    /// Whether it is loaded in `published` or `release_candidate`.
    pub loaded: Loaded,
    /// Whether it is of the old definition's concept.
    pub concept: Concept,
    /// The definition versions it resolved.
    pub manifest: Option<Vec<DefinitionId>>,
    /// The decision module versions it resolved.
    pub modules: Option<Vec<ModuleId>>,
    /// Who replaces it, when and why.
    pub act: Act<'a>,
}

/// Replaces a running execution with a new one for a newer version of its
/// definition (PROC 2.0.0 draft, "Running executions and new definition
/// versions"; rule E16), and returns the new execution's id.
///
/// The old execution ends abandoned as [`end`] ends it, naming the new one
/// in `replaced_by`, and every open scope of it is left. The new one is
/// created `planned` for the same subject, naming the old one in
/// `replaces`; each history names the other. A definition the store holds
/// is loaded; [`crate::execution::replace`] refuses one that is no newer
/// version of the old one's.
///
/// # Errors
///
/// Returns [`ExecutorError::Replace`] for a replacement the draft refuses,
/// and another [`ExecutorError`] when a read or write fails, among them
/// an artefact that is not approved or is no newer version.
pub async fn replace(
    pool: &PgPool,
    replacing: Replacing<'_>,
    classify: Classify<'_>,
    recording: Recording<'_>,
) -> Result<Uuid, ExecutorError> {
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let read = read_for_end(&mut tx, replacing.execution, key).await?;
    let open = open_tasks(&read, classify)?;
    let new_id = random_id().map_err(ExecutorError::Mint)?;
    let plans: Vec<TaskPlanExecution> = read.plans.iter().map(|plan| plan.record.clone()).collect();
    let mut mint = minter()?;
    let replaced = execution_ops::replace(
        &ExecutionReplace {
            old: &read.work_plan.record,
            plans: &plans,
            tasks: &open,
            definition: replacing.definition,
            loaded: replacing.loaded,
            concept: replacing.concept,
            manifest: replacing.manifest,
            modules: replacing.modules,
            uid: new_id.into(),
            history_head: new_id.into(),
            act: replacing.act,
        },
        &mut mint,
    )?;
    let tasks: Vec<ItemExecution> = replaced
        .old
        .tasks
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .collect();
    let head = execution::replace(
        &mut tx,
        Replacement {
            artefact: replacing.artefact,
            old: end_change(&read, &replaced.old, &tasks),
            holds: &replaced.old.holds,
            old_events: pending(replaced.old.events.clone())?,
            new: &replaced.new,
            new_events: vec![Pending::new(ExecutionEvent::from(
                ExecutionStatusEvent::from(replaced.created),
            ))?],
        },
        recording,
    )
    .await?;
    leave_scopes(&mut tx, replacing.execution, head.seq).await?;
    tx.commit().await?;
    Ok(new_id)
}

/// A task execution as a `transition` reads it: its work plan execution,
/// its row version and the EHR its entries belong to.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskRead {
    /// The work plan execution's id.
    pub execution_id: Uuid,
    /// The work plan execution.
    pub work_plan: WorkPlanExecution,
    /// The task execution.
    pub task: TaskExecution,
    /// Its row version.
    pub row_version: i64,
    /// The EHR every entry it commits belongs to
    /// ([`ferrotask_engine::patient::home`]); `None` for a task of a group
    /// subject with no patient focus.
    pub home: Option<HierObjectId>,
}

/// Reads the task execution `task` with what a `transition` needs to place
/// and commit its entries.
///
/// # Errors
///
/// Returns [`ExecutorError::NotATask`] for an item execution that is no
/// task, and [`ExecutorError::Execution`] when it does not exist or a read
/// fails.
pub async fn read_task(
    pool: &PgPool,
    task: Uuid,
    key: Option<&SubjectKey>,
) -> Result<TaskRead, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, task, key).await?;
    let ItemExecution::TaskExecution(record) = stored.record else {
        return Err(ExecutorError::NotATask);
    };
    let work_plan = execution::work_plan(&mut tx, stored.execution_id, key).await?;
    let groups = groups_of(&mut tx, stored.execution_id, key).await?;
    tx.commit().await?;
    let home = patient::home(&work_plan.record, &record, &groups).cloned();
    Ok(TaskRead {
        execution_id: stored.execution_id,
        work_plan: work_plan.record,
        task: *record,
        row_version: stored.row_version,
        home,
    })
}

/// The group executions of `execution_id`.
async fn groups_of(
    tx: &mut PgConnection,
    execution_id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Vec<GroupExecution>, ExecutorError> {
    Ok(execution::items(tx, execution_id, key)
        .await?
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) => Some(*group),
            ItemExecution::TaskExecution(_) => None,
        })
        .collect())
}

/// A `transition` of one task execution by its caller (PROC 2.0.0 draft,
/// "Task operations").
#[derive(Debug, Clone)]
pub struct Transitioning<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The row version the caller read it at (`If-Match`).
    pub expected: i64,
    /// The verb.
    pub verb: &'a TaskTransition,
    /// The definition the execution runs.
    pub definition: &'a WorkPlan,
    /// The task definitions its tasks refine by `definition_ref`.
    pub task_definitions: &'a [TaskDefinition],
    /// The entries committed with the move, each placed in the task's
    /// patient's EHR by [`ferrotask_engine::patient::place`].
    pub entries: Vec<LocatableRef>,
    /// The caller's rights on the task.
    pub rights: Rights,
    /// The caller's comment.
    pub comment: Option<String>,
    /// Who moves it, when and with what coded reason.
    pub act: Act<'a>,
}

/// Applies a caller's `transition` to a task execution in one transaction.
///
/// The task as it becomes and its `TASK_TRANSITION_EVENT` are stored under
/// the row version the caller read (`docs/architecture.md` section 8.2).
/// A move that ends a task with an open `HOLD` releases the hold in the
/// same transaction, and its outcome is not applied (PROC 2.0.0 draft,
/// `HOLD`: "The performer ends the task first, by any transition"). A halt
/// holds no performer's move (section 25.10). The engine's moves after it
/// run in the same transaction, and a reach they make resolves its focus
/// and parallel instances through `cdr`, the port acting for FerroTASK's
/// service identity (section 9.4).
///
/// # Errors
///
/// Returns [`ExecutorError::Conflict`] when the row version is not
/// `expected` or a concurrent change commits first,
/// [`ExecutorError::NotATask`] for an item execution that is no task,
/// [`ExecutorError::NotInDefinition`] for a task whose item the definition
/// does not hold, [`ExecutorError::Transition`] for a move the draft
/// refuses, [`ExecutorError::Reach`] for a focus or parallel instances of
/// a reach after the move that `cdr` cannot resolve, and another
/// [`ExecutorError`] when a read or write fails; nothing is then stored.
pub async fn transition<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    transitioning: Transitioning<'_>,
    recording: Recording<'_>,
) -> Result<Applied, ExecutorError> {
    let mut tx = pool.begin().await?;
    let applied = transition_in(&mut Unit::new(&mut tx), cdr, transitioning, recording).await?;
    tx.commit().await?;
    Ok(applied)
}

/// Runs [`transition`] inside the caller's transaction `tx`, which the
/// caller commits; it begins and commits nothing.
///
/// # Errors
///
/// As [`transition`]; the caller rolls `tx` back on an error.
pub async fn transition_in<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    transitioning: Transitioning<'_>,
    recording: Recording<'_>,
) -> Result<Applied, ExecutorError> {
    let expected = transitioning.expected;
    let stored = execution::item(tx, transitioning.task, recording.subject).await?;
    if stored.row_version != expected {
        return Err(ExecutorError::Conflict { expected });
    }
    let ItemExecution::TaskExecution(task) = &stored.record else {
        return Err(ExecutorError::NotATask);
    };
    let work = perform::work_of(
        transitioning.definition,
        transitioning.task_definitions,
        &task.item_id,
    )
    .ok_or(ExecutorError::NotInDefinition)?;
    let now = instant(transitioning.act.at)?;
    let moved = perform::transition(&perform::Transition {
        task,
        work: &work,
        verb: transitioning.verb,
        entries: transitioning.entries,
        rights: transitioning.rights,
        act: transitioning.act,
        comment: transitioning.comment,
        now: &now,
    })?;
    let moved_task = moved.task.clone();
    let record = ItemExecution::from(moved.task);
    let head = match tx
        .write(
            stored.execution_id,
            &Change {
                items: vec![Write::Changed {
                    record: &record,
                    row_version: expected,
                }],
                ..Change::default()
            },
            vec![moved.event],
            recording,
        )
        .await
    {
        Ok(head) => head,
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => {
            return Err(ExecutorError::Conflict { expected });
        }
        Err(error) => return Err(error),
    };
    let head = after_move(
        tx,
        cdr,
        &Moved {
            execution_id: stored.execution_id,
            task: &moved_task,
            now: &now,
        },
        recording,
    )
    .await?
    .unwrap_or(head);
    Ok(Applied {
        row_version: expected.saturating_add(1),
        head,
    })
}

/// A task execution as one move left it, written in the caller's
/// transaction.
#[derive(Debug, Clone, Copy)]
pub struct Moved<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The task as the move left it.
    pub task: &'a TaskExecution,
    /// The move's instant.
    pub now: &'a jiff::ZonedDateTime,
}

/// The step every task move runs after its write, a performer's and the
/// engine's alike, in the move's transaction, and returns the history head
/// its events made, if any.
///
/// A move that ends the task releases its open `HOLD` (PROC 2.0.0 draft,
/// `HOLD`). A reach the step makes resolves its focus and parallel
/// instances through `cdr`, the port acting for FerroTASK's service
/// identity; the CDR is asked inside the move's transaction, so the move
/// and what it reaches commit together or not at all.
///
/// # Errors
///
/// Returns [`ExecutorError::Reach`] for a focus or parallel instances
/// `cdr` cannot resolve, and another [`ExecutorError`] when a read or
/// write fails.
pub async fn after_move<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    moved: &Moved<'_>,
    recording: Recording<'_>,
) -> Result<Option<Head>, ExecutorError> {
    let mut head = None;
    let mut queue = vec![moved.task.clone()];
    let mut steps = 0_usize;
    while let Some(task) = queue.pop() {
        steps = steps.saturating_add(1);
        if steps > MOVES_PER_STEP {
            return Err(ExecutorError::Unsettled);
        }
        let ended = lifecycle::outcome(&task.state)
            .map_err(ExecutorError::State)?
            .is_terminal();
        if ended
            && let Some(released) =
                release_hold(tx, moved.execution_id, &task, moved.now, recording).await?
        {
            head = Some(released);
        }
        if task.state == TaskState::EnteredInError {
            Box::pin(recreate_in_error(
                tx,
                moved.execution_id,
                &task,
                moved.now,
                recording,
            ))
            .await?;
        }
        queue.extend(
            crate::timing::after(tx, cdr, moved.execution_id, &task, moved.now, recording).await?,
        );
        queue.extend(
            crate::advance::after(
                tx,
                cdr,
                moved.execution_id,
                Place {
                    plan_execution: &task.plan_execution,
                    parent: task.parent.as_ref(),
                },
                moved.now,
                recording,
            )
            .await?,
        );
        queue.extend(
            Box::pin(crate::choice::settle_open(
                tx,
                cdr,
                moved.execution_id,
                moved.now,
                recording,
            ))
            .await?,
        );
    }
    Ok(crate::history::last(tx, moved.execution_id)
        .await
        .map_err(ExecutionError::from)?
        .or(head))
}

/// The most task moves one step may lead to before it is refused as one
/// that does not come to rest.
const MOVES_PER_STEP: usize = 4096;

/// Runs [`after_move`] for each of `moved`, the tasks an engine step moved
/// in `tx`, and returns how many tasks moved in all.
///
/// # Errors
///
/// As [`after_move`].
pub(crate) async fn after_moves<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: Vec<TaskExecution>,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let count = moved.len();
    for task in &moved {
        after_move(
            tx,
            cdr,
            &Moved {
                execution_id,
                task,
                now,
            },
            recording,
        )
        .await?;
    }
    Ok(count)
}

/// Releases the open hold on `task`, if any, with its `hold_released`
/// event, and returns the history head that event made.
pub(crate) async fn release_hold(
    tx: &mut PgConnection,
    execution_id: Uuid,
    task: &TaskExecution,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<Head>, ExecutorError> {
    let hold_id: Option<String> = sqlx::query_scalar(
        "SELECT hold_id FROM hold WHERE execution_id = $1 AND task_execution = $2 \
         AND hold_state = 'open' FOR UPDATE",
    )
    .bind(execution_id)
    .bind(task.uid.value())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(hold_id) = hold_id else {
        return Ok(None);
    };
    let hold = store_moves::hold(tx, &hold_id)
        .await
        .map_err(|error| ExecutorError::Hold(Box::new(error)))?
        .ok_or(ExecutionError::Inconsistent)?;
    let released = engine_hold::release(&hold.record, Stamp { sequence: 0, now })
        .map_err(|_refused| ExecutionError::Inconsistent)?;
    let head = store_moves::end_hold(
        tx,
        &released.hold,
        hold.row_version,
        recording,
        vec![Pending::new(released.event)?],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(Some(head))
}
