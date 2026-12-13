// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timing steps of the TP cases: the timers a reached item arms, and a
//! `tick` that moves the injected clock to its `at` and fires every armed
//! timer due by then in due order, as a scheduler does after a restart.
//!
//! A timer of an item that has ended is disarmed and never fires. A start
//! timer counts as its event occurring and opens the task's gate when every
//! other condition holds; an earliest-start timer reads the gate again; a
//! timeout applies its outcome to the open tasks of its item; an exit
//! timer exits its group. After every move the relative timing of each
//! waiting task is read again. The case format is our own: no
//! specification governs it.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::arm::events::{self as plan_events, Poster};
use ferrotask_engine::arm::related::Window;
use ferrotask_engine::arm::retime::{self, Target, Waiting};
use ferrotask_engine::arm::timeout::{self, Notified, Timeout};
use ferrotask_engine::arm::{
    self, Appointments, Gate, NoAppointments, Slot, Specs, Timeline, Timer, instant,
};
use ferrotask_engine::execution::{Act, Caller, OpenTask, Source, Work};
use ferrotask_engine::history::{Attribution, Header, Pending};
use ferrotask_engine::lifecycle::{self, Commits, Task, WorkedBy};
use ferrotask_engine::phase::Reached;
use ferrotask_engine::phase::{Place, plan_item, repeat_of};
use ferrotask_engine::repeat::sequential::{self, Bounds, Ended, Iteration, Next, UntilCondition};
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::Value;

use super::{Run, ended, exit_group, now, records_outcome, within};

/// One armed timer of a record.
struct Armed {
    record: HierObjectId,
    item: String,
    timer: Timer,
    fired: bool,
}

/// The timing state of a run.
#[derive(Default)]
pub(super) struct Timing {
    armed: Vec<Armed>,
    occurred: BTreeMap<String, BTreeSet<usize>>,
    checked: BTreeMap<String, BTreeSet<usize>>,
    structure: Vec<Value>,
    fired: Vec<Value>,
    notified: Vec<Value>,
    reached: BTreeMap<String, Timestamp>,
    appointments: BTreeMap<(String, String), Timestamp>,
}

/// The appointments the case's scheduling system holds, by the
/// appointment's expression and point.
#[derive(Debug)]
struct Scheduled(BTreeMap<(String, String), Timestamp>);

/// The text of an appointment's expression, which names it in a case.
fn appointment_key(event: &AppointmentEvent) -> Option<String> {
    event.appointment.expression.clone()
}

impl Appointments for Scheduled {
    fn point(&self, event: &AppointmentEvent) -> Option<Timestamp> {
        let key = appointment_key(event)?;
        self.0.get(&(key, event.point.as_str().to_owned())).copied()
    }
}

/// A person's task facts, as every task of a case is.
const PERSON: Task = Task {
    worked_by: WorkedBy::Person,
    commits: Commits::NotToEhr,
};

fn timeline(run: &Run) -> Result<Timeline, String> {
    Timeline::of(run.execution.as_ref().ok_or("no execution")?).map_err(|e| e.to_string())
}

fn plan_id(run: &Run, plan_execution: &HierObjectId) -> Option<String> {
    run.plans
        .iter()
        .find(|plan| &plan.uid == plan_execution)
        .map(|plan| plan.plan_id.clone())
}

/// Arms the timers of what an activation reached.
pub(super) fn reached(
    run: &mut Run,
    plan: &WorkPlan,
    execution: &WorkPlanExecution,
    reached: &mut Reached,
    events: &mut [Pending],
    plans: &[TaskPlanExecution],
) -> Result<(), String> {
    let timeline = Timeline::of(execution).map_err(|e| e.to_string())?;
    let at = instant(
        execution
            .activation_time
            .as_deref()
            .ok_or("not activated")?,
    )
    .map_err(|e| e.to_string())?;
    let scheduled = Scheduled(run.timing.appointments.clone());
    let armed = arm::stamp(
        reached,
        events,
        arm::Plans {
            known: plans,
            started: plans,
        },
        plan,
        at,
        &timeline,
        &scheduled,
    )
    .map_err(|e| e.to_string())?;
    for uid in reached
        .tasks
        .iter()
        .map(|task| &task.uid)
        .chain(reached.groups.iter().map(|group| &group.uid))
    {
        run.timing.reached.insert(uid.value().to_owned(), at);
    }
    let item_of = |uid: &HierObjectId| {
        plans
            .iter()
            .find(|plan| &plan.uid == uid)
            .map(|plan| plan.plan_id.clone())
            .or_else(|| {
                reached
                    .groups
                    .iter()
                    .find(|group| &group.uid == uid)
                    .map(|group| group.item_id.clone())
            })
            .or_else(|| {
                reached
                    .tasks
                    .iter()
                    .find(|task| &task.uid == uid)
                    .map(|task| task.item_id.clone())
            })
    };
    for record in armed {
        let item = item_of(&record.record).ok_or("an armed record was not reached")?;
        for timer in record.timers {
            run.timing.armed.push(Armed {
                record: record.record.clone(),
                item: item.clone(),
                timer,
                fired: false,
            });
        }
    }
    Ok(())
}

