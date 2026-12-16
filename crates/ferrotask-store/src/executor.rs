// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executor of a PROC 2.0.0 work plan execution's phases, each one
//! transaction over the stored records.
//!
//! [`create`], [`update`], [`activate`] and [`terminate`] run the draft's "Phases"
//! through [`ferrotask_engine::phase`], [`addition::add_discretionary`] runs
//! `add_discretionary_item` through [`ferrotask_engine::group::discretionary`]
//! (`docs/architecture.md` section 7.2), and [`task::transition`] runs the task
//! operation `transition` through [`ferrotask_engine::perform`] (section
//! 8.2). Each reads what the engine needs,
//! the halts in force among it, hands it to the pure engine function, and
//! stores the records it returns with their events through
//! [`crate::execution`], so a change and its history commit together. No
//! specification governs the transaction boundaries: our own design.

pub mod addition;
pub mod ending;
pub mod task;

use ferrotask_engine::arm::{self, ArmError, Timeline};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::condition::outcome;
use ferrotask_engine::execution::{Act, EndError, OpenTask, ReplaceError, RetryError, Work};
use ferrotask_engine::focus;
use ferrotask_engine::group::discretionary::AdditionRefusal;
use ferrotask_engine::halt::Halts as EngineHalts;
use ferrotask_engine::history::{EventRefusal, Pending};
use ferrotask_engine::lifecycle::{self, Commits, Enclosing};
use ferrotask_engine::perform::TransitionRefusal;
use ferrotask_engine::phase::termination::HandOffs;
use ferrotask_engine::phase::{
    self, Activate, ActivateError, Create, CreateError, OriginError, Reached, Supplied, Update,
    UpdateError,
};
use ferrotask_engine::repeat::instances;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::appointment::Booked;
use crate::deployment::Deployed;
use crate::execution::{self, Change, ExecutionError, Write};
use crate::halt::{self, HaltError};
use crate::history::{self, Head};
use crate::moves::MoveError;
use crate::scope::{self, ScopeError};
use crate::seal::{IdSource, SealError};
use crate::timer::TimerError;
use crate::transition::Recording;
use crate::unit::{State, Unit};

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
    /// `replace_execution` was asked of [`ending::end`], which [`ending::replace`] runs.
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
    /// A task's priority expression cannot be evaluated.
    #[error("a priority expression was not evaluated")]
    Priority(#[source] Box<ferrotask_engine::priority::PriorityError>),
    /// The grant on a work plan definition could not be read.
    #[error("the grant on the work plan definition was not read")]
    Grant(#[source] Box<crate::artefact::ArtefactError>),
    /// The `automation` setting could not be read.
    #[error("the automation setting was not read")]
    Setting(#[source] Box<crate::settings::SettingsError>),
    /// The `automation` setting's value does not read.
    #[error("the automation setting's value does not read")]
    SettingValue(#[source] serde_json::Error),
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

/// Returns the content hash of a definition version, given in hexadecimal.
fn content_hash(hex_hash: &str) -> Result<[u8; 32], ExecutorError> {
    hex::decode(hex_hash)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or(ExecutorError::ContentHash)
}

/// Runs `create_execution` for one subject and stores the new execution
/// through the deployment `deployed`, its first events and its parameter
/// values, unless a halt in force halts the definition.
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
    deployed: &Deployed,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let head = create_in(&mut tx, create, deployed, recording).await?;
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
    deployed: &Deployed,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let artefact = content_hash(create.content_hash)?;
    let halts = halts(&mut *tx).await?;
    let created = phase::create(create, &halts)?;
    let execution_id = execution::uuid(&created.execution.uid)?;
    let mut events = created.events.into_iter();
    let first: Vec<Pending> = events.by_ref().take(1).collect();
    let mut head = execution::create(
        tx,
        &artefact,
        &created.execution,
        first,
        deployed,
        recording,
    )
    .await?;
    let values = created.values;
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
    let head = execution::write(
        &mut tx,
        updating.execution,
        &Change {
            work_plan: Some((&updated.execution, stored.row_version)),
            values: updated.values.iter().collect(),
            ..Change::default()
        },
        updated.events,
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
) -> Result<i64, ExecutorError> {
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
    let task_definitions = crate::timing::task_definitions(&mut tx, &[definition]).await?;
    let booked = Booked::read(&mut tx, execution_id, definition, recording.subject).await?;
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
    focus::stamp(&mut activated.events, &activated.reached)
        .map_err(|error| ExecutorError::Reach(Box::new(error)))?;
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
        &booked,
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
    let back = history::from_end(&events, |event| {
        history::moves_status_of(event, execution_id)
    })?;
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let status = unit
        .write(execution_id, &change, events, recording)
        .await?
        .seq
        .saturating_sub(back);
    let key = recording.subject;
    crate::watch::arm_reach(&mut unit, execution_id, definition, &armed, &items, key).await?;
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
    task::after_moves(&mut unit, cdr, execution_id, enabled, &now, recording).await?;
    tx.commit().await?;
    Ok(status)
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
        .map(|timestamp| timestamp.to_zoned_datetime(jiff::tz::TimeZone::UTC))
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
    let Some(status) = phase::termination::terminal_status(&stored.record, &plans, hand_offs)
    else {
        return Ok(None);
    };
    let (ended, event) = phase::termination::terminate(&stored.record, status.clone(), at)?;
    execution::write(
        &mut tx,
        execution_id,
        &Change {
            work_plan: Some((&ended, stored.row_version)),
            ..Change::default()
        },
        vec![event],
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(status))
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

pub(crate) fn item_parts(item: &ItemExecution) -> ItemParts<'_> {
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

pub(crate) fn open_or_ended(state: &TaskState) -> Result<Enclosing, ExecutorError> {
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

/// The open tasks of `read`, classified for an end.
pub(crate) fn open_tasks<'a>(
    state: &'a State,
    classify: Classify<'_>,
) -> Result<Vec<OpenTask<'a>>, ExecutorError> {
    let mut open = Vec::new();
    for (task, _) in state.tasks() {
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
