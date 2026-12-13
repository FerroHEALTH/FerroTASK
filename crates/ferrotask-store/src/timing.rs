// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A fired timer's effect and the timing step after every task move,
//! applied through the store (PROC 2.0.0 draft, "Timing and events";
//! `docs/architecture.md` sections 7.5 and 8.3).
//!
//! [`fire`] runs in the scheduler's claim transaction, so the effect and
//! the timer's `fired_at` commit together and a timer takes effect once
//! across replicas. It records the `timer_fired` event and applies what the
//! timer's [`Slot`] stands for: a start event occurs and the task's gate is
//! read again, an `earliest_start` reads the gate again, a timeout applies
//! its outcome to the open tasks of its item, and an exit ends its scope.
//! `after` is the step every task move runs: the `ITEM_EVENT`s the move
//! makes occur, a sequential repeat's `until` among them, the next
//! iteration of a sequential repeat once one ends unless its `until`
//! occurred or its `until_condition` ends or defers it, the
//! relative timing and gate of every waiting task read again, and an exit
//! that waited on underway work settled once its scope has no open task.
//! What has occurred in a scope is kept in its `occurrence` rows, which the
//! scope's end leaves behind. Each step reads the records again in the
//! caller's transaction and writes its change with its events; the engine
//! functions decide, and this module only reads and stores.

pub(crate) mod conditions;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferrotask_engine::arm::related::Window;
use ferrotask_engine::arm::retime::{self, Target, Waiting};
use ferrotask_engine::arm::timeout::{self, Notified, Timeout};
use ferrotask_engine::arm::{
    self, ArmError, Gate, NoAppointments, RecordTimers, Slot, Specs, Timeline, Timer, events,
};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::{Act, Caller, OpenTask, Source, Work};
use ferrotask_engine::exit::{self, Exit, Exited, SettledItem};
use ferrotask_engine::focus;
use ferrotask_engine::history::{Attribution, Header, Pending};
use ferrotask_engine::lifecycle::{self, Task};
use ferrotask_engine::perform;
use ferrotask_engine::phase::{self, Place, Reached};
use ferrotask_engine::repeat::instances;
use ferrotask_engine::repeat::sequential::{self, Bounds, Ended, Iteration, Next, UntilCondition};
use ferrotask_engine::repeat::until;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Stored, Write};
use crate::executor::{ExecutorError, arm_timers, minter, pending};
use crate::history::Head;
use crate::scope::{self, ScopeId, ScopeKind};
use crate::seal::SubjectKey;
use crate::timer::{self, DueTimer, NewTimer};
use crate::transition::Recording;
use crate::unit::Unit;

/// What a fired timer did, which its firing record keeps.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Fired {
    /// The item the timer belongs to.
    pub item_id: String,
    /// What the timer stands for, as its `kind` names it.
    pub slot: String,
    /// The task executions its effect moved, its own and those its moves
    /// led to.
    pub moved: usize,
    /// Who a timeout with outcome `notify` notifies: `performers` or
    /// `owners`.
    pub notify: Option<&'static str>,
}

/// The records of one work plan execution, read in the caller's
/// transaction, with its definition.
#[derive(Clone)]
pub(crate) struct State {
    /// The work plan execution.
    pub(crate) work_plan: Stored<WorkPlanExecution>,
    /// Its task plan executions.
    pub(crate) plans: Vec<Stored<TaskPlanExecution>>,
    /// Its group and task executions.
    pub(crate) items: Vec<Stored<ItemExecution>>,
    /// The definition it runs.
    pub(crate) definition: Arc<WorkPlan>,
    /// The task definitions the definition's tasks refine.
    pub(crate) task_definitions: Arc<[TaskDefinition]>,
    /// Its timeline.
    pub(crate) timeline: Timeline,
}

/// The record a timer or an exit belongs to.
#[derive(Debug, Clone)]
enum Record {
    Plan(TaskPlanExecution, i64),
    Group(GroupExecution, i64),
    Task(TaskExecution),
}

impl Record {
    fn uid(&self) -> &HierObjectId {
        match self {
            Self::Plan(plan, _) => &plan.uid,
            Self::Group(group, _) => &group.uid,
            Self::Task(task) => &task.uid,
        }
    }
}

impl State {
    /// The execution's task plan executions, as the engine reads them.
    pub(crate) fn plan_records(&self) -> Vec<TaskPlanExecution> {
        self.plans.iter().map(|plan| plan.record.clone()).collect()
    }

    pub(crate) async fn read(
        tx: &mut PgConnection,
        execution_id: Uuid,
        key: Option<&SubjectKey>,
    ) -> Result<Self, ExecutorError> {
        let work_plan = execution::stored_work_plan(tx, execution_id, key).await?;
        let plans = execution::plans(tx, execution_id).await?;
        let items = execution::items(tx, execution_id, key).await?;
        let definition = crate::rearm::definition(tx, execution_id)
            .await
            .map_err(|error| ExecutorError::Read(Box::new(error)))?;
        let task_definitions = task_definitions(tx, &definition).await?;
        let timeline = Timeline::of(&work_plan.record)?;
        Ok(Self {
            work_plan,
            plans,
            items,
            definition: Arc::new(definition),
            task_definitions: task_definitions.into(),
            timeline,
        })
    }

    pub(crate) fn plan_id(&self, plan_execution: &HierObjectId) -> Option<&str> {
        self.plans
            .iter()
            .find(|plan| &plan.record.uid == plan_execution)
            .map(|plan| plan.record.plan_id.as_str())
    }

    pub(crate) fn tasks(&self) -> impl Iterator<Item = (&TaskExecution, i64)> {
        self.items.iter().filter_map(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) => Some((task.as_ref(), stored.row_version)),
            ItemExecution::GroupExecution(_) => None,
        })
    }

    pub(crate) fn groups(&self) -> impl Iterator<Item = (&GroupExecution, i64)> {
        self.items.iter().filter_map(|stored| match &stored.record {
            ItemExecution::GroupExecution(group) => Some((group.as_ref(), stored.row_version)),
            ItemExecution::TaskExecution(_) => None,
        })
    }

    pub(crate) fn task(&self, uid: &HierObjectId) -> Option<(&TaskExecution, i64)> {
        self.tasks().find(|(task, _)| &task.uid == uid)
    }

    fn record(&self, uid: Uuid) -> Option<Record> {
        let uid = HierObjectId::from(uid);
        if let Some(plan) = self.plans.iter().find(|plan| plan.record.uid == uid) {
            return Some(Record::Plan(plan.record.clone(), plan.row_version));
        }
        if let Some((group, row_version)) = self.groups().find(|(group, _)| group.uid == uid) {
            return Some(Record::Group(group.clone(), row_version));
        }
        self.task(&uid).map(|(task, _)| Record::Task(task.clone()))
    }

    /// The item id and timing members of `record`.
    fn specs_of<'a>(&'a self, record: &'a Record) -> Option<(&'a str, Specs<'a>)> {
        match record {
            Record::Plan(plan, _) => self
                .definition
                .plans
                .iter()
                .find(|spec| spec.id == plan.plan_id)
                .map(|spec| (plan.plan_id.as_str(), Specs::of_plan(spec))),
            // NOTE: PROC 2.0.0 draft, CHOICE_GROUP: a decided event choice waits for no branch's event.
            Record::Group(group, _) => self
                .specs(&group.plan_execution, &group.item_id)
                .map(|specs| Specs {
                    branches: specs.branches.filter(|_| group.chosen_branch.is_none()),
                    ..specs
                })
                .map(|specs| (group.item_id.as_str(), specs)),
            Record::Task(task) => self
                .specs(&task.plan_execution, &task.item_id)
                .map(|specs| (task.item_id.as_str(), specs)),
        }
    }

    pub(crate) fn specs(&self, plan_execution: &HierObjectId, item_id: &str) -> Option<Specs<'_>> {
        let plan_id = self.plan_id(plan_execution)?;
        Specs::find(&self.definition, plan_id, item_id)
    }

    /// Whether the task `task` sits inside the group execution `group`.
    pub(crate) fn within(&self, task: &TaskExecution, group: &HierObjectId) -> bool {
        let mut parent = task.parent.as_ref();
        let mut steps = 0_usize;
        while let Some(uid) = parent {
            if uid == group {
                return true;
            }
            steps = steps.saturating_add(1);
            if steps > self.items.len() {
                return false;
            }
            parent = self
                .groups()
                .find(|(other, _)| &other.uid == uid)
                .and_then(|(other, _)| other.parent.as_ref());
        }
        false
    }

    /// The open task executions in the scope of `record`: the task itself,
    /// or every open task within the group or the plan.
    fn open_in(&self, record: &Record) -> Result<Vec<(&TaskExecution, i64)>, ExecutorError> {
        let mut open = Vec::new();
        for (task, row_version) in self.tasks() {
            let inside = match record {
                Record::Plan(plan, _) => task.plan_execution == plan.uid,
                Record::Group(group, _) => self.within(task, &group.uid),
                Record::Task(own) => task.uid == own.uid,
            };
            if inside && !ended(&task.state)? {
                open.push((task, row_version));
            }
        }
        Ok(open)
    }

    /// The facts the transition table reads of `task`.
    pub(crate) fn facts(&self, task: &TaskExecution) -> Result<Task, ExecutorError> {
        perform::work_of(&self.definition, &self.task_definitions, &task.item_id)
            .map(|work| work.task)
            .ok_or(ExecutorError::NotInDefinition)
    }

    /// `task` as an end or an exit reads it.
    pub(crate) fn open_task<'a>(
        &self,
        task: &'a TaskExecution,
    ) -> Result<OpenTask<'a>, ExecutorError> {
        let item = phase::plan_item(&self.definition, &task.item_id)
            .ok_or(ExecutorError::NotInDefinition)?;
        Ok(OpenTask {
            execution: task,
            work: work(item).ok_or(ExecutorError::NotATask)?,
            commits: self.facts(task)?.commits,
        })
    }

    /// Whether an item execution is an iteration of a repeat, the only
    /// record a deferral marks.
    fn iterates(&self) -> bool {
        self.items.iter().any(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) => task.iteration.is_some(),
            ItemExecution::GroupExecution(group) => group.iteration.is_some(),
        })
    }

    /// Whether `task` is the most recent execution of its item in its task
    /// plan execution.
    pub(crate) fn latest(&self, task: &TaskExecution) -> bool {
        self.tasks()
            .filter(|(other, _)| {
                other.item_id == task.item_id && other.plan_execution == task.plan_execution
            })
            .all(|(other, _)| other.execution_number <= task.execution_number)
    }
}

