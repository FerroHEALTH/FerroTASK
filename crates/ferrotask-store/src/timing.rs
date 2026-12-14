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
mod deferral;
pub mod fire;
mod gate;
pub mod notify;
pub(crate) mod priority;
pub mod repeat;

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::arm::{Slot, Specs, Timer, events};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::{Act, Caller, OpenTask, Source, Work};
use ferrotask_engine::exit::{self, Exited, SettledItem};
use ferrotask_engine::focus;
use ferrotask_engine::history::{Attribution, Pending};
use ferrotask_engine::lifecycle::{self, Task};
use ferrotask_engine::perform;
use ferrotask_engine::phase::{self, Reached};
use ferrotask_engine::repeat::instances;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::artefact::ArtefactError;
use crate::execution::{self, Change, ExecutionError, Write};
use crate::executor::ExecutorError;
use crate::history::Head;
use crate::scope::{self, ScopeId};
use crate::transition::Recording;
use crate::unit::{State, Unit};
use fire::exit_item;
use gate::regate;
use repeat::{Iterated, iterate, until_moved};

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

/// The record a timer or an exit belongs to.
#[derive(Debug, Clone)]
enum Record {
    Plan(TaskPlanExecution, i64),
    Group(GroupExecution, i64),
    Task(TaskExecution),
}

/// A [`Record`] borrowed from the state, cloned only when it is kept.
#[derive(Debug, Clone, Copy)]
enum Held<'a> {
    Plan(&'a TaskPlanExecution, i64),
    Group(&'a GroupExecution, i64),
    Task(&'a TaskExecution),
}

impl Held<'_> {
    fn to_owned(self) -> Record {
        match self {
            Self::Plan(plan, row_version) => Record::Plan(plan.clone(), row_version),
            Self::Group(group, row_version) => Record::Group(group.clone(), row_version),
            Self::Task(task) => Record::Task(task.clone()),
        }
    }
}

impl Record {
    fn held(&self) -> Held<'_> {
        match self {
            Self::Plan(plan, row_version) => Held::Plan(plan, *row_version),
            Self::Group(group, row_version) => Held::Group(group, *row_version),
            Self::Task(task) => Held::Task(task),
        }
    }

    fn uid(&self) -> &HierObjectId {
        match self {
            Self::Plan(plan, _) => &plan.uid,
            Self::Group(group, _) => &group.uid,
            Self::Task(task) => &task.uid,
        }
    }
}

impl State {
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
    fn specs_of<'a>(&'a self, record: Held<'a>) -> Option<(&'a str, Specs<'a>)> {
        match record {
            Held::Plan(plan, _) => self
                .definition
                .plans
                .iter()
                .find(|spec| spec.id == plan.plan_id)
                .map(|spec| (plan.plan_id.as_str(), Specs::of_plan(spec))),
            // NOTE: PROC 2.0.0 draft, CHOICE_GROUP: a decided event choice waits for no branch's event.
            Held::Group(group, _) => self
                .specs(&group.plan_execution, &group.item_id)
                .map(|specs| Specs {
                    branches: specs.branches.filter(|_| group.chosen_branch.is_none()),
                    ..specs
                })
                .map(|specs| (group.item_id.as_str(), specs)),
            Held::Task(task) => self
                .specs(&task.plan_execution, &task.item_id)
                .map(|specs| (task.item_id.as_str(), specs)),
        }
    }

    pub(crate) fn specs(&self, plan_execution: &HierObjectId, item_id: &str) -> Option<Specs<'_>> {
        let plan_id = self.plan_id(plan_execution)?;
        Specs::find(&self.definition, plan_id, item_id)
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

