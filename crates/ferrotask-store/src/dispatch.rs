// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The dispatches FerroTASK made and the callbacks that answer them
//! (PROC 2.0.0 draft, `DISPATCH_TASK`, `CALLBACK_NOTIFICATION` and rule
//! E11; `docs/architecture.md` section 7.6).
//!
//! [`prepare`] reads a dispatch task with what its dispatch needs: the task
//! resolved with its task definition and the system operation or
//! organisation its dispatch goes to. [`sent`] records a dispatch the
//! engine made: the task's move, its correlation id, the `DISPATCH_EVENT`s
//! and the `dispatch` row naming the sender a callback must come from, in
//! one transaction. [`open`] finds the open dispatch a correlation id
//! names, and [`callback`] applies a callback to it: the callback's
//! `DISPATCH_EVENT`, the move its outcome makes and the entries it reports,
//! under the row version the caller read the task at. A dispatch closes
//! when its task ends, by any move, so a later callback
//! for it names no open dispatch. No specification governs the table: our
//! own design.

use ferrotask_engine::automation::load::Organisation;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::condition::armed::start_origin;
use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::dispatch::arguments::{self, ArgumentError, Arguments};
use ferrotask_engine::dispatch::exchange::{self, CallbackError, Dispatched, Dispatches};
use ferrotask_engine::dispatch::outputs::{self, OutputError};
use ferrotask_engine::dispatch::record::{self, Recorded};
use ferrotask_engine::dispatch::resolve::{self, ResolveError};
use ferrotask_engine::dispatch::{CorrelationId, Dispatchable, Target, Values};
use ferrotask_engine::history::{Attribution, EventRefusal, Header};
use ferrotask_engine::moves::proposal::Decided;
use ferrotask_engine::patient::{self, Placement};
use ferrotask_engine::system_call::Parameter;
use ferrotask_engine::{perform, phase};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::template_id::TemplateId;
use openehr_proc::draft::proc_2_0::definition::dispatch_task::DispatchTask;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::commit::{CommitPointError, NewPoint};
use crate::execution::{self, Change, ExecutionError, Stored, Write};
use crate::executor::task::Moved;
use crate::executor::{self, ExecutorError};
use crate::seal::SubjectKey;
use crate::transition::{Applied, Recording};
use crate::unit::Unit;

/// Who a dispatch went to, and so the one sender whose callbacks it
/// accepts (section 7.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    /// An operation of a configured system, for a `SYSTEM_REQUEST_TASK`.
    Operation {
        /// `SYSTEM_CALL.service`.
        service: String,
        /// `SYSTEM_CALL.operation`.
        operation: String,
    },
    /// An organisation's endpoint, for an `EXTERNAL_REQUEST_TASK`.
    Organisation(Organisation),
}

/// A dispatch still waiting for its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDispatch {
    /// The correlation id it was sent with.
    pub correlation_id: Uuid,
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The task execution that dispatched.
    pub task_execution: Uuid,
    /// Who it went to.
    pub sender: Sender,
}