/// Who does the work of a task item.
fn work(item: &PlanItem) -> Option<Work> {
    Some(match item {
        PlanItem::PerformableTask(_) => Work::Person,
        PlanItem::DecisionTask(_) => Work::Decision,
        PlanItem::SubPlanTask(_) => Work::SubPlan,
        PlanItem::HandOffTask(_)
        | PlanItem::ExternalRequestTask(_)
        | PlanItem::SystemRequestTask(_) => Work::Dispatch,
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    })
}

fn ended(state: &TaskState) -> Result<bool, ExecutorError> {
    Ok(lifecycle::outcome(state)
        .map_err(ExecutorError::State)?
        .is_terminal())
}

/// The task definitions `definition`'s tasks refine, from the Task Planning
/// artefacts that declare their complete `DEFINITION_ID`.
///
/// # Errors
///
/// Returns [`ExecutorError::Store`] when the read fails and
/// [`ExecutorError::TaskDefinition`] for one that does not read.
pub async fn task_definitions(
    tx: &mut PgConnection,
    definition: &WorkPlan,
) -> Result<Vec<TaskDefinition>, ExecutorError> {
    let mut named = BTreeSet::new();
    for plan in &definition.plans {
        collect_refs(&PlanItem::TaskGroup(plan.body.clone()), &mut named);
    }
    named_definitions(tx, named).await
}

/// The task definitions `item` and the items it holds refine.
pub(crate) async fn refined_by(
    tx: &mut PgConnection,
    item: &PlanItem,
) -> Result<Vec<TaskDefinition>, ExecutorError> {
    let mut named = BTreeSet::new();
    collect_refs(item, &mut named);
    named_definitions(tx, named).await
}

/// The task definitions whose complete `DEFINITION_ID` is among `named`.
async fn named_definitions(
    tx: &mut PgConnection,
    named: BTreeSet<String>,
) -> Result<Vec<TaskDefinition>, ExecutorError> {
    if named.is_empty() {
        return Ok(Vec::new());
    }
    let named: Vec<String> = named.into_iter().collect();
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT canonical FROM artefact WHERE kind = 'tp' AND declared_id = ANY($1) \
         ORDER BY uploaded_at, content_hash",
    )
    .bind(&named)
    .fetch_all(&mut *tx)
    .await?;
    rows.iter()
        .map(|canonical| serde_json::from_slice(canonical).map_err(ExecutorError::TaskDefinition))
        .collect()
}

fn collect_refs(item: &PlanItem, named: &mut BTreeSet<String>) {
    let reference = match item {
        PlanItem::TaskGroup(group) => {
            let discretionary = group
                .discretionary_items
                .iter()
                .flatten()
                .map(|discretionary| &*discretionary.item);
            for member in group.members.iter().chain(discretionary) {
                collect_refs(member, named);
            }
            return;
        }
        PlanItem::ChoiceGroup(choice) => {
            for branch in &choice.branches {
                collect_refs(&branch.body, named);
            }
            return;
        }
        PlanItem::PerformableTask(task) => task.definition_ref.as_ref(),
        PlanItem::SubPlanTask(task) => task.definition_ref.as_ref(),
        PlanItem::DecisionTask(task) => task.definition_ref.as_ref(),
        PlanItem::HandOffTask(task) => task.definition_ref.as_ref(),
        PlanItem::ExternalRequestTask(task) => task.definition_ref.as_ref(),
        PlanItem::SystemRequestTask(task) => task.definition_ref.as_ref(),
    };
    if let Some(reference) = reference {
        named.insert(reference.value.clone());
    }
}

/// The live scope of the record `uid`, if it is live.
async fn live_scope(
    tx: &mut PgConnection,
    execution_id: Uuid,
    uid: &HierObjectId,
) -> Result<Option<ScopeId>, ExecutorError> {
    Ok(scope::live_of(tx, execution_id, execution::uuid(uid)?)
        .await?
        .map(|row| row.id))
}

/// Records that `mark` occurred in `scope`; it occurs once per arming.
async fn mark(
    tx: &mut PgConnection,
    execution_id: Uuid,
    scope: ScopeId,
    mark: &str,
) -> Result<(), ExecutorError> {
    sqlx::query(
        "INSERT INTO occurrence (scope_id, execution_id, mark) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(scope.0)
    .bind(execution_id)
    .bind(mark)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The scope of the record `uid`, live or left.
async fn scope_of(
    tx: &mut PgConnection,
    execution_id: Uuid,
    uid: &HierObjectId,
) -> Result<Option<ScopeId>, ExecutorError> {
    let scope: Option<Uuid> = sqlx::query_scalar(
        "SELECT scope_id FROM scope WHERE execution_id = $1 AND record_uid = $2 AND branch IS NULL",
    )
    .bind(execution_id)
    .bind(execution::uuid(uid)?)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(scope.map(ScopeId))
}

/// Whether `mark` occurred in `scope`.
async fn occurred(
    tx: &mut PgConnection,
    scope: ScopeId,
    mark: &str,
) -> Result<bool, ExecutorError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM occurrence WHERE scope_id = $1 AND mark = $2)",
    )
    .bind(scope.0)
    .bind(mark)
    .fetch_one(&mut *tx)
    .await?)
}

/// The indexes of the marks `prefix/<n>` that occurred in `scope`.
async fn marks(
    tx: &mut PgConnection,
    scope: ScopeId,
    prefix: &str,
) -> Result<BTreeSet<usize>, ExecutorError> {
    let marks: Vec<String> = sqlx::query_scalar("SELECT mark FROM occurrence WHERE scope_id = $1")
        .bind(scope.0)
        .fetch_all(&mut *tx)
        .await?;
    Ok(marks
        .iter()
        .filter_map(|mark| mark.strip_prefix(prefix)?.strip_prefix('/'))
        .filter_map(|index| index.parse().ok())
        .collect())
}

/// The timers armed for the record `uid`, fired or not.
async fn timers_of(
    tx: &mut PgConnection,
    execution_id: Uuid,
    uid: &HierObjectId,
) -> Result<Vec<Timer>, ExecutorError> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.kind, (extract(epoch FROM t.due_at) * 1000000)::bigint FROM timer t \
         JOIN scope s ON s.scope_id = t.scope_id \
         WHERE t.execution_id = $1 AND s.record_uid = $2 AND t.disarmed_at IS NULL \
         ORDER BY t.due_at, t.timer_id",
    )
    .bind(execution_id)
    .bind(execution::uuid(uid)?)
    .fetch_all(&mut *tx)
    .await?;
    rows.into_iter()
        .map(|(kind, micros)| {
            let slot = kind.parse().map_err(ExecutorError::Slot)?;
            let due = Timestamp::from_microsecond(micros).map_err(|_range| ExecutorError::Clock)?;
            Ok(Timer { slot, due })
        })
        .collect()
}

/// Writes the records and events one step changed.
pub(crate) async fn write(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    plans: &[(TaskPlanExecution, i64)],
    items: &[(ItemExecution, Option<i64>)],
    events: Vec<Pending>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let change = Change {
        work_plan: None,
        plans: plans
            .iter()
            .map(|(record, row_version)| Write::Changed {
                record,
                row_version: *row_version,
            })
            .collect(),
        items: items
            .iter()
            .map(|(record, row_version)| match row_version {
                Some(row_version) => Write::Changed {
                    record,
                    row_version: *row_version,
                },
                None => Write::New(record),
            })
            .collect(),
        values: Vec::new(),
    };
    tx.write(execution_id, &change, events, recording).await
}

/// Stores the holds an engine step opened.
pub(crate) async fn insert_holds(
    tx: &mut PgConnection,
    execution_id: Uuid,
    holds: &[openehr_proc::draft::proc_2_0::execution::hold::Hold],
) -> Result<(), ExecutorError> {
    for hold in holds {
        crate::moves::insert_hold(tx, execution_id, hold)
            .await
            .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    }
    Ok(())
}

/// The changed tasks of a step, each under the row version it was read at.
fn changed(state: &State, tasks: Vec<TaskExecution>) -> Vec<(ItemExecution, Option<i64>)> {
    tasks
        .into_iter()
        .map(|task| {
            let row_version = state.task(&task.uid).map(|(_, row_version)| row_version);
            (ItemExecution::from(task), row_version)
        })
        .collect()
}