/// The task definitions the tasks of `definitions` refine, from the Task
/// Planning artefacts that declare their complete `DEFINITION_ID`.
///
/// # Errors
///
/// Returns [`ExecutorError::Store`] when the read fails and
/// [`ExecutorError::TaskDefinition`] for one that does not read.
pub async fn task_definitions(
    tx: &mut PgConnection,
    definitions: &[&WorkPlan],
) -> Result<Vec<TaskDefinition>, ExecutorError> {
    let mut named = BTreeSet::new();
    for plan in definitions.iter().flat_map(|definition| &definition.plans) {
        group_refs(&plan.body, &mut named);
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
    let found =
        crate::library::task_definitions(tx, &named)
            .await
            .map_err(|error| match error {
                ArtefactError::Definition(error) => ExecutorError::TaskDefinition(error),
                ArtefactError::Store(error) => ExecutorError::Store(error),
                _ => ExecutorError::Execution(ExecutionError::Inconsistent),
            })?;
    Ok(found
        .iter()
        .map(|definition| TaskDefinition::clone(definition))
        .collect())
}

fn group_refs(group: &TaskGroup, named: &mut BTreeSet<String>) {
    let discretionary = group
        .discretionary_items
        .iter()
        .flatten()
        .map(|discretionary| &*discretionary.item);
    for member in group.members.iter().chain(discretionary) {
        collect_refs(member, named);
    }
}

fn collect_refs(item: &PlanItem, named: &mut BTreeSet<String>) {
    let reference = match item {
        PlanItem::TaskGroup(group) => {
            group_refs(group, named);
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
    let state = tx.state(execution_id, recording.keys()).await?;
    let mut more = item_moved(tx, cdr, &state, moved, now, recording).await?;
    if ended(&moved.state)? {
        more.extend(iterate(tx, cdr, execution_id, Iterated::from(moved), now, recording).await?);
    }
    // NOTE: PROC 2.0.0 draft, STATE_TRIGGER and EXIT_SPEC: a reached item's exit condition and triggers are evaluated at arming.
    more.extend(Box::pin(conditions::evaluate(tx, execution_id, None, now, recording)).await?);
    more.extend(regate(tx, execution_id, &moved.plan_execution, now, recording).await?);
    settle(tx, execution_id, moved, now, recording).await?;
    Ok(more)
}

/// Lets the `ITEM_EVENT`s occur that the move of `moved` makes occur in
/// every other open item of its task plan execution, when `moved` is the
/// most recent execution of its item.
async fn item_moved<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    state: &State,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    if !state.latest(moved) {
        return Ok(Vec::new());
    }
    let mut more = Box::pin(until_moved(tx, cdr, state, moved, now, recording)).await?;
    let state = tx.state(execution_id, recording.keys()).await?;
    let mut open = Vec::new();
    for (group, row_version) in state.groups() {
        if group.plan_execution == moved.plan_execution && !ended(&group.state)? {
            open.push(Held::Group(group, row_version));
        }
    }
    for (task, _) in state.tasks() {
        if task.plan_execution == moved.plan_execution
            && task.uid != moved.uid
            && !ended(&task.state)?
        {
            open.push(Held::Task(task));
        }
    }
    let waiting: Vec<(Record, Vec<Slot>)> = open
        .into_iter()
        .filter_map(|held| {
            let (_, specs) = state.specs_of(held)?;
            let slots = events::item_events(&specs, &moved.item_id, &moved.state);
            (!slots.is_empty()).then(|| (held.to_owned(), slots))
        })
        .collect();
    for (record, slots) in waiting {
        for slot in slots {
            match slot {
                Slot::Start(index) => {
                    if let (Record::Task(..), Some(scope)) =
                        (&record, live_scope(tx, execution_id, record.uid()).await?)
                    {
                        mark(tx, execution_id, scope, &format!("start/{index}")).await?;
                    }
                }
                Slot::Exit(index) => {
                    let current = tx.state(execution_id, recording.keys()).await?;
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
    if !conditions::any_item(
        &tx.state(execution_id, recording.keys()).await?.definition,
        |specs| specs.exit.is_some(),
    ) {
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
        let state = tx.state(execution_id, recording.keys()).await?;
        let Some(record) = state.record(record_uid) else {
            continue;
        };
        let outcome = state
            .specs_of(record.held())
            .and_then(|(_, specs)| specs.exit)
            .map(|spec| spec.outcome.clone().unwrap_or(ExitOutcome::Cancelled))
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

/// The values of `stored` an item execution under `parent` reads: for each
/// variable, its value in the nearest enclosing item execution that holds
/// one, else the execution's own.
pub(crate) fn read_by<'v>(
    state: &State,
    parent: Option<&HierObjectId>,
    stored: &'v [ContextValue],
) -> Vec<&'v ContextValue> {
    let enclosing = state.enclosing(parent);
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
