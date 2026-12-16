// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A timer of a case fired: a timeout's outcome, a retimed timer and a gate
//! opened.

use super::{Armed, PERSON, plan_id, record_events, timeline};
use crate::conformance::Run;
use crate::conformance::exits::{ended, exit_group, within};
use ferrotask_engine::arm::related::Window;
use ferrotask_engine::arm::retime::{self, Target, Waiting};
use ferrotask_engine::arm::timeout::{self, Notified, Timeout};
use ferrotask_engine::arm::{self, Gate, Slot, Specs, Timer, instant};
use ferrotask_engine::execution::{OpenTask, Work};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::{self, Commits};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use std::collections::BTreeMap;

/// The effect of the timer `slot` of the record `uid` of item `item`.
pub(super) fn fire(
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
pub(super) fn gate(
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