/// Applies the effect of the timer `due`, claimed in `tx`, at `now`, and
/// the step after each move it makes, and returns what it did.
///
/// A reach those steps make resolves its focus and parallel instances
/// through `cdr`, the port acting for FerroTASK's service identity.
///
/// # Errors
///
/// Returns [`ExecutorError::Slot`] for a kind that names no timer of an
/// item, [`ExecutorError::Execution`] when the timer's scope names no record
/// of the execution, and another [`ExecutorError`] for a step the engine
/// refuses or a read or write that fails; the caller rolls `tx` back.
pub async fn fire<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    due: &DueTimer,
    recording: Recording<'_>,
    now: &ZonedDateTime,
) -> Result<Fired, ExecutorError> {
    let tx = &mut Unit::new(tx);
    if due.kind == crate::allocation::LAPSE_KIND {
        return crate::allocation::lapse_fired(tx, due, recording, now).await;
    }
    let slot: Slot = due.kind.parse().map_err(ExecutorError::Slot)?;
    if slot == Slot::Deferral {
        return Box::pin(deferral_fired(tx, cdr, due, recording, now)).await;
    }
    let execution_id = due.execution_id;
    let record_uid = scope_record(tx, execution_id, due.scope).await?;
    let state = tx.state(execution_id, recording.subject).await?;
    let record = state
        .record(record_uid)
        .ok_or(ExecutionError::Inconsistent)?;
    let item_id = state
        .specs_of(&record)
        .map(|(item_id, _)| item_id.to_owned())
        .ok_or(ExecutorError::NotInDefinition)?;
    let fired_event = arm::fired(record.uid(), &item_id, now)?;
    let mut fired = Fired {
        item_id,
        slot: slot.to_string(),
        moved: 0,
        notify: None,
    };
    let moved = match slot {
        Slot::Start(index) => {
            write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
            mark(tx, execution_id, due.scope, &format!("start/{index}")).await?;
            gate(
                tx,
                execution_id,
                record.uid(),
                Attribution::timer(),
                now,
                recording,
            )
            .await?
            .into_iter()
            .collect()
        }
        Slot::EarliestStart => {
            write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
            gate(
                tx,
                execution_id,
                record.uid(),
                Attribution::timer(),
                now,
                recording,
            )
            .await?
            .into_iter()
            .collect()
        }
        Slot::Timeout => {
            let (moved, notify) =
                timed_out(tx, &state, &record, fired_event, now, recording).await?;
            fired.notify = notify;
            moved
        }
        Slot::Exit(index) => {
            exit_item(
                tx,
                &state,
                &record,
                index,
                Some(fired_event),
                (Attribution::timer(), None),
                now,
                recording,
            )
            .await?
        }
        Slot::Branch(index) => {
            write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
            Box::pin(crate::choice::occurred(
                tx,
                cdr,
                execution_id,
                record.uid(),
                index,
                now,
                recording,
            ))
            .await?
        }
        Slot::Deferral => Vec::new(),
    };
    fired.moved =
        crate::executor::after_moves(tx, cdr, execution_id, moved, now, recording).await?;
    Ok(fired)
}

/// The record whose timer the scope `scope` holds: a task plan, group or
/// task execution's own, or for a branch's scope, its choice group's.
async fn scope_record(
    tx: &mut PgConnection,
    execution_id: Uuid,
    scope: ScopeId,
) -> Result<Uuid, ExecutorError> {
    Ok(scope::scopes(tx, execution_id)
        .await?
        .into_iter()
        .find(|row| row.id == scope)
        .filter(|row| {
            matches!(
                row.kind,
                ScopeKind::TaskPlan
                    | ScopeKind::Group
                    | ScopeKind::TaskExecution
                    | ScopeKind::Branch
            )
        })
        .map(|row| row.record)
        .ok_or(ExecutionError::Inconsistent)?)
}

/// Applies the timeout of `record` to the open tasks of its item, after
/// its `timer_fired` event.
async fn timed_out(
    tx: &mut Unit<'_>,
    state: &State,
    record: &Record,
    fired: Pending,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(Vec<TaskExecution>, Option<&'static str>), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let (_, specs) = state
        .specs_of(record)
        .ok_or(ExecutorError::NotInDefinition)?;
    let spec = specs.timeout.ok_or(ExecutorError::NotInDefinition)?;
    let open = state.open_in(record)?;
    let scope = open
        .iter()
        .map(|(task, _)| state.open_task(task))
        .collect::<Result<Vec<_>, _>>()?;
    let mut mint = minter()?;
    let done = timeout::apply(
        &Timeout {
            spec,
            scope: &scope,
            work_plan_execution: &state.work_plan.record.uid,
            now,
        },
        &mut mint,
    )
    .map_err(|error| ExecutorError::Timeout(Box::new(error)))?;
    let notify = done.notify.map(|notified| match notified {
        Notified::Performers(_) => "performers",
        Notified::Owners => "owners",
    });
    insert_holds(tx, execution_id, &done.holds).await?;
    let items = changed(state, done.tasks.clone());
    let mut events = vec![fired];
    events.extend(done.events);
    write(tx, execution_id, &[], &items, events, recording).await?;
    Ok((done.tasks, notify))
}

/// Applies exit `index` of `record`, after the `timer_fired` event `fired`
/// when a timer triggered it, and records it as waiting in the record's
/// scope while work in it is still open.
#[expect(
    clippy::too_many_arguments,
    reason = "one exit reads the records, the trigger and the history's recording"
)]
async fn exit_item(
    tx: &mut Unit<'_>,
    state: &State,
    record: &Record,
    index: usize,
    fired: Option<Pending>,
    (attribution, proposal): (Attribution, Option<HierObjectId>),
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let (_, specs) = state
        .specs_of(record)
        .ok_or(ExecutorError::NotInDefinition)?;
    let spec = specs.exit.ok_or(ExecutorError::NotInDefinition)?;
    let open = state.open_in(record)?;
    let scope_tasks = open
        .iter()
        .map(|(task, _)| state.open_task(task))
        .collect::<Result<Vec<_>, _>>()?;
    let item = match record {
        Record::Plan(plan, _) => Exited::Plan(plan),
        Record::Group(group, _) => Exited::Group(group),
        Record::Task(task) => Exited::Task(task),
    };
    let mut mint = minter()?;
    let exiting = exit::exit(
        &Exit {
            spec,
            item,
            scope: &scope_tasks,
            work_plan_execution: &state.work_plan.record.uid,
            attribution,
            proposal,
            now,
        },
        &mut mint,
    )
    .map_err(|error| ExecutorError::Exit(Box::new(error)))?;
    insert_holds(tx, execution_id, &exiting.holds).await?;
    let scope = live_scope(tx, execution_id, record.uid()).await?;
    let mut items = changed(state, exiting.tasks.clone());
    let mut plans = Vec::new();
    let mut events: Vec<Pending> = fired.into_iter().collect();
    events.extend(exiting.events);
    if let Some(settled) = exiting.settled {
        match (settled.item, record) {
            (SettledItem::Group(group), Record::Group(_, row_version)) => {
                items.push((ItemExecution::from(group), Some(*row_version)));
            }
            (SettledItem::Plan(plan), Record::Plan(_, row_version)) => {
                plans.push((plan, *row_version));
            }
            _ => {}
        }
        events.extend(settled.events);
    } else {
        let scope = scope.ok_or(ExecutionError::Inconsistent)?;
        mark(tx, execution_id, scope, &format!("exit/{index}")).await?;
    }
    write(tx, execution_id, &plans, &items, events, recording).await?;
    Ok(exiting.tasks)
}

/// Reads the relative timing and the gate of the task `uid` again at `now`
/// and enables it when the gate is open, as `attribution` causes; returns
/// the task as the enable left it.
///
/// A task that is open and no longer `planned` has its `before_*`
/// relations checked once instead.
async fn gate(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    uid: &HierObjectId,
    attribution: Attribution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.subject).await?;
    // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while the execution is
    // suspended the engine enables nothing.
    if state.work_plan.record.status != ExecutionStatus::Active {
        return Ok(None);
    }
    let Some((task, row_version)) = state.task(uid) else {
        return Ok(None);
    };
    if ended(&task.state)? {
        return Ok(None);
    }
    let specs = state.specs(&task.plan_execution, &task.item_id);
    let start = specs.and_then(|specs| specs.start);
    // Only a start or a planned task's earliest start can retime or open the gate.
    if start.is_none() && (task.earliest_start.is_none() || task.state != TaskState::Planned) {
        return Ok(None);
    }
    let Some(scope) = live_scope(tx, execution_id, uid).await? else {
        return Ok(None);
    };
    let earliest = task
        .earliest_start
        .as_deref()
        .map(arm::instant)
        .transpose()?;
    let mut record = task.clone();
    let mut events = Vec::new();
    let retimed_window = match start {
        Some(start) => {
            retimed(
                tx,
                &state,
                (task, start, scope),
                now,
                &mut record,
                &mut events,
            )
            .await?
        }
        None => None,
    };
    let window = match (retimed_window, earliest) {
        (Some(Window::Checked) | None, Some(earliest)) if task.state == TaskState::Planned => {
            Some(Window::Bounds {
                earliest_start: Some(earliest),
                due_time: None,
            })
        }
        (Some(window), _) => Some(window),
        (None, _) => None,
    };
    let enabled = match window {
        Some(window) if task.state == TaskState::Planned => {
            let occurred = marks(tx, scope, "start").await?;
            let gate = Gate {
                start,
                occurred: &occurred,
                preconditions: true,
                window,
            };
            // NOTE: PROC 2.0.0 draft, "Availability": only True satisfies a precondition, read once the rest of the gate is open.
            let open = gate.open(now.timestamp())
                && match start {
                    Some(start) => {
                        Box::pin(conditions::preconditions(
                            tx, &state, task, start, now, recording,
                        ))
                        .await?
                            == conditions::Gated::Open
                    }
                    None => true,
                };
            if open {
                let (enabled, event) = arm::enable(&record, state.facts(task)?, attribution, now)?;
                events.push(event);
                record = enabled.clone();
                Some(enabled)
            } else {
                None
            }
        }
        _ => None,
    };
    if !events.is_empty() {
        write(
            tx,
            execution_id,
            &[],
            &[(ItemExecution::from(record), Some(row_version))],
            events,
            recording,
        )
        .await?;
    }
    Ok(enabled)
}