/// A dispatch step the store refused or could not take; its transaction
/// commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DispatchError {
    /// No open dispatch has the correlation id: one FerroTASK never issued,
    /// or one whose task has ended.
    #[error("no open dispatch has the correlation id")]
    NoOpenDispatch,
    /// The item execution is no dispatch task.
    #[error("the task execution is no dispatch task")]
    NotADispatch,
    /// A hand-off reaches no external sender.
    #[error("a hand-off is dispatched to no external system")]
    NoSender,
    /// The task changed since the caller read it.
    #[error("the task execution changed under the dispatch step")]
    Conflict {
        /// The row version the caller read.
        expected: i64,
    },
    /// The task breaks an invariant of the dispatch task it executes.
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    /// The system call's `input_map` does not evaluate.
    #[error(transparent)]
    Arguments(#[from] ArgumentError),
    /// The engine refused the callback.
    #[error(transparent)]
    Callback(#[from] CallbackError),
    /// The callback reports outputs, and its task makes no system call.
    #[error("only a system call's callback reports outputs")]
    OutputsNoCall,
    /// The reported outputs do not bind.
    #[error(transparent)]
    Outputs(Box<OutputError>),
    /// The callback carries an output, and its outcome does not finish the
    /// task.
    #[error("an output comes only with the callback that finishes the task")]
    OutputUnfinished,
    /// The output's commit point was not written.
    #[error(transparent)]
    Point(#[from] CommitPointError),
    /// The history model refused an event.
    #[error(transparent)]
    Event(#[from] EventRefusal),
    /// The step after the move was refused.
    #[error(transparent)]
    Executor(#[from] ExecutorError),
    /// The confirmed proposal was not written: decided since it was read,
    /// or the write failed.
    #[error("the confirmed proposal was not written")]
    Proposal(#[source] Box<crate::moves::MoveError>),
    /// A record could not be read or written.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    /// A statement failed.
    #[error("a dispatch statement failed")]
    Store(#[from] sqlx::Error),
}

impl From<OutputError> for DispatchError {
    fn from(error: OutputError) -> Self {
        Self::Outputs(Box::new(error))
    }
}

/// A dispatch task as its dispatch reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The task execution.
    pub task: TaskExecution,
    /// Its row version.
    pub row_version: i64,
    /// The task resolved with its task definition.
    pub dispatchable: Dispatchable,
    /// Who its dispatch goes to.
    pub sender: Sender,
    /// The EHR its entries belong to ([`ferrotask_engine::patient::home`]).
    pub home: Option<HierObjectId>,
    /// The template its entries are built from, when it commits to an EHR.
    pub template: Option<TemplateId>,
    /// The content hash of the definition version the execution runs.
    pub artefact_hash: [u8; 32],
}

/// Reads the dispatch task `task` with what its dispatch needs.
///
/// # Errors
///
/// Returns [`DispatchError::NotADispatch`] for an item execution that is no
/// dispatch task, [`DispatchError::NoSender`] for a hand-off and an
/// external request that names no organisation, [`DispatchError::Resolve`]
/// for a task that breaks an invariant, and another [`DispatchError`] when
/// a read fails.
pub async fn prepare(
    pool: &PgPool,
    task: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Prepared, DispatchError> {
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, task, key).await?;
    let ItemExecution::TaskExecution(record) = stored.record else {
        return Err(DispatchError::NotADispatch);
    };
    let read = resolved(&mut Unit::new(&mut tx), stored.execution_id, &record, key).await?;
    let artefact: Vec<u8> =
        sqlx::query_scalar("SELECT artefact_hash FROM work_plan_execution WHERE execution_id = $1")
            .bind(stored.execution_id)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    let sender = sender(&read.dispatchable)?;
    Ok(Prepared {
        execution_id: stored.execution_id,
        task: *record,
        row_version: stored.row_version,
        dispatchable: read.dispatchable,
        sender,
        home: read.home,
        template: read.template,
        artefact_hash: artefact
            .try_into()
            .map_err(|_length| ExecutionError::Inconsistent)?,
    })
}

/// What a system call the engine makes by itself sends and what it rests
/// on.
#[derive(Debug, Clone, PartialEq)]
pub struct CallInputs {
    /// The evaluated `input_map`; none for an external request.
    pub arguments: Arguments,
    /// Whether the arguments or what can start the task read patient data,
    /// the start read unevaluated (`docs/architecture.md` section 10.1).
    pub origin: Origin,
}

/// Evaluates the `input_map` of `prepared`'s system call over the context
/// values its task reads, and classifies what it rests on.
///
/// # Errors
///
/// Returns [`DispatchError::Arguments`] for an `input_map` that does not
/// evaluate, and another [`DispatchError`] when a read fails.
pub async fn call_inputs(
    pool: &PgPool,
    prepared: &Prepared,
    key: Option<&SubjectKey>,
) -> Result<CallInputs, DispatchError> {
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(prepared.execution_id, key).await?;
    let item = phase::plan_item(&state.definition, &prepared.task.item_id)
        .ok_or(ExecutorError::NotInDefinition)?;
    let origin = start_origin(&state.definition, phase::start_of(item));
    let arguments = match prepared.dispatchable.target() {
        Target::SystemRequest { call, .. } => {
            let stored = execution::values(&mut unit, prepared.execution_id, key).await?;
            let values = crate::timing::read_by(&state, prepared.task.parent.as_ref(), &stored);
            arguments::evaluate(
                &state.definition,
                call.input_map.as_deref().unwrap_or_default(),
                &values,
            )?
        }
        Target::ExternalRequest { .. } | Target::HandOff { .. } => Arguments::default(),
    };
    tx.commit().await?;
    Ok(CallInputs {
        origin: origin.max(arguments.origin()),
        arguments,
    })
}

/// Who `dispatchable`'s dispatch goes to.
fn sender(dispatchable: &Dispatchable) -> Result<Sender, DispatchError> {
    addressee(dispatchable.target())
}

/// Who a dispatch of `target` goes to: the configured system's operation of
/// a `SYSTEM_REQUEST_TASK`, or the recipient organisation of an
/// `EXTERNAL_REQUEST_TASK`.
///
/// # Errors
///
/// Returns [`DispatchError::NoSender`] for a hand-off and for an external
/// request that names no organisation.
pub fn addressee(target: &Target) -> Result<Sender, DispatchError> {
    match target {
        Target::SystemRequest { call, .. } => Ok(Sender::Operation {
            service: ferrotask_engine::system_call::service(call).to_owned(),
            operation: call.operation.clone(),
        }),
        Target::ExternalRequest { recipient, .. } => recipient
            .as_ref()
            .and_then(|recipient| recipient.organisation.as_deref())
            .map(|organisation| Sender::Organisation(Organisation::of(organisation)))
            .ok_or(DispatchError::NoSender),
        Target::HandOff { .. } => Err(DispatchError::NoSender),
    }
}

/// A dispatch task resolved in its execution.
struct Resolved {
    dispatchable: Dispatchable,
    home: Option<HierObjectId>,
    template: Option<TemplateId>,
}

/// Resolves the dispatch task `task` of `execution_id` with its task
/// definition, in `tx`.
async fn resolved(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    task: &TaskExecution,
    key: Option<&SubjectKey>,
) -> Result<Resolved, DispatchError> {
    let state = tx.state(execution_id, key).await?;
    let item =
        phase::plan_item(&state.definition, &task.item_id).ok_or(ExecutorError::NotInDefinition)?;
    let (dispatch, reference) = match item {
        PlanItem::HandOffTask(task) => (
            DispatchTask::HandOffTask(task.clone()),
            task.definition_ref.as_ref(),
        ),
        PlanItem::ExternalRequestTask(task) => (
            DispatchTask::ExternalRequestTask(task.clone()),
            task.definition_ref.as_ref(),
        ),
        PlanItem::SystemRequestTask(task) => (
            DispatchTask::SystemRequestTask(task.clone()),
            task.definition_ref.as_ref(),
        ),
        _ => return Err(DispatchError::NotADispatch),
    };
    let definition = reference.and_then(|reference| {
        state
            .task_definitions
            .iter()
            .find(|definition| definition.definition_id == *reference)
    });
    let dispatchable = resolve::resolve(&dispatch, definition, &task.uid)?;
    let groups: Vec<GroupExecution> = state.groups().map(|(group, _)| group.clone()).collect();
    Ok(Resolved {
        dispatchable,
        home: patient::home(&state.work_plan.record, task, &groups).cloned(),
        template: perform::work(item, definition).and_then(|work| work.template),
    })
}

/// A dispatch the engine made through its channel, to record.
#[derive(Debug)]
pub struct Sending<'a, E> {
    /// The task as [`prepare`] read it.
    pub prepared: &'a Prepared,
    /// The correlation id the dispatch carried.
    pub correlation_id: Uuid,
    /// What [`exchange::send`] did.
    pub dispatched: &'a Dispatched<E>,
    /// The `dispatch` proposal, as read, and its confirmation, when the
    /// dispatch carries one out.
    pub confirms: Option<(&'a Stored<Proposal>, &'a Decided)>,
    /// When.
    pub now: &'a ZonedDateTime,
}

/// Records the dispatch `sending` describes in one transaction.
///
/// It writes a confirmed proposal's decision, the task's move with its
/// correlation id, the `DISPATCH_EVENT`s, and the `dispatch` row naming
/// its sender, open when the task waits for its callback. The engine's moves after the move run
/// in the same transaction through `cdr`, the port acting for the service
/// identity.
///
/// # Errors
///
/// Returns [`DispatchError::Conflict`] when the task changed since
/// [`prepare`] read it, [`DispatchError::Proposal`] when the proposal was
/// decided since it was read, [`DispatchError::Event`] for an event the
/// history model refuses, and another [`DispatchError`] when a read or
/// write fails; nothing is then stored.
pub async fn sent<C: CdrPort + Sync, E>(
    pool: &PgPool,
    cdr: &C,
    sending: &Sending<'_, E>,
    recording: Recording<'_>,
) -> Result<Applied, DispatchError> {
    let prepared = sending.prepared;
    let correlation_id = CorrelationId::new(sending.correlation_id.to_string());
    let Recorded { task, events } = record::sent(
        &prepared.task,
        &prepared.dispatchable,
        sending.dispatched,
        &correlation_id,
        sending.now,
    )?;
    let open = !lifecycle_ended(&task)?;
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    if let Some((stored, decided)) = sending.confirms {
        crate::moves::decide(
            &mut unit,
            &decided.proposal,
            stored.row_version,
            recording,
            vec![decided.event.clone()],
        )
        .await
        .map_err(|error| DispatchError::Proposal(Box::new(error)))?;
    }
    let head = write(
        &mut unit,
        prepared.execution_id,
        &task,
        prepared.row_version,
        events,
        recording,
    )
    .await?;
    let (service, operation, namespace, id) = match &prepared.sender {
        Sender::Operation { service, operation } => {
            (Some(service.as_str()), Some(operation.as_str()), None, None)
        }
        Sender::Organisation(organisation) => (
            None,
            None,
            Some(organisation.namespace.as_str()),
            Some(organisation.id.as_str()),
        ),
    };
    sqlx::query(
        "INSERT INTO dispatch (correlation_id, execution_id, task_execution_id, service, operation, \
         organisation_namespace, organisation_id, dispatch_state, closed_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $8 = 'closed' THEN clock_timestamp() END)",
    )
    .bind(sending.correlation_id)
    .bind(prepared.execution_id)
    .bind(execution::uuid(&task.uid)?)
    .bind(service)
    .bind(operation)
    .bind(namespace)
    .bind(id)
    .bind(if open { "open" } else { "closed" })
    .execute(&mut *unit)
    .await?;
    let event = head.seq;
    let head = after(
        &mut unit,
        cdr,
        prepared.execution_id,
        &task,
        sending.now,
        recording,
    )
    .await?
    .unwrap_or(head);
    tx.commit().await?;
    Ok(Applied {
        row_version: prepared.row_version.saturating_add(1),
        head,
        event,
    })
}

/// Returns the open dispatch `correlation_id` names, if any.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the read fails.
pub async fn open(
    pool: &PgPool,
    correlation_id: Uuid,
) -> Result<Option<OpenDispatch>, DispatchError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT correlation_id, execution_id, task_execution_id, service, operation, \
         organisation_namespace, organisation_id FROM dispatch \
         WHERE correlation_id = $1 AND dispatch_state = 'open'",
    )
    .bind(correlation_id)
    .fetch_optional(pool)
    .await?;
    row.map(OpenDispatch::try_from).transpose()
}

/// A `dispatch` row as [`open`] reads it.
type Row = (
    Uuid,
    Uuid,
    Uuid,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

impl TryFrom<Row> for OpenDispatch {
    type Error = DispatchError;

    fn try_from(row: Row) -> Result<Self, DispatchError> {
        let (correlation_id, execution_id, task_execution, service, operation, namespace, id) = row;
        let sender = match (service, operation, namespace, id) {
            (Some(service), Some(operation), None, None) => {
                Sender::Operation { service, operation }
            }
            (None, None, Some(namespace), Some(id)) => {
                Sender::Organisation(Organisation { namespace, id })
            }
            _ => return Err(ExecutionError::Inconsistent.into()),
        };
        Ok(Self {
            correlation_id,
            execution_id,
            task_execution,
            sender,
        })
    }
}

/// A callback to apply to its open dispatch.
#[derive(Debug)]
pub struct Calling<'a> {
    /// The callback.
    pub notification: &'a CallbackNotification,
    /// Its correlation id, as a UUID; one that reads as none names no
    /// dispatch FerroTASK issued.
    pub correlation_id: Uuid,
    /// The row version the caller read the task at, when it placed the
    /// reported entries.
    pub expected: i64,
    /// Where the CDR holds each reported entry, against the task's EHR.
    pub placement: &'a Placement,
    /// The sender, the actor of every event the callback causes.
    pub sender: &'a PartyProxy,
    /// The commit point of the system task's output the callback carries,
    /// written with the callback once its outcome finishes the task.
    pub output: Option<&'a NewPoint<'a>>,
    /// The outputs the callback reports, with the outputs the operation
    /// declares, bound through the call's `output_map` once its outcome
    /// finishes the task.
    pub outputs: Option<(&'a Values, &'a [Parameter])>,
    /// When it is applied.
    pub now: &'a ZonedDateTime,
}

/// What an accepted callback did.
#[derive(Debug, Clone, PartialEq)]
pub struct CalledBack {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The task as the callback left it.
    pub task: TaskExecution,
    /// The task's row and the history head after the callback.
    pub applied: Applied,
}

/// Applies `calling` to the open dispatch its correlation id names, in one
/// transaction.
///
/// It writes the callback's `DISPATCH_EVENT`, the move its outcome makes,
/// its reported entries and its `business_status`, under the row version
/// the caller read. A move that ends the task closes the dispatch,
/// and the engine's moves after it run through `cdr`, the port acting for
/// the service identity. A refused callback is recorded nowhere.
///
/// # Errors
///
/// Returns [`DispatchError::NoOpenDispatch`] when no open dispatch has the
/// correlation id, [`DispatchError::Conflict`] when the task changed since
/// the caller read it, [`DispatchError::Callback`] for an entry outside the
/// task's EHR or an outcome with no transition, and another
/// [`DispatchError`] when a read or write fails.
pub async fn callback<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    calling: &Calling<'_>,
    recording: Recording<'_>,
) -> Result<CalledBack, DispatchError> {
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let found: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT execution_id, task_execution_id FROM dispatch \
         WHERE correlation_id = $1 AND dispatch_state = 'open' FOR UPDATE",
    )
    .bind(calling.correlation_id)
    .fetch_optional(&mut *unit)
    .await?;
    let (execution_id, task_execution) = found.ok_or(DispatchError::NoOpenDispatch)?;
    let stored = execution::item(&mut unit, task_execution, recording.keys()).await?;
    if stored.row_version != calling.expected {
        return Err(DispatchError::Conflict {
            expected: calling.expected,
        });
    }
    let ItemExecution::TaskExecution(task) = stored.record else {
        return Err(DispatchError::NotADispatch);
    };
    let dispatchable = resolved(&mut unit, execution_id, &task, recording.subject)
        .await?
        .dispatchable;
    let mut dispatches = Dispatches::opened(
        CorrelationId::new(calling.correlation_id.to_string()),
        task.uid.clone(),
    );
    let accepted = exchange::callback(
        &mut dispatches,
        &dispatchable,
        &task.uid,
        &task.state,
        calling.notification,
        |entry| calling.placement.holds(entry),
    )?;
    let Recorded {
        task: called,
        events,
    } = record::called_back(
        &task,
        &dispatchable,
        &accepted,
        calling.notification,
        calling.sender,
        calling.now,
    )?;
    let mut head = write(
        &mut unit,
        execution_id,
        &called,
        calling.expected,
        events,
        recording,
    )
    .await?;
    let event = head.seq;
    if let Some(point) = calling.output {
        // NOTE: docs/architecture.md section 9.4: a system task's output is an engine commit point, written with the callback that finishes the task.
        if called.state != TaskState::Completed {
            return Err(DispatchError::OutputUnfinished);
        }
        let subject = recording.subject.ok_or(ExecutionError::Unsealed)?;
        crate::commit::record(&mut unit, subject, point).await?;
    }
    if let Some(outputs) = calling.outputs {
        head = bind_outputs(
            &mut unit,
            (execution_id, &called),
            (&dispatchable, outputs),
            calling,
            recording,
        )
        .await?;
    }
    if accepted.moved.is_some()
        && let Some(after) = after(
            &mut unit,
            cdr,
            execution_id,
            &called,
            calling.now,
            recording,
        )
        .await?
    {
        head = after;
    }
    tx.commit().await?;
    Ok(CalledBack {
        execution_id,
        task: called,
        applied: Applied {
            row_version: calling.expected.saturating_add(1),
            head,
            event,
        },
    })
}