/// Sets the start or end time a performer's move gives `task`.
pub(super) fn stamp_move(
    task: &mut TaskExecution,
    verb: &TaskTransition,
    to: &TaskState,
    now: &ZonedDateTime,
) {
    let time = Header::new(now, Attribution::system()).time().clone();
    if *verb == TaskTransition::Commence {
        task.start_time = Some(Box::new(time.clone()));
    }
    if lifecycle::outcome(to).is_ok_and(lifecycle::Outcome::is_terminal) {
        task.end_time = Some(Box::new(time));
    }
}

/// Whether the record `uid` is still open, so its timers are armed.
fn open(run: &Run, uid: &HierObjectId) -> bool {
    let live = |state: &TaskState| lifecycle::outcome(state).is_ok_and(|o| !o.is_terminal());
    run.tasks
        .iter()
        .find(|task| &task.uid == uid)
        .map(|task| live(&task.state))
        .or_else(|| {
            run.groups
                .iter()
                .find(|group| &group.uid == uid)
                .map(|group| live(&group.state))
        })
        .unwrap_or_else(|| run.plans.iter().any(|plan| &plan.uid == uid))
}

/// The occurrences of the history, kept as `[kind, item, instant]`, with
/// the creation of each later iteration as `["created", item,
/// earliest_start]`.
fn record_events(run: &mut Run, events: &[Pending]) {
    for pending in events {
        match pending.event() {
            ExecutionEvent::OccurrenceEvent(event) => {
                let instant = event
                    .instant
                    .as_deref()
                    .and_then(|value| instant(value).ok())
                    .map(|value| Value::from(value.to_string()));
                run.timing.structure.push(serde_json::json!([
                    event.kind.as_str(),
                    event.item_id,
                    instant
                ]));
            }
            event => {
                let Some(change) = ferrotask_engine::history::change(event) else {
                    continue;
                };
                let later = change
                    .get("iteration")
                    .and_then(Value::as_i64)
                    .is_some_and(|iteration| iteration > 1);
                if let (true, Some(item), Some(earliest)) = (
                    later && change.contains_key("plan_execution"),
                    change.get("item_id"),
                    change.get("earliest_start"),
                ) {
                    let earliest = serde_json::from_value(earliest.clone())
                        .ok()
                        .and_then(|value| instant(&value).ok())
                        .map(|value| Value::from(value.to_string()));
                    run.timing
                        .structure
                        .push(serde_json::json!(["created", item, earliest]));
                }
            }
        }
    }
}