/// Reads the relative timing of the open task `task` with `start` in
/// `scope` again at `now`: a `planned` task takes its new window into
/// `record` with the timer that wakes it, any other has its `before_*`
/// relations checked once. Returns the window of a `planned` task.
async fn retimed(
    tx: &mut PgConnection,
    state: &State,
    (task, start, scope): (&TaskExecution, &StartSpec, ScopeId),
    now: &ZonedDateTime,
    record: &mut TaskExecution,
    events: &mut Vec<Pending>,
) -> Result<Option<Window>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let targets = targets(tx, state, task).await?;
    let target = |id: &str| targets.get(id).copied();
    let timeout_due = timers_of(tx, execution_id, &task.uid)
        .await?
        .into_iter()
        .find(|timer| timer.slot == Slot::Timeout)
        .map(|timer| timer.due);
    let mut checked = marks(tx, scope, "related").await?;
    let before = checked.clone();
    let waiting = Waiting {
        task,
        start,
        timeout_due,
    };
    let window = if task.state == TaskState::Planned {
        let retimed = retime::retime(waiting, &target, &mut checked, &state.timeline, now)?;
        events.extend(retimed.events);
        *record = retimed.task;
        if let Some(wake) = retimed.wake {
            wake_at(tx, execution_id, scope, &task.uid, wake).await?;
        }
        Some(retimed.window)
    } else {
        events.extend(retime::check(
            waiting,
            &target,
            &mut checked,
            &state.timeline,
            now,
        )?);
        None
    };
    for index in checked.difference(&before) {
        mark(tx, execution_id, scope, &format!("related/{index}")).await?;
    }
    Ok(window)
}

/// What is known of the latest execution of each item of `task`'s task
/// plan execution, by item id.
async fn targets(
    tx: &mut PgConnection,
    state: &State,
    task: &TaskExecution,
) -> Result<BTreeMap<String, Target>, ExecutorError> {
    let mut latest: BTreeMap<&str, &TaskExecution> = BTreeMap::new();
    for (other, _) in state.tasks() {
        if other.plan_execution != task.plan_execution {
            continue;
        }
        let entry = latest.entry(other.item_id.as_str()).or_insert(other);
        if other.execution_number > entry.execution_number {
            *entry = other;
        }
    }
    let mut targets = BTreeMap::new();
    for (item_id, other) in latest {
        let timers = timers_of(tx, state.work_plan.execution_id, &other.uid).await?;
        let earliest = other
            .earliest_start
            .as_deref()
            .map(arm::instant)
            .transpose()?;
        let planned = state
            .specs(&other.plan_execution, item_id)
            .and_then(|specs| retime::planned_start(&specs, &timers, earliest));
        targets.insert(item_id.to_owned(), Target::of(other, planned)?);
    }
    Ok(targets)
}

/// Arms the timer that wakes the task `uid` at its `earliest_start`, in
/// place of one that has not fired.
async fn wake_at(
    tx: &mut PgConnection,
    execution_id: Uuid,
    scope: ScopeId,
    uid: &HierObjectId,
    wake: Timer,
) -> Result<(), ExecutorError> {
    let kind = wake.slot.to_string();
    let key = wake.key(uid);
    sqlx::query(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE idempotency_key = $1 AND fired_at IS NULL AND claimed_at IS NULL \
           AND disarmed_at IS NULL \
           AND due_at <> timestamptz 'epoch' + $2 * interval '1 microsecond'",
    )
    .bind(&key)
    .bind(wake.due.as_microsecond())
    .execute(&mut *tx)
    .await?;
    timer::arm(
        tx,
        &NewTimer {
            execution_id,
            scope,
            kind: &kind,
            due_at: wake.due,
            rule: None,
            idempotency_key: &key,
        },
    )
    .await
    .map_err(ExecutorError::Timer)?;
    Ok(())
}

/// The step after the move of `moved`, in its transaction: the
/// `ITEM_EVENT`s it makes occur, a sequential repeat's next iteration, the
/// gates of the waiting tasks of its plan read again, and the exits that
/// waited on its scope settled. Returns the tasks those moved.
pub(crate) async fn after<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let mut more = item_moved(tx, cdr, execution_id, moved, now, recording).await?;
    if ended(&moved.state)? {
        more.extend(iterate(tx, cdr, execution_id, Iterated::from(moved), now, recording).await?);
    }
    // NOTE: PROC 2.0.0 draft, STATE_TRIGGER and EXIT_SPEC: a reached item's exit condition and triggers are evaluated at arming.
    more.extend(Box::pin(conditions::evaluate(tx, execution_id, None, now, recording)).await?);
    more.extend(regate(tx, execution_id, &moved.plan_execution, now, recording).await?);
    settle(tx, execution_id, moved, now, recording).await?;
    Ok(more)
}

/// Reads the gate of every open task of the task plan execution
/// `plan_execution` again, and returns the tasks it enabled.
async fn regate(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    plan_execution: &HierObjectId,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.subject).await?;
    let waiting: Vec<HierObjectId> = state
        .tasks()
        .filter(|(task, _)| &task.plan_execution == plan_execution)
        .filter(|(task, _)| {
            lifecycle::outcome(&task.state).is_ok_and(|outcome| !outcome.is_terminal())
        })
        .map(|(task, _)| task.uid.clone())
        .collect();
    let mut enabled = Vec::new();
    for uid in waiting {
        if let Some(task) = gate(
            tx,
            execution_id,
            &uid,
            Attribution::system(),
            now,
            recording,
        )
        .await?
        {
            enabled.push(task);
        }
    }
    Ok(enabled)
}

/// Lets the `ITEM_EVENT`s occur that the move of `moved` makes occur in
/// every other open item of its task plan execution, when `moved` is the
/// most recent execution of its item.
async fn item_moved<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.subject).await?;
    if !state.latest(moved) {
        return Ok(Vec::new());
    }
    let mut more = Box::pin(until_moved(tx, cdr, &state, moved, now, recording)).await?;
    let state = tx.state(execution_id, recording.subject).await?;
    let mut waiting = Vec::new();
    for (group, row_version) in state.groups() {
        if group.plan_execution == moved.plan_execution && !ended(&group.state)? {
            waiting.push(Record::Group(group.clone(), row_version));
        }
    }
    for (task, _) in state.tasks() {
        if task.plan_execution == moved.plan_execution
            && task.uid != moved.uid
            && !ended(&task.state)?
        {
            waiting.push(Record::Task(task.clone()));
        }
    }
    for record in waiting {
        let Some((_, specs)) = state.specs_of(&record) else {
            continue;
        };
        for slot in events::item_events(&specs, &moved.item_id, &moved.state) {
            match slot {
                Slot::Start(index) => {
                    if let (Record::Task(..), Some(scope)) =
                        (&record, live_scope(tx, execution_id, record.uid()).await?)
                    {
                        mark(tx, execution_id, scope, &format!("start/{index}")).await?;
                    }
                }
                Slot::Exit(index) => {
                    let current = tx.state(execution_id, recording.subject).await?;
                    let Some(fresh) = current.record(execution::uuid(record.uid())?) else {
                        continue;
                    };
                    let gone = match &fresh {
                        Record::Group(group, _) => ended(&group.state)?,
                        Record::Task(task) => ended(&task.state)?,
                        Record::Plan(..) => false,
                    };
                    if gone {
                        continue;
                    }
                    more.extend(
                        exit_item(
                            tx,
                            &current,
                            &fresh,
                            index,
                            None,
                            (Attribution::system(), None),
                            now,
                            recording,
                        )
                        .await?,
                    );
                }
                Slot::Branch(index) => {
                    if let Record::Group(group, _) = &record
                        && group.chosen_branch.is_none()
                    {
                        more.extend(
                            Box::pin(crate::choice::occurred(
                                tx,
                                cdr,
                                execution_id,
                                record.uid(),
                                index,
                                now,
                                recording,
                            ))
                            .await?,
                        );
                    }
                }
                Slot::Timeout | Slot::EarliestStart | Slot::Deferral => {}
            }
        }
    }
    Ok(more)
}