/// Binds `outputs` through the `output_map` of `dispatchable`'s call once
/// the callback finished the task `called`, and writes the values with
/// their events, attributed to the callback's sender.
async fn bind_outputs(
    unit: &mut Unit<'_>,
    (execution_id, called): (Uuid, &TaskExecution),
    (dispatchable, outputs): (&Dispatchable, (&Values, &[Parameter])),
    calling: &Calling<'_>,
    recording: Recording<'_>,
) -> Result<crate::history::Head, DispatchError> {
    if called.state != TaskState::Completed {
        return Err(DispatchError::OutputUnfinished);
    }
    let Target::SystemRequest { call, .. } = dispatchable.target() else {
        return Err(DispatchError::OutputsNoCall);
    };
    let state = unit.state(execution_id, recording.subject).await?;
    let attribution = Attribution::new(EventSource::Callback, Some(calling.sender.clone()))?;
    let bound = outputs::bind(
        &state.definition,
        call,
        outputs,
        &state.work_plan.record.uid,
        &Header::new(calling.now, attribution),
    )?;
    Ok(unit
        .write(
            execution_id,
            &Change {
                values: bound.values.iter().collect(),
                ..Change::default()
            },
            bound.events,
            recording,
        )
        .await?)
}

/// Writes `task` over its row at `expected` with `events`.
async fn write(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    task: &TaskExecution,
    expected: i64,
    events: Vec<ferrotask_engine::history::Pending>,
    recording: Recording<'_>,
) -> Result<crate::history::Head, DispatchError> {
    let record = ItemExecution::from(task.clone());
    match tx
        .write(
            execution_id,
            &Change {
                items: vec![Write::Changed {
                    record: &record,
                    row_version: expected,
                }],
                ..Change::default()
            },
            events,
            recording,
        )
        .await
    {
        Ok(head) => Ok(head),
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => {
            Err(DispatchError::Conflict { expected })
        }
        Err(error) => Err(error.into()),
    }
}