/// Runs a `tick` step: every live timer due by the step's `at` fires, in
/// due order.
pub(super) fn tick(run: &mut Run, step: &Value) -> Result<Value, String> {
    let now = now(step)?;
    run.timing.fired.clear();
    loop {
        let due = run
            .timing
            .armed
            .iter()
            .enumerate()
            .filter(|(_, armed)| !armed.fired && armed.timer.due <= now.timestamp())
            .filter(|(_, armed)| open(run, &armed.record))
            .min_by_key(|(_, armed)| armed.timer.due)
            .map(|(index, _)| index);
        let Some(index) = due else {
            break;
        };
        let armed = &mut run.timing.armed[index];
        armed.fired = true;
        let (record, item, timer) = (armed.record.clone(), armed.item.clone(), armed.timer);
        run.timing.fired.push(serde_json::json!([
            item,
            timer.slot.to_string(),
            timer.due.to_string()
        ]));
        let fired = arm::fired(&record, &item, &now).map_err(|e| e.to_string())?;
        record_events(run, &[fired]);
        if let Some(error) = fire(run, &record, &item, timer.slot, &now)? {
            return Ok(serde_json::json!({ "error": error }));
        }
        moved(run, &now)?;
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// The effect of the timer `slot` of the record `uid` of item `item`.
fn fire(
    run: &mut Run,
    uid: &HierObjectId,
    item: &str,
    slot: Slot,
    now: &ZonedDateTime,
) -> Result<Option<String>, String> {
    match slot {
        Slot::Start(index) => {
            run.timing
                .occurred
                .entry(uid.value().to_owned())
                .or_default()
                .insert(index);
            gate(run, uid, Attribution::timer(), now)?;
        }
        Slot::EarliestStart => gate(run, uid, Attribution::timer(), now)?,
        Slot::Exit(_) => return exit_group(run, item, Attribution::timer(), now),
        Slot::Timeout => return timed_out(run, uid, item, now),
        Slot::Deferral => return Err("no case defers a sequential repeat".to_owned()),
        Slot::Branch(_) => return Err("no case arms an event choice's branch".to_owned()),
    }
    Ok(None)
}

/// Applies the timeout of the record `uid` to the open tasks of its item.
fn timed_out(
    run: &mut Run,
    uid: &HierObjectId,
    item: &str,
    now: &ZonedDateTime,
) -> Result<Option<String>, String> {
    let plan = run.plan.clone().ok_or("no plan")?;
    let execution = run.execution.clone().ok_or("no execution")?;
    let (plan_execution, group) = if let Some(task) = run.tasks.iter().find(|task| &task.uid == uid)
    {
        (task.plan_execution.clone(), None)
    } else {
        let group = run
            .groups
            .iter()
            .find(|group| &group.uid == uid)
            .ok_or("a timeout of no record")?;
        (group.plan_execution.clone(), Some(group.uid.clone()))
    };
    let plan_id = plan_id(run, &plan_execution).ok_or("no plan execution")?;
    let specs = Specs::find(&plan, &plan_id, item).ok_or("no item")?;
    let spec = specs.timeout.ok_or("the item has no timeout")?;
    let scope_tasks: Vec<TaskExecution> = run
        .tasks
        .iter()
        .filter(|task| match &group {
            Some(group) => within(run, task, group),
            None => &task.uid == uid,
        })
        .filter(|task| lifecycle::outcome(&task.state).is_ok_and(|o| !o.is_terminal()))
        .cloned()
        .collect();
    let scope: Vec<OpenTask<'_>> = scope_tasks
        .iter()
        .map(|execution| OpenTask {
            execution,
            work: Work::Person,
            commits: Commits::NotToEhr,
        })
        .collect();
    let mut next = run.next_uid;
    let applied = timeout::apply(
        &Timeout {
            spec,
            scope: &scope,
            work_plan_execution: &execution.uid,
            now,
        },
        &mut || {
            next += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    );
    run.next_uid = next;
    let done = match applied {
        Ok(done) => done,
        Err(error) => return Ok(Some(error.to_string())),
    };
    if let Some(notified) = done.notify {
        let to = match notified {
            Notified::Performers(_) => "performers",
            Notified::Owners => "owners",
        };
        run.timing.notified.push(serde_json::json!([item, to]));
    }
    record_events(run, &done.events);
    run.holds.extend(done.holds);
    for moved in done.tasks {
        let uid = moved.uid.clone();
        if let Some(task) = run.tasks.iter_mut().find(|task| task.uid == moved.uid) {
            *task = moved;
        }
        ended(run, &uid)?;
    }
    Ok(None)
}

/// The window of the waiting task `task`, read again at `now`, with its
/// record updated.
fn retimed(
    run: &mut Run,
    task: &TaskExecution,
    now: &ZonedDateTime,
) -> Result<Option<Window>, String> {
    let plan = run.plan.clone().ok_or("no plan")?;
    let plan_id = plan_id(run, &task.plan_execution).ok_or("no plan execution")?;
    let Some(specs) = Specs::find(&plan, &plan_id, &task.item_id) else {
        return Ok(None);
    };
    let Some(start) = specs.start else {
        return Ok(None);
    };
    let timeline = timeline(run)?;
    let timeout_due = run
        .timing
        .armed
        .iter()
        .find(|armed| armed.record == task.uid && armed.timer.slot == Slot::Timeout)
        .map(|armed| armed.timer.due);
    let targets: BTreeMap<String, Target> = run
        .tasks
        .iter()
        .filter(|other| other.plan_execution == task.plan_execution)
        .map(|other| {
            let timers: Vec<Timer> = run
                .timing
                .armed
                .iter()
                .filter(|armed| armed.record == other.uid)
                .map(|armed| armed.timer)
                .collect();
            let earliest = other
                .earliest_start
                .as_deref()
                .map(instant)
                .transpose()
                .map_err(|e| e.to_string())?;
            let planned = Specs::find(&plan, &plan_id, &other.item_id)
                .and_then(|specs| retime::planned_start(&specs, &timers, earliest));
            let target = Target::of(other, planned).map_err(|e| e.to_string())?;
            Ok((other.item_id.clone(), target))
        })
        .collect::<Result<_, String>>()?;
    let mut checked = run
        .timing
        .checked
        .remove(task.uid.value())
        .unwrap_or_default();
    let waiting = Waiting {
        task,
        start,
        timeout_due,
    };
    let target = |id: &str| targets.get(id).copied();
    if task.state != TaskState::Planned {
        let events = retime::check(waiting, &target, &mut checked, &timeline, now)
            .map_err(|e| e.to_string())?;
        run.timing
            .checked
            .insert(task.uid.value().to_owned(), checked);
        record_events(run, &events);
        return Ok(None);
    }
    let retimed = retime::retime(waiting, &target, &mut checked, &timeline, now)
        .map_err(|e| e.to_string())?;
    run.timing
        .checked
        .insert(task.uid.value().to_owned(), checked);
    record_events(run, &retimed.events);
    if let Some(wake) = retimed.wake {
        run.timing.armed.retain(|armed| {
            !(armed.record == task.uid && armed.timer.slot == Slot::EarliestStart && !armed.fired)
        });
        run.timing.armed.push(Armed {
            record: task.uid.clone(),
            item: task.item_id.clone(),
            timer: wake,
            fired: false,
        });
    }
    if let Some(record) = run.tasks.iter_mut().find(|other| other.uid == task.uid) {
        *record = retimed.task;
    }
    Ok(Some(retimed.window))
}

/// Opens the gate of the `planned` task `uid` when every condition holds.
fn gate(
    run: &mut Run,
    uid: &HierObjectId,
    attribution: Attribution,
    now: &ZonedDateTime,
) -> Result<(), String> {
    let Some(task) = run.tasks.iter().find(|task| &task.uid == uid).cloned() else {
        return Ok(());
    };
    let earliest = task
        .earliest_start
        .as_deref()
        .map(instant)
        .transpose()
        .map_err(|e| e.to_string())?;
    let window = match (retimed(run, &task, now)?, earliest) {
        (Some(Window::Checked) | None, Some(earliest)) if task.state == TaskState::Planned => {
            Window::Bounds {
                earliest_start: Some(earliest),
                due_time: None,
            }
        }
        (Some(window), _) => window,
        (None, _) => return Ok(()),
    };
    let plan = run.plan.clone().ok_or("no plan")?;
    let plan_id = plan_id(run, &task.plan_execution).ok_or("no plan execution")?;
    let start = Specs::find(&plan, &plan_id, &task.item_id).and_then(|specs| specs.start);
    let occurred = run
        .timing
        .occurred
        .get(uid.value())
        .cloned()
        .unwrap_or_default();
    let gate = Gate {
        start,
        occurred: &occurred,
        preconditions: start.is_some_and(|start| start.preconditions.is_none()),
        window,
    };
    if !gate.open(now.timestamp()) {
        return Ok(());
    }
    let task = run
        .tasks
        .iter()
        .find(|task| &task.uid == uid)
        .cloned()
        .ok_or("no task")?;
    let (enabled, event) =
        arm::enable(&task, PERSON, attribution, now).map_err(|e| e.to_string())?;
    record_events(run, &[event]);
    if let Some(record) = run.tasks.iter_mut().find(|other| other.uid == *uid) {
        *record = enabled;
    }
    Ok(())
}

/// Creates the next iteration of the sequential repeat whose iteration
/// `uid` just ended, as `repeat::sequential::next` gives.
pub(super) fn iterate(
    run: &mut Run,
    uid: &HierObjectId,
    now: &ZonedDateTime,
) -> Result<(), String> {
    let Some(task) = run.tasks.iter().find(|task| &task.uid == uid).cloned() else {
        return Ok(());
    };
    let (Some(number), true) = (
        task.iteration,
        lifecycle::outcome(&task.state).is_ok_and(lifecycle::Outcome::is_terminal),
    ) else {
        return Ok(());
    };
    let plan = run.plan.clone().ok_or("no plan")?;
    let Some(item) = plan_item(&plan, &task.item_id) else {
        return Ok(());
    };
    if repeat_of(item).is_none_or(|repeat| repeat.parallel == Some(true)) {
        return Ok(());
    }
    let execution = run.execution.clone().ok_or("no execution")?;
    let timeline = Timeline::of(&execution).map_err(|e| e.to_string())?;
    let read = |value: Option<&Iso8601DateTime>| value.map(instant).transpose();
    let end = read(task.end_time.as_deref())
        .map_err(|e| e.to_string())?
        .unwrap_or(now.timestamp());
    let start = read(task.start_time.as_deref())
        .map_err(|e| e.to_string())?
        .unwrap_or(end);
    let reached = read(execution.activation_time.as_deref())
        .map_err(|e| e.to_string())?
        .ok_or("not activated")?;
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Header::new(now, Attribution::system()).time().clone();
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let mut next_uid = run.next_uid;
    let next = sequential::next(
        &Ended {
            item,
            task_definitions: &[],
            place: Place {
                plan_execution: &task.plan_execution,
                parent: task.parent.as_ref(),
            },
            last: Iteration { number, start, end },
            reached,
            bounds: Bounds {
                until_occurred: false,
                until_condition: UntilCondition::NotSet,
            },
            timeline: &timeline,
            appointments: &NoAppointments,
            act: &act,
            now,
        },
        &mut || {
            next_uid += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next_uid:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    )
    .map_err(|e| e.to_string())?;
    run.next_uid = next_uid;
    if let Next::Iteration(next) = next {
        record_events(run, &next.events);
        let (record, timer) = next.wake;
        run.timing.armed.push(Armed {
            record,
            item: task.item_id.clone(),
            timer,
            fired: false,
        });
        run.groups.extend(next.reached.groups);
        run.tasks.extend(next.reached.tasks);
    }
    Ok(())
}

/// Reads the relative timing of every waiting task again after a move.
pub(super) fn moved(run: &mut Run, now: &ZonedDateTime) -> Result<(), String> {
    let waiting: Vec<HierObjectId> = run
        .tasks
        .iter()
        .filter(|task| lifecycle::outcome(&task.state).is_ok_and(|o| !o.is_terminal()))
        .map(|task| task.uid.clone())
        .collect();
    for uid in waiting {
        gate(run, &uid, Attribution::system(), now)?;
    }
    Ok(())
}

fn utc(value: Option<&Iso8601DateTime>) -> Value {
    value
        .and_then(|value| instant(value).ok())
        .map_or(Value::Null, |value: Timestamp| {
            Value::from(value.to_string())
        })
}

/// The timing lists a step's `expect` asks to see.
pub(super) fn lists(run: &Run, expect: &Value, got: &mut serde_json::Map<String, Value>) {
    if expect.get("timers").is_some() {
        let mut timers: Vec<Value> = run
            .timing
            .armed
            .iter()
            .filter(|armed| !armed.fired && open(run, &armed.record))
            .map(|armed| {
                serde_json::json!([
                    armed.item,
                    armed.timer.slot.to_string(),
                    armed.timer.due.to_string()
                ])
            })
            .collect();
        timers.sort_by_key(ToString::to_string);
        got.insert("timers".to_owned(), Value::Array(timers));
    }
    if expect.get("fired").is_some() {
        got.insert("fired".to_owned(), Value::Array(run.timing.fired.clone()));
    }
    if expect.get("timing").is_some() {
        let mut timing: Vec<Value> = run
            .tasks
            .iter()
            .filter(|task| task.earliest_start.is_some() || task.due_time.is_some())
            .map(|task| {
                serde_json::json!([
                    task.item_id,
                    utc(task.earliest_start.as_deref()),
                    utc(task.due_time.as_deref())
                ])
            })
            .collect();
        timing.sort_by_key(ToString::to_string);
        got.insert("timing".to_owned(), Value::Array(timing));
    }
    if expect.get("structure").is_some() {
        got.insert(
            "structure".to_owned(),
            Value::Array(run.timing.structure.clone()),
        );
    }
    if expect.get("notified").is_some() {
        got.insert(
            "notified".to_owned(),
            Value::Array(run.timing.notified.clone()),
        );
    }
}

/// The timing members of the item of the record `task`.
fn specs_of<'a>(run: &Run, plan: &'a WorkPlan, task: &TaskExecution) -> Option<Specs<'a>> {
    let plan_id = plan_id(run, &task.plan_execution)?;
    Specs::find(plan, &plan_id, &task.item_id)
}

/// Lets the slots `slots` of the open task `uid` occur: a start event
/// counts toward its gate, and an exit event of a group exits it.
fn occur(
    run: &mut Run,
    uid: &HierObjectId,
    slots: &[Slot],
    attribution: &Attribution,
    now: &ZonedDateTime,
) -> Result<Option<String>, String> {
    for slot in slots {
        match *slot {
            Slot::Start(index) => {
                run.timing
                    .occurred
                    .entry(uid.value().to_owned())
                    .or_default()
                    .insert(index);
            }
            Slot::Exit(_) => {
                let item = run
                    .groups
                    .iter()
                    .find(|group| &group.uid == uid)
                    .map(|group| group.item_id.clone())
                    .ok_or("an exit event of a case is armed on a group")?;
                if let Some(error) = exit_group(run, &item, attribution.clone(), now)? {
                    return Ok(Some(error));
                }
            }
            Slot::Timeout | Slot::EarliestStart | Slot::Deferral | Slot::Branch(_) => {}
        }
    }
    if slots.iter().any(|slot| matches!(slot, Slot::Start(_))) {
        gate(run, uid, attribution.clone(), now)?;
    }
    Ok(None)
}

fn open_tasks(run: &Run) -> Vec<TaskExecution> {
    run.tasks
        .iter()
        .filter(|task| lifecycle::outcome(&task.state).is_ok_and(|o| !o.is_terminal()))
        .cloned()
        .collect()
}

/// Lets the `ITEM_EVENT`s occur that the move of the task `uid` into its
/// state makes occur, in every other open task of its task plan
/// execution, when `uid` is the most recent execution of its item.
pub(super) fn item_moved(
    run: &mut Run,
    uid: &HierObjectId,
    now: &ZonedDateTime,
) -> Result<(), String> {
    let Some(moved) = run.tasks.iter().find(|task| &task.uid == uid).cloned() else {
        return Ok(());
    };
    let latest = run
        .tasks
        .iter()
        .filter(|task| task.item_id == moved.item_id && task.plan_execution == moved.plan_execution)
        .map(|task| task.execution_number)
        .max();
    if latest != Some(moved.execution_number) {
        return Ok(());
    }
    let plan = run.plan.clone().ok_or("no plan")?;
    for waiting in open_tasks(run) {
        if waiting.uid == moved.uid || waiting.plan_execution != moved.plan_execution {
            continue;
        }
        let Some(specs) = specs_of(run, &plan, &waiting) else {
            continue;
        };
        let slots = plan_events::item_events(&specs, &moved.item_id, &moved.state);
        occur(run, &waiting.uid, &slots, &Attribution::system(), now)?;
    }
    Ok(())
}

/// Arms the timers of the task `uid`, reached now by a retry, and lets
/// each of its `ITEM_EVENT`s occur whose item already is in one of its
/// states.
pub(super) fn armed_at(
    run: &mut Run,
    uid: &HierObjectId,
    now: &ZonedDateTime,
) -> Result<(), String> {
    let plan = run.plan.clone().ok_or("no plan")?;
    let task = run
        .tasks
        .iter()
        .find(|task| &task.uid == uid)
        .cloned()
        .ok_or("no task")?;
    let Some(specs) = specs_of(run, &plan, &task) else {
        return Ok(());
    };
    run.timing
        .reached
        .insert(uid.value().to_owned(), now.timestamp());
    let timeline = timeline(run)?;
    let scheduled = Scheduled(run.timing.appointments.clone());
    let armed =
        arm::arm(&specs, now.timestamp(), &timeline, &scheduled).map_err(|e| e.to_string())?;
    for timer in armed.timers {
        run.timing.armed.push(Armed {
            record: uid.clone(),
            item: task.item_id.clone(),
            timer,
            fired: false,
        });
    }
    let latest = |item_id: &str| {
        run.tasks
            .iter()
            .filter(|other| other.item_id == item_id && other.plan_execution == task.plan_execution)
            .max_by_key(|other| other.execution_number)
            .map(|other| other.state.clone())
    };
    let slots = plan_events::at_arming(&specs, &latest);
    occur(run, uid, &slots, &Attribution::system(), now)?;
    Ok(())
}

fn coded(value: &Value) -> Result<DvCodedText, String> {
    serde_json::from_value(serde_json::json!({
        "_type": "DV_CODED_TEXT",
        "value": value["value"],
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": value["terminology"]},
            "code_string": value["code"]
        }
    }))
    .map_err(|e| e.to_string())
}

/// Runs a `notify` step: a notification of the step's `kind` by a person
/// holding its `roles`.
pub(super) fn notify(run: &mut Run, step: &Value) -> Result<Value, String> {
    let now = now(step)?;
    let kind = coded(&step["kind"])?;
    let roles = step["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(coded)
        .collect::<Result<Vec<_>, String>>()?;
    let plan = run.plan.clone().ok_or("no plan")?;
    let open = open_tasks(run);
    let waiting: Vec<plan_events::Waiting<'_>> = open
        .iter()
        .filter_map(|task| {
            Some(plan_events::Waiting {
                record: &task.uid,
                item_id: &task.item_id,
                specs: specs_of(run, &plan, task)?,
                party: None,
            })
        })
        .collect();
    let attribution = Attribution::new(
        EventSource::Notification,
        Some(PartyProxy::PartySelf(PartySelf { external_ref: None })),
    )
    .map_err(|e| e.to_string())?;
    let notified = match plan_events::notify(
        &kind,
        &Poster {
            roles: &roles,
            function: None,
            location: None,
            organisation: None,
            party: None,
        },
        attribution.clone(),
        None,
        &waiting,
        &now,
    ) {
        Ok(notified) => notified,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    record_events(run, &[notified.event]);
    for (record, _, slot) in notified.occurred {
        if let Some(error) = occur(run, &record, &[slot], &attribution, &now)? {
            return Ok(serde_json::json!({ "error": error }));
        }
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// Runs an `appointment` step: the scheduling system moves the
/// appointment the step names to its `start` and `end`, and every timer of
/// an open task that waits for a point of it is armed again.
pub(super) fn appointment(run: &mut Run, step: &Value) -> Result<Value, String> {
    let name = step["appointment"]
        .as_str()
        .ok_or("an appointment step names it")?;
    for point in ["start", "end"] {
        if let Some(at) = step[point].as_str() {
            let at: Timestamp = at.parse().map_err(|e: jiff::Error| e.to_string())?;
            run.timing
                .appointments
                .insert((name.to_owned(), point.to_owned()), at);
        }
    }
    if run
        .execution
        .as_ref()
        .is_none_or(|execution| execution.timeline_origin.is_none())
    {
        return Ok(serde_json::json!({}));
    }
    let plan = run.plan.clone().ok_or("no plan")?;
    let timeline = timeline(run)?;
    let scheduled = Scheduled(run.timing.appointments.clone());
    for task in open_tasks(run) {
        let (Some(specs), Some(reached)) = (
            specs_of(run, &plan, &task),
            run.timing.reached.get(task.uid.value()).copied(),
        ) else {
            continue;
        };
        let moved =
            plan_events::appointment_moved(&specs, reached, &timeline, &scheduled, &|event| {
                appointment_key(event).as_deref() == Some(name)
            })
            .map_err(|e| e.to_string())?;
        for timer in moved {
            run.timing.armed.retain(|armed| {
                !(armed.record == task.uid && armed.timer.slot == timer.slot && !armed.fired)
            });
            run.timing.armed.push(Armed {
                record: task.uid.clone(),
                item: task.item_id.clone(),
                timer,
                fired: false,
            });
        }
    }
    Ok(records_outcome(run, &step["expect"]))
}