/// Records the `until` that the move of `moved` makes occur, an
/// `ITEM_EVENT`, for each sequential repeat of its task plan execution
/// whose most recent iteration is open, deferred or `moved` itself, in the
/// scope of that iteration, which the repeat's next iteration reads.
///
/// No further iteration starts after it: a deferred repeat ends, and a
/// further iteration still waiting at its gate is cancelled. Returns the
/// tasks those moved.
async fn until_moved<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    state: &State,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let deferrals = deferred_in(tx, state).await?;
    let records: Vec<(Iterated<'_>, &TaskState)> = state
        .items
        .iter()
        .map(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) => (Iterated::from(&**task), &task.state),
            ItemExecution::GroupExecution(group) => (Iterated::from(&**group), &group.state),
        })
        .collect();
    let mut ending = Vec::new();
    let mut waiting = Vec::new();
    for (record, record_state) in &records {
        if record.plan_execution != &moved.plan_execution || record.iteration.is_none() {
            continue;
        }
        let deferral = deferrals.iter().find(|deferral| {
            execution::uuid(record.uid).is_ok_and(|uid| uid == deferral.iteration)
        });
        if ended(record_state)? && record.uid != &moved.uid && deferral.is_none() {
            continue;
        }
        let occurs = phase::plan_item(&state.definition, record.item_id)
            .and_then(phase::repeat_of)
            .filter(|repeat| !repeat.parallel)
            .is_some_and(|repeat| events::until_occurs(repeat, &moved.item_id, &moved.state));
        let latest = records.iter().all(|(other, _)| {
            other.item_id != record.item_id
                || other.plan_execution != record.plan_execution
                || other.parent != record.parent
                || other.iteration <= record.iteration
        });
        if !occurs || !latest {
            continue;
        }
        if let Some(scope) = scope_of(tx, execution_id, record.uid).await? {
            mark(tx, execution_id, scope, UNTIL).await?;
        }
        let place = (record.uid.clone(), record.parent.cloned());
        if let Some(deferral) = deferral {
            ending.push((deferral.clone(), place));
        } else if **record_state == TaskState::Planned
            && record.uid != &moved.uid
            && record.iteration.is_some_and(|number| number > 1)
        {
            // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: `until` is an event after which no further
            // iteration starts, so a further iteration still waiting at its gate never starts.
            waiting.push(place);
        }
    }
    let mut more = Vec::new();
    for (deferral, (_, parent)) in ending {
        end_deferral(tx, execution_id, &deferral).await?;
        more.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution: &moved.plan_execution,
                    parent: parent.as_ref(),
                },
                now,
                recording,
            )
            .await?,
        );
    }
    for (uid, parent) in waiting {
        let current = tx.state(execution_id, recording.subject).await?;
        more.extend(
            crate::advance::close(tx, execution_id, &current, &[uid], now, recording).await?,
        );
        more.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution: &moved.plan_execution,
                    parent: parent.as_ref(),
                },
                now,
                recording,
            )
            .await?,
        );
    }
    Ok(more)
}

/// The mark of a sequential repeat's `until` that is no timer event.
const UNTIL: &str = "until";

/// The mark of a sequential repeat whose next iteration its unknown
/// `until_condition` defers, in the scope of the iteration that ended.
const DEFERRED: &str = "deferred";

/// An iteration of a sequential repeat that ended: a task's or a group's
/// execution.
struct Iterated<'a> {
    uid: &'a HierObjectId,
    item_id: &'a str,
    plan_execution: &'a HierObjectId,
    parent: Option<&'a HierObjectId>,
    iteration: Option<i32>,
    start_time: Option<&'a Iso8601DateTime>,
    earliest_start: Option<&'a Iso8601DateTime>,
    end_time: Option<&'a Iso8601DateTime>,
}

impl<'a> From<&'a TaskExecution> for Iterated<'a> {
    fn from(task: &'a TaskExecution) -> Self {
        Self {
            uid: &task.uid,
            item_id: &task.item_id,
            plan_execution: &task.plan_execution,
            parent: task.parent.as_ref(),
            iteration: task.iteration,
            start_time: task.start_time.as_deref(),
            earliest_start: task.earliest_start.as_deref(),
            end_time: task.end_time.as_deref(),
        }
    }
}

impl<'a> From<&'a ItemExecution> for Iterated<'a> {
    fn from(record: &'a ItemExecution) -> Self {
        match record {
            ItemExecution::TaskExecution(task) => Self::from(&**task),
            ItemExecution::GroupExecution(group) => Self::from(&**group),
        }
    }
}

impl<'a> From<&'a GroupExecution> for Iterated<'a> {
    fn from(group: &'a GroupExecution) -> Self {
        Self {
            uid: &group.uid,
            item_id: &group.item_id,
            plan_execution: &group.plan_execution,
            parent: group.parent.as_ref(),
            iteration: group.iteration,
            start_time: group.start_time.as_deref(),
            earliest_start: group.earliest_start.as_deref(),
            end_time: group.end_time.as_deref(),
        }
    }
}

/// Creates the next iteration of a sequential repeat whose iteration, the
/// group execution `group`, ended by its aggregate state.
///
/// The new iteration is created `planned` with its timers and the one that
/// wakes it at its gate, so it moves no task.
///
/// # Errors
///
/// As [`fire`].
pub async fn iterate_group<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    group: &GroupExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    iterate(tx, cdr, execution_id, Iterated::from(group), now, recording).await
}

/// Creates the next iteration of the sequential repeat whose iteration
/// `moved` just ended, with its timers and the one that wakes it at its
/// gate.
async fn iterate<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: Iterated<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let Some(number) = moved.iteration else {
        return Ok(Vec::new());
    };
    let state = tx.state(execution_id, recording.subject).await?;
    let Some(item) = phase::plan_item(&state.definition, moved.item_id) else {
        return Ok(Vec::new());
    };
    let Some(repeat) = phase::repeat_of(item).filter(|repeat| !repeat.parallel) else {
        return Ok(Vec::new());
    };
    let bounds = bounds(tx, &state, repeat, &moved, recording).await?;
    let last = last_iteration(tx, &state, &moved, number, now, recording).await?;
    let caller = service(recording)?;
    let at = Header::new(now, Attribution::system()).time().clone();
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let mut mint = minter()?;
    let next = sequential::next(
        &Ended {
            item,
            task_definitions: &state.task_definitions,
            place: Place {
                plan_execution: moved.plan_execution,
                parent: moved.parent,
            },
            last: last.0,
            reached: last.1,
            bounds,
            timeline: &state.timeline,
            appointments: &NoAppointments,
            act: &act,
            now,
        },
        &mut mint,
    )
    .map_err(|error| ExecutorError::Sequential(Box::new(error)))?;
    let mut next = match next {
        Next::Iteration(next) => *next,
        Next::Deferred => {
            defer(tx, &state, &moved, recording).await?;
            return Ok(Vec::new());
        }
        Next::Ends(_) => return Ok(Vec::new()),
    };
    let bound = resolve(
        tx,
        cdr,
        &state,
        &mut next.reached,
        Resolving {
            execution_id,
            act: &act,
            now,
            recording,
        },
        &mut mint,
    )
    .await?;
    let ended_tasks = ended_on_reach(&next.reached)?;
    let mut created_events = std::mem::take(&mut next.reached.events);
    let mut armed = arm::stamp(
        &mut next.reached,
        &mut created_events,
        arm::Plans {
            known: &state.plan_records(),
            started: &[],
        },
        &state.definition,
        now.timestamp(),
        &state.timeline,
        &NoAppointments,
    )?;
    let (record, wake) = next.wake;
    match armed.iter_mut().find(|armed| armed.record == record) {
        Some(found) => found.timers.push(wake),
        None => armed.push(RecordTimers {
            record,
            timers: vec![wake],
            branches: Vec::new(),
        }),
    }
    let items: Vec<ItemExecution> = next
        .reached
        .groups
        .into_iter()
        .map(ItemExecution::from)
        .chain(next.reached.tasks.into_iter().map(ItemExecution::from))
        .collect();
    let mut events = pending(created_events)?;
    events.extend(next.events);
    create(tx, execution_id, &items, &bound, events, recording).await?;
    arm_timers(tx, execution_id, &armed).await?;
    Ok(ended_tasks)
}

/// A sequential repeat whose next iteration its unknown `until_condition`
/// defers, while the scope enclosing its ended iteration is live.
#[derive(Debug, Clone)]
pub(crate) struct Deferral {
    /// The iteration that ended.
    pub(crate) iteration: Uuid,
    /// Its scope, left, which holds the mark.
    scope: ScopeId,
    /// The live scope that encloses it, which holds the deferral's timer.
    enclosing: ScopeId,
}

/// The deferrals of `execution_id` whose enclosing scope is live, in the
/// order they were recorded.
async fn deferrals(
    tx: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<Deferral>, ExecutorError> {
    let rows: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT s.record_uid, o.scope_id, e.scope_id FROM occurrence o \
         JOIN scope s ON s.scope_id = o.scope_id \
         JOIN scope e ON e.scope_id = s.enclosing_scope \
         WHERE o.execution_id = $1 AND o.mark = $2 AND e.left_at_seq IS NULL \
         ORDER BY o.occurred_at, s.record_uid",
    )
    .bind(execution_id)
    .bind(DEFERRED)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(iteration, scope, enclosing)| Deferral {
            iteration,
            scope: ScopeId(scope),
            enclosing: ScopeId(enclosing),
        })
        .collect())
}

/// The deferrals of the execution of `state`, none when no record of it
/// iterates.
async fn deferred_in(tx: &mut PgConnection, state: &State) -> Result<Vec<Deferral>, ExecutorError> {
    if !state.iterates() {
        return Ok(Vec::new());
    }
    deferrals(tx, state.work_plan.execution_id).await
}

/// The ended iterations of the execution of `state` whose repeat is
/// deferred, which keep their repeated item open in its group's aggregate.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when the read fails.
pub(crate) async fn deferred(
    tx: &mut PgConnection,
    state: &State,
) -> Result<Vec<HierObjectId>, ExecutorError> {
    Ok(deferred_in(tx, state)
        .await?
        .into_iter()
        .map(|deferral| HierObjectId::from(deferral.iteration))
        .collect())
}