/// Runs the engine's moves after `task`'s move.
async fn after<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    task: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<crate::history::Head>, DispatchError> {
    Ok(executor::task::after_move(
        tx,
        cdr,
        &Moved {
            execution_id,
            task,
            now,
        },
        recording,
    )
    .await?)
}

/// Whether `task` has ended.
fn lifecycle_ended(task: &TaskExecution) -> Result<bool, DispatchError> {
    Ok(ferrotask_engine::lifecycle::outcome(&task.state)
        .map_err(ExecutorError::State)?
        .is_terminal())
}

/// Closes the open dispatch of each task execution in `ended`, the records
/// a write moved to an end, so a later callback for one names no open
/// dispatch.
///
/// # Errors
///
/// Returns the statement's error.
pub(crate) async fn close_ended(tx: &mut PgConnection, ended: &[Uuid]) -> Result<(), sqlx::Error> {
    if ended.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE dispatch SET dispatch_state = 'closed', closed_at = clock_timestamp() \
         WHERE task_execution_id = ANY($1) AND dispatch_state = 'open'",
    )
    .bind(ended)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Records a cancellation owed to the target of each dispatch whose
/// `DISPATCH_EVENT` of kind `cancel_sent` is among `events`, in the
/// transaction that records it; the delivery lane takes it from there.
///
/// # Errors
///
/// Returns the statement's error.
pub(crate) async fn owe_cancellations(
    tx: &mut PgConnection,
    events: &[ferrotask_engine::history::Pending],
) -> Result<(), sqlx::Error> {
    use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
    use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
    let owed: Vec<Uuid> = events
        .iter()
        .filter_map(|pending| match pending.event() {
            ExecutionEvent::DispatchEvent(event) if event.kind == DispatchKind::CancelSent => {
                // NOTE: docs/architecture.md section 7.6: FerroTASK issues every correlation id as a UUID, so another names no dispatch of its own.
                Uuid::try_parse(&event.correlation_id).ok()
            }
            _ => None,
        })
        .collect();
    if owed.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE dispatch SET cancel_state = 'owed', cancel_next_at = clock_timestamp() \
         WHERE correlation_id = ANY($1) AND cancel_state IS NULL",
    )
    .bind(&owed)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// A cancellation owed to a dispatch's target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedCancellation {
    /// The dispatch's correlation id.
    pub correlation_id: Uuid,
    /// Who the dispatch went to, and so who the cancellation goes to.
    pub sender: Sender,
}