/// The key of the timer that ends the deferral of the iteration `uid`.
fn deferral_key(uid: &HierObjectId) -> String {
    format!("{}/{}", uid.value(), Slot::Deferral)
}

/// Records that the iteration `moved` ended with its next iteration
/// deferred, and arms, in the live scope that encloses it, the timer that
/// ends the deferral at the timeout the iteration was armed with.
async fn defer(
    tx: &mut PgConnection,
    state: &State,
    moved: &Iterated<'_>,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let scope = scope_of(tx, execution_id, moved.uid)
        .await?
        .ok_or(ExecutionError::Inconsistent)?;
    mark(tx, execution_id, scope, DEFERRED).await?;
    let enclosing: Option<Uuid> = sqlx::query_scalar(
        "SELECT e.scope_id FROM scope s JOIN scope e ON e.scope_id = s.enclosing_scope \
         WHERE s.scope_id = $1 AND e.left_at_seq IS NULL",
    )
    .bind(scope.0)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(enclosing) = enclosing else {
        return Ok(());
    };
    let reached = crate::rearm::reached(tx, execution_id, recording.subject)
        .await
        .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    let reached = reached
        .get(&execution::uuid(moved.uid)?)
        .copied()
        .ok_or(ExecutionError::Inconsistent)?;
    let Some(due) = deferral_due(
        &state.definition,
        state.plan_id(moved.plan_execution),
        moved.item_id,
        reached,
        &state.timeline,
    )?
    else {
        return Ok(());
    };
    let kind = Slot::Deferral.to_string();
    let key = deferral_key(moved.uid);
    timer::arm(
        tx,
        &NewTimer {
            execution_id,
            scope: ScopeId(enclosing),
            kind: &kind,
            due_at: due,
            rule: None,
            idempotency_key: &key,
        },
    )
    .await
    .map_err(ExecutorError::Timer)?;
    Ok(())
}

/// The instant a deferral of an iteration of `item_id`, of the task plan
/// `plan_id`, reached at `reached` ends: the timeout the iteration was
/// armed with, or `None` when the item has none.
///
/// # Errors
///
/// Returns an [`ArmError`] for a timeout that does not compute.
pub(crate) fn deferral_due(
    definition: &WorkPlan,
    plan_id: Option<&str>,
    item_id: &str,
    reached: Timestamp,
    timeline: &Timeline,
) -> Result<Option<Timestamp>, ArmError> {
    let Some(specs) = plan_id.and_then(|plan_id| Specs::find(definition, plan_id, item_id)) else {
        return Ok(None);
    };
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: unknown defers the iteration until it is known or the
    // item's timeout fires, which TIMEOUT_SPEC counts from the reach of the iteration's execution.
    Ok(arm::arm(
        &Specs {
            start: None,
            exit: None,
            ..specs
        },
        reached,
        timeline,
        &NoAppointments,
    )?
    .due_time)
}

/// Ends `deferral`: its mark is removed and its timer disarmed.
async fn end_deferral(
    tx: &mut PgConnection,
    execution_id: Uuid,
    deferral: &Deferral,
) -> Result<(), ExecutorError> {
    sqlx::query("DELETE FROM occurrence WHERE scope_id = $1 AND mark = $2")
        .bind(deferral.scope.0)
        .bind(DEFERRED)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE execution_id = $1 AND scope_id = $2 AND idempotency_key = $3 \
           AND fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL",
    )
    .bind(execution_id)
    .bind(deferral.enclosing.0)
    .bind(deferral_key(&HierObjectId::from(deferral.iteration)))
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The iteration `uid` of `state`, a task's or a group's execution.
fn iteration_of(state: &State, uid: Uuid) -> Result<ItemExecution, ExecutorError> {
    let uid = HierObjectId::from(uid);
    state
        .items
        .iter()
        .map(|stored| &stored.record)
        .find(|record| match record {
            ItemExecution::TaskExecution(task) => task.uid == uid,
            ItemExecution::GroupExecution(group) => group.uid == uid,
        })
        .cloned()
        .ok_or_else(|| ExecutionError::Inconsistent.into())
}

/// Applies the deferral timer `due`: the deferral it ends is recorded as
/// fired and ended, and the repeated item ends as its iterations stand.
async fn deferral_fired<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    due: &DueTimer,
    recording: Recording<'_>,
    now: &ZonedDateTime,
) -> Result<Fired, ExecutorError> {
    let execution_id = due.execution_id;
    let iteration = due
        .idempotency_key
        .strip_suffix(&format!("/{}", Slot::Deferral))
        .and_then(|uid| uid.parse::<Uuid>().ok())
        .ok_or(ExecutionError::Inconsistent)?;
    let deferral = deferrals(tx, execution_id)
        .await?
        .into_iter()
        .find(|deferral| deferral.iteration == iteration)
        .ok_or(ExecutionError::Inconsistent)?;
    let state = tx.state(execution_id, recording.subject).await?;
    let record = iteration_of(&state, iteration)?;
    let ended = Iterated::from(&record);
    let fired_event = arm::fired(ended.uid, ended.item_id, now)?;
    write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
    end_deferral(tx, execution_id, &deferral).await?;
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC and TIMEOUT_SPEC: the timeout ends the deferral, and
    // with no further iteration the repeated item ends as its last iteration ended.
    let moved = crate::advance::after(
        tx,
        cdr,
        execution_id,
        Place {
            plan_execution: ended.plan_execution,
            parent: ended.parent,
        },
        now,
        recording,
    )
    .await?;
    Ok(Fired {
        item_id: ended.item_id.to_owned(),
        slot: Slot::Deferral.to_string(),
        moved: crate::executor::after_moves(tx, cdr, execution_id, moved, now, recording).await?,
        notify: None,
    })
}

/// Re-evaluates the deferred `until_condition`s that read `variable` once
/// its value changed, or every one when `variable` is `None`, and returns
/// how many tasks moved.
///
/// Each deferred sequential repeat of `execution_id` whose condition reads
/// the variable is evaluated in the caller's transaction, and each that is
/// now known resumes: `True`
/// ends the repeat, `False` or an absent-driven result creates the next
/// iteration, and unknown keeps it deferred (PROC 2.0.0 draft, `REPEAT_SPEC`
/// and "Data requirements and change detection").
///
/// # Errors
///
/// Returns [`ExecutorError::Until`] for a condition that cannot be
/// evaluated, and another [`ExecutorError`] for a step the engine refuses
/// or a read or write that fails; the caller rolls `tx` back.
pub async fn reevaluate<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    execution_id: Uuid,
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    reevaluate_in(
        &mut Unit::new(tx),
        cdr,
        execution_id,
        variable,
        now,
        recording,
    )
    .await
}

/// Runs [`reevaluate`] in the unit `tx`.
async fn reevaluate_in<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let mut moved = Vec::new();
    for deferral in deferrals(tx, execution_id).await? {
        let state = tx.state(execution_id, recording.subject).await?;
        // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while it is
        // suspended the engine evaluates no until_condition.
        if state.work_plan.record.status != ExecutionStatus::Active {
            break;
        }
        let record = iteration_of(&state, deferral.iteration)?;
        let ended = Iterated::from(&record);
        let Some(repeat) = phase::plan_item(&state.definition, ended.item_id)
            .and_then(phase::repeat_of)
            .filter(|repeat| !repeat.parallel)
        else {
            continue;
        };
        let stored = execution::values(tx, execution_id, recording.subject).await?;
        let values = read_by(&state, ended.parent, &stored);
        let known = match variable {
            Some(variable) => until::reevaluate(&state.definition, repeat, variable, &values),
            None => until::evaluate(&state.definition, repeat, &values).map(Some),
        }
        .map_err(|error| ExecutorError::Until(Box::new(error)))?;
        if matches!(
            known,
            None | Some(UntilCondition::Unknown | UntilCondition::NotSet)
        ) {
            continue;
        }
        end_deferral(tx, execution_id, &deferral).await?;
        moved.extend(
            iterate(
                tx,
                cdr,
                execution_id,
                Iterated::from(&record),
                now,
                recording,
            )
            .await?,
        );
        moved.extend(regate(tx, execution_id, ended.plan_execution, now, recording).await?);
        moved.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution: ended.plan_execution,
                    parent: ended.parent,
                },
                now,
                recording,
            )
            .await?,
        );
    }
    // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a change re-evaluates the choices waiting on it as well.
    moved.extend(
        Box::pin(crate::choice::settle_open(
            tx,
            cdr,
            execution_id,
            now,
            recording,
        ))
        .await?,
    );
    // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a change re-evaluates the exit conditions, triggers and preconditions that read it.
    moved.extend(
        Box::pin(conditions::evaluate(
            tx,
            execution_id,
            variable,
            now,
            recording,
        ))
        .await?,
    );
    let state = tx.state(execution_id, recording.subject).await?;
    if conditions::any_armed(&state.definition) {
        for plan in &conditions::gated_by(&state, variable)? {
            moved.extend(regate(tx, execution_id, plan, now, recording).await?);
        }
    }
    crate::executor::after_moves(tx, cdr, execution_id, moved, now, recording).await
}

/// The open plan, group and task executions of `state`.
fn open_records(state: &State) -> Result<Vec<Record>, ExecutorError> {
    let mut records = Vec::new();
    for plan in &state.plans {
        if matches!(
            plan.record.status,
            ExecutionStatus::Active | ExecutionStatus::Suspended
        ) {
            records.push(Record::Plan(plan.record.clone(), plan.row_version));
        }
    }
    for (group, row_version) in state.groups() {
        if !ended(&group.state)? {
            records.push(Record::Group(group.clone(), row_version));
        }
    }
    for (task, _) in state.tasks() {
        if !ended(&task.state)? {
            records.push(Record::Task(task.clone()));
        }
    }
    Ok(records)
}

/// One `notify` of an execution: the notification's kind and who posts it.
#[derive(Debug, Clone, Copy)]
pub struct Notification<'a> {
    /// The notification kind.
    pub kind: &'a openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText,
    /// Who posts it, as the deployment knows the caller.
    pub poster: events::Poster<'a>,
    /// The caller, the event's `source` and `actor`.
    pub attribution: &'a Attribution,
    /// The coded reason the caller gave.
    pub reason: Option<&'a openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText>,
}

/// Runs `notify` on the execution `execution_id` in one transaction and
/// returns the history head and how many tasks moved (PROC 2.0.0 draft,
/// "Task operations", `notify`, and `NOTIFICATION_EVENT`).
///
/// The notification is recorded as `notification_received`, and every
/// armed `NOTIFICATION_EVENT` of its kind in an open item occurs: a start
/// event is marked in its task's scope and the gates are read again, and
/// an exit ends its item's scope. While the execution is suspended an exit
/// is not evaluated ("Aggregate state", Suspending an execution). A
/// `from.party` expression is not evaluated, so an event that names one
/// admits no poster.
///
/// # Errors
///
/// Returns [`ExecutorError::Notify`] when an item waits for the kind and
/// no event of it admits the poster, and another [`ExecutorError`] when a
/// read or write fails; nothing is then stored.
pub async fn notify<C: CdrPort + Sync>(
    pool: &sqlx::PgPool,
    cdr: &C,
    execution_id: Uuid,
    notification: Notification<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(Head, usize), ExecutorError> {
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(execution_id, recording.subject).await?;
    let records = open_records(&state)?;
    let waiting: Vec<events::Waiting<'_>> = records
        .iter()
        .filter_map(|record| {
            state
                .specs_of(record)
                .map(|(item_id, specs)| events::Waiting {
                    record: record.uid(),
                    item_id,
                    specs,
                    party: None,
                })
        })
        .collect();
    let notified = events::notify(
        notification.kind,
        &notification.poster,
        notification.attribution.clone(),
        notification.reason,
        &waiting,
        now,
    )?;
    let head = write(
        &mut unit,
        execution_id,
        &[],
        &[],
        vec![notified.event],
        recording,
    )
    .await?;
    let active = state.work_plan.record.status == ExecutionStatus::Active;
    let mut moved = Vec::new();
    for (uid, _, slot) in &notified.occurred {
        let Some(record) = records.iter().find(|record| record.uid() == uid) else {
            continue;
        };
        match slot {
            Slot::Start(index) => {
                if let (Record::Task(..), Some(scope)) =
                    (record, live_scope(&mut unit, execution_id, uid).await?)
                {
                    mark(&mut unit, execution_id, scope, &format!("start/{index}")).await?;
                }
            }
            // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while it is suspended the engine evaluates no exit.
            Slot::Exit(index) if active => {
                let attribution = notification.attribution.clone();
                moved.extend(
                    notified_exit(
                        &mut unit,
                        (execution_id, uid),
                        *index,
                        attribution,
                        now,
                        recording,
                    )
                    .await?,
                );
            }
            Slot::Branch(index) if active => {
                moved.extend(
                    Box::pin(crate::choice::occurred(
                        &mut unit,
                        cdr,
                        execution_id,
                        uid,
                        *index,
                        now,
                        recording,
                    ))
                    .await?,
                );
            }
            Slot::Exit(_)
            | Slot::Timeout
            | Slot::EarliestStart
            | Slot::Deferral
            | Slot::Branch(_) => {}
        }
    }
    for plan in active_plans(&state) {
        moved.extend(regate(&mut unit, execution_id, &plan, now, recording).await?);
    }
    let count =
        crate::executor::after_moves(&mut unit, cdr, execution_id, moved, now, recording).await?;
    let head = crate::history::last(&mut unit, execution_id)
        .await
        .map_err(ExecutionError::from)?
        .unwrap_or(head);
    tx.commit().await?;
    Ok((head, count))
}

/// The task plan executions of `state` that are active.
fn active_plans(state: &State) -> Vec<HierObjectId> {
    state
        .plans
        .iter()
        .filter(|plan| plan.record.status == ExecutionStatus::Active)
        .map(|plan| plan.record.uid.clone())
        .collect()
}

/// Lets the notified exit at `index` of the record `uid` of the execution
/// end its item, unless the record has ended since.
async fn notified_exit(
    tx: &mut Unit<'_>,
    (execution_id, uid): (Uuid, &HierObjectId),
    index: usize,
    attribution: Attribution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let current = tx.state(execution_id, recording.subject).await?;
    let Some(fresh) = current.record(execution::uuid(uid)?) else {
        return Ok(Vec::new());
    };
    let gone = match &fresh {
        Record::Group(group, _) => ended(&group.state)?,
        Record::Task(task) => ended(&task.state)?,
        Record::Plan(..) => false,
    };
    if gone {
        return Ok(Vec::new());
    }
    exit_item(
        tx,
        &current,
        &fresh,
        index,
        None,
        (attribution, None),
        now,
        recording,
    )
    .await
}

/// Lets the engine do once what a suspension of `execution_id` held back,
/// now that it is active again, and returns how many tasks moved: each
/// reached task whose gate is open is enabled, each open group takes its
/// aggregate state and reaches its next member, and each deferred
/// `until_condition` is evaluated (PROC 2.0.0 draft, "Aggregate state",
/// Suspending an execution).
///
/// # Errors
///
/// As [`reevaluate`].
pub(crate) async fn wake<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let state = tx.state(execution_id, recording.subject).await?;
    let mut plans = Vec::new();
    for plan in &state.plans {
        if matches!(
            plan.record.status,
            ExecutionStatus::Active | ExecutionStatus::Suspended
        ) {
            plans.push(plan.record.uid.clone());
        }
    }
    let mut groups = Vec::new();
    for (group, _) in state.groups() {
        if !ended(&group.state)? {
            groups.push((group.uid.clone(), group.plan_execution.clone()));
        }
    }
    let mut moved = Vec::new();
    for plan in &plans {
        moved.extend(regate(tx, execution_id, plan, now, recording).await?);
    }
    for (group, plan_execution) in &groups {
        moved.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution,
                    parent: Some(group),
                },
                now,
                recording,
            )
            .await?,
        );
    }
    moved.extend(
        Box::pin(crate::choice::settle_open(
            tx,
            cdr,
            execution_id,
            now,
            recording,
        ))
        .await?,
    );
    let count = crate::executor::after_moves(tx, cdr, execution_id, moved, now, recording).await?;
    let more = Box::pin(reevaluate_in(tx, cdr, execution_id, None, now, recording)).await?;
    Ok(count.saturating_add(more))
}

/// The timers that end the deferrals of `execution_id`, each with the live
/// scope it is armed in, as a recovery after a restore arms them again.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when a read fails or a timeout does not
/// compute.
pub(crate) async fn deferral_timers(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Vec<(ScopeId, HierObjectId, Timer)>, ExecutorError> {
    let deferrals = deferrals(tx, execution_id).await?;
    if deferrals.is_empty() {
        return Ok(Vec::new());
    }
    let state = tx.state(execution_id, key).await?;
    let reached = crate::rearm::reached(tx, execution_id, key)
        .await
        .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    let mut timers = Vec::new();
    for deferral in deferrals {
        let record = iteration_of(&state, deferral.iteration)?;
        let ended = Iterated::from(&record);
        let at = reached
            .get(&deferral.iteration)
            .copied()
            .ok_or(ExecutionError::Inconsistent)?;
        if let Some(due) = deferral_due(
            &state.definition,
            state.plan_id(ended.plan_execution),
            ended.item_id,
            at,
            &state.timeline,
        )? {
            timers.push((
                deferral.enclosing,
                ended.uid.clone(),
                Timer {
                    slot: Slot::Deferral,
                    due,
                },
            ));
        }
    }
    Ok(timers)
}

/// The repeat's own events and conditions after the iteration `moved`:
/// whether its `until` occurred, and its `until_condition` evaluated.
async fn bounds(
    tx: &mut Unit<'_>,
    state: &State,
    repeat: &RepeatSpec,
    moved: &Iterated<'_>,
    recording: Recording<'_>,
) -> Result<Bounds, ExecutorError> {
    Ok(Bounds {
        until_occurred: match scope_of(tx, state.work_plan.execution_id, moved.uid).await? {
            Some(scope) => occurred(tx, scope, UNTIL).await?,
            None => false,
        },
        until_condition: until_condition(tx, state, repeat, moved, recording).await?,
    })
}

/// `repeat`'s `until_condition` evaluated over the values the iteration
/// `moved` reads: for each variable, its value in the nearest enclosing
/// item execution that holds one, else the execution's own.
async fn until_condition(
    tx: &mut PgConnection,
    state: &State,
    repeat: &RepeatSpec,
    moved: &Iterated<'_>,
    recording: Recording<'_>,
) -> Result<UntilCondition, ExecutorError> {
    if repeat.until_condition.is_none() {
        return Ok(UntilCondition::NotSet);
    }
    let stored = execution::values(tx, state.work_plan.execution_id, recording.subject).await?;
    let values = read_by(state, moved.parent, &stored);
    until::evaluate(&state.definition, repeat, &values)
        .map_err(|error| ExecutorError::Until(Box::new(error)))
}

/// The values of `stored` an item execution under `parent` reads: for each
/// variable, its value in the nearest enclosing item execution that holds
/// one, else the execution's own.
pub(crate) fn read_by<'v>(
    state: &State,
    parent: Option<&HierObjectId>,
    stored: &'v [ContextValue],
) -> Vec<&'v ContextValue> {
    let enclosing = enclosing(state, parent);
    // NOTE: PROC 2.0.0 draft, CONTEXT_VALUE.scope: a value bound per instance or read against a
    // focused item belongs to that item execution, so the nearest enclosing one is read.
    let mut chosen: BTreeMap<&str, (usize, &ContextValue)> = BTreeMap::new();
    for value in stored {
        let rank = match &value.scope {
            None => enclosing.len(),
            Some(scope) => match enclosing.iter().position(|uid| *uid == scope) {
                Some(rank) => rank,
                None => continue,
            },
        };
        if chosen
            .get(value.variable.as_str())
            .is_none_or(|(held, _)| rank < *held)
        {
            chosen.insert(&value.variable, (rank, value));
        }
    }
    chosen.into_values().map(|(_, value)| value).collect()
}