/// Claims up to `limit` owed cancellations that are due, in `tx`, which
/// holds them until it ends.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the read fails, and
/// [`DispatchError::Execution`] for a row that names no one target.
pub async fn owed(
    tx: &mut PgConnection,
    limit: i64,
) -> Result<Vec<OwedCancellation>, DispatchError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT correlation_id, execution_id, task_execution_id, service, operation, \
         organisation_namespace, organisation_id FROM dispatch \
         WHERE cancel_state = 'owed' AND cancel_next_at <= clock_timestamp() \
         ORDER BY cancel_next_at LIMIT $1 FOR UPDATE SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    rows.into_iter()
        .map(|row| {
            OpenDispatch::try_from(row).map(|dispatch| OwedCancellation {
                correlation_id: dispatch.correlation_id,
                sender: dispatch.sender,
            })
        })
        .collect()
}

/// Records that the cancellation of the dispatch `correlation_id` reached
/// its target.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the statement fails.
pub async fn cancellation_delivered(
    tx: &mut PgConnection,
    correlation_id: Uuid,
) -> Result<(), DispatchError> {
    sqlx::query(
        "UPDATE dispatch SET cancel_state = 'delivered', cancel_next_at = NULL, \
         cancel_failure = NULL WHERE correlation_id = $1 AND cancel_state = 'owed'",
    )
    .bind(correlation_id)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Records an attempt to deliver the cancellation of `correlation_id` that
/// failed with `failure`: it waits twice as long as after the last failure,
/// up to ten minutes, and is tried again.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the statement fails.
pub async fn cancellation_failed(
    tx: &mut PgConnection,
    correlation_id: Uuid,
    failure: &str,
) -> Result<(), DispatchError> {
    sqlx::query(
        "UPDATE dispatch SET cancel_attempts = cancel_attempts + 1, cancel_failure = $2, \
         cancel_next_at = clock_timestamp() + make_interval(secs => \
           least(600, power(2, least(cancel_attempts, 10)))) \
         WHERE correlation_id = $1 AND cancel_state = 'owed'",
    )
    .bind(correlation_id)
    .bind(failure)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Returns who the dispatch `correlation_id` went to, open or closed.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the read fails, and
/// [`DispatchError::Execution`] for a row that names no one target.
pub async fn sent_to(pool: &PgPool, correlation_id: Uuid) -> Result<Option<Sender>, DispatchError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT correlation_id, execution_id, task_execution_id, service, operation, \
         organisation_namespace, organisation_id FROM dispatch WHERE correlation_id = $1",
    )
    .bind(correlation_id)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(OpenDispatch::try_from)
        .transpose()?
        .map(|dispatch| dispatch.sender))
}