/// The group executions that enclose `parent`, `parent` first.
fn enclosing<'a>(state: &'a State, parent: Option<&'a HierObjectId>) -> Vec<&'a HierObjectId> {
    let mut chain = Vec::new();
    let mut current = parent;
    while let Some(uid) = current
        && chain.len() < state.items.len()
    {
        chain.push(uid);
        current = state
            .groups()
            .find(|(group, _)| &group.uid == uid)
            .and_then(|(group, _)| group.parent.as_ref());
    }
    chain
}

/// The iteration `moved` as it ended, and the instant its repeated item
/// was first reached.
async fn last_iteration(
    tx: &mut PgConnection,
    state: &State,
    moved: &Iterated<'_>,
    number: i32,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(Iteration, Timestamp), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let created = crate::rearm::reached(tx, execution_id, recording.subject)
        .await
        .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    let read = |value: Option<&Iso8601DateTime>| value.map(arm::instant).transpose();
    let end = read(moved.end_time)?.unwrap_or(now.timestamp());
    let own = created.get(&execution::uuid(moved.uid)?).copied();
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC, Iterations: an iteration that never started counts
    // from its gate, the `earliest_start` it was created with, else from its creation.
    let start = read(moved.start_time)?
        .or(read(moved.earliest_start)?)
        .or(own)
        .unwrap_or(end);
    let mut first = own.unwrap_or(end);
    for stored in &state.items {
        let (uid, item_id, plan_execution) = match &stored.record {
            ItemExecution::TaskExecution(task) => (&task.uid, &task.item_id, &task.plan_execution),
            ItemExecution::GroupExecution(group) => {
                (&group.uid, &group.item_id, &group.plan_execution)
            }
        };
        if item_id == moved.item_id
            && plan_execution == moved.plan_execution
            && let Some(at) = created.get(&execution::uuid(uid)?)
        {
            first = first.min(*at);
        }
    }
    Ok((Iteration { number, start, end }, first))
}

/// Resolves, through `cdr`, what a reach after a move creates that only
/// the CDR resolves, as activation does: the instances of each parallel
/// repeat `reached` holds, from `instances` or `max_count`, and the focus
/// of each execution it holds, failing one whose patient's EHR does not
/// resolve (PROC 2.0.0 draft, `REPEAT_SPEC` Iterations and "Group
/// subjects"). Returns the `CONTEXT_VALUE`s that bind each instance's
/// `instance_variable`.
///
/// # Errors
///
/// Returns [`ExecutorError::Reach`] for a repeat or a focus that cannot be
/// resolved, and another [`ExecutorError`] when a read fails.
pub(crate) async fn resolve<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    state: &State,
    reached: &mut Reached,
    reach: Resolving<'_>,
    mint: &mut (dyn FnMut() -> HierObjectId + Send),
) -> Result<Vec<ContextValue>, ExecutorError> {
    if reached.parallel.is_empty() && reached.tasks.is_empty() && reached.groups.is_empty() {
        return Ok(Vec::new());
    }
    let stored = execution::values(tx, reach.execution_id, reach.recording.subject).await?;
    let values = crate::executor::supplied(&stored);
    let bound = instances::reached(
        cdr,
        &state.definition,
        &values,
        reached,
        instances::Reach {
            work_plan_execution: &state.work_plan.record.uid,
            act: reach.act,
            task_definitions: &state.task_definitions,
            now: reach.now,
        },
        mint,
    )
    .await
    .map_err(|error| ExecutorError::Reach(Box::new(error)))?;
    focus::reached(cdr, &state.definition, &values, reached, reach.now)
        .await
        .map_err(|error| ExecutorError::Reach(Box::new(error)))?;
    Ok(bound)
}

/// The reach [`resolve`] completes.
#[derive(Clone, Copy)]
pub(crate) struct Resolving<'a> {
    /// The work plan execution.
    pub(crate) execution_id: Uuid,
    /// Who reaches, as the reach records it.
    pub(crate) act: &'a Act<'a>,
    /// When.
    pub(crate) now: &'a ZonedDateTime,
    /// How the reach is recorded.
    pub(crate) recording: Recording<'a>,
}

/// Writes the executions a reach after a move created, `items`, with the
/// instance values `values` and `events`.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when the write fails.
pub(crate) async fn create(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    items: &[ItemExecution],
    values: &[ContextValue],
    events: Vec<Pending>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let change = Change {
        work_plan: None,
        plans: Vec::new(),
        items: items.iter().map(Write::New).collect(),
        values: values.iter().collect(),
    };
    tx.write(execution_id, &change, events, recording).await
}

/// The tasks `reached` holds that the reach ended, such as one whose
/// focus did not resolve, for the caller to run the step after a move on.
pub(crate) fn ended_on_reach(reached: &Reached) -> Result<Vec<TaskExecution>, ExecutorError> {
    let mut ended_tasks = Vec::new();
    for task in &reached.tasks {
        if ended(&task.state)? {
            ended_tasks.push(task.clone());
        }
    }
    Ok(ended_tasks)
}

/// The caller FerroTASK creates a record as when no person asked for it:
/// its service identity, named by its `client_id` as the CDR names it.
pub(crate) fn service(recording: Recording<'_>) -> Result<Caller, ExecutorError> {
    // NOTE: docs/architecture.md section 9.5: the service identity is named by its client_id, as
    // the committer is; no specification governs this: our own design.
    let client_id = recording.service.ok_or(ExecutorError::NoServiceIdentity)?;
    Ok(Caller {
        source: Source::Service,
        actor: PartyProxy::PartyIdentified(
            PartyIdentifiedData {
                external_ref: None,
                name: Some(client_id.to_owned()),
                identifiers: None,
            }
            .into(),
        ),
    })
}

/// Settles every exit that waited on open work once its scope has none:
/// a group or a plan takes the exit's outcome, and an exited task that
/// `moved` ended records its `exited` event.
async fn settle(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let state = tx.state(execution_id, recording.subject).await?;
    if !conditions::any_item(&state.definition, |specs| specs.exit.is_some()) {
        return Ok(());
    }
    let waiting: Vec<(Uuid, String, Uuid)> = sqlx::query_as(
        "SELECT o.scope_id, o.mark, s.record_uid FROM occurrence o \
         JOIN scope s ON s.scope_id = o.scope_id \
         WHERE o.execution_id = $1 AND o.mark LIKE 'exit/%' ORDER BY o.occurred_at, o.mark",
    )
    .bind(execution_id)
    .fetch_all(&mut **tx)
    .await?;
    for (scope, mark, record_uid) in waiting {
        let state = tx.state(execution_id, recording.subject).await?;
        let Some(record) = state.record(record_uid) else {
            continue;
        };
        let outcome = state
            .specs_of(&record)
            .and_then(|(_, specs)| specs.exit)
            .map(|spec| spec.outcome.clone())
            .ok_or(ExecutorError::NotInDefinition)?;
        let (item, mut plans, mut items) = match &record {
            Record::Task(task) if task.uid == moved.uid && ended(&task.state)? => {
                (Exited::Task(task), Vec::new(), Vec::new())
            }
            Record::Group(group, _) if state.open_in(&record)?.is_empty() => {
                (Exited::Group(group), Vec::new(), Vec::new())
            }
            Record::Plan(plan, _) if state.open_in(&record)?.is_empty() => {
                (Exited::Plan(plan), Vec::new(), Vec::new())
            }
            Record::Task(..) | Record::Group(..) | Record::Plan(..) => continue,
        };
        let settled = exit::settle(item, &outcome, now)
            .map_err(|error| ExecutorError::Exit(Box::new(error)))?;
        match (settled.item, &record) {
            (SettledItem::Group(group), Record::Group(_, row_version)) => {
                items.push((ItemExecution::from(group), Some(*row_version)));
            }
            (SettledItem::Plan(plan), Record::Plan(_, row_version)) => {
                plans.push((plan, *row_version));
            }
            _ => {}
        }
        sqlx::query("DELETE FROM occurrence WHERE scope_id = $1 AND mark = $2")
            .bind(scope)
            .bind(&mark)
            .execute(&mut **tx)
            .await?;
        write(tx, execution_id, &plans, &items, settled.events, recording).await?;
    }
    Ok(())
}
