// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The exit, join and hold steps of a case: an exit applied to the open
//! tasks of its scope, a group's join, and a hold acknowledged or expired.

use super::*;

use serde_json::Value;

use ferrotask_engine::execution::{OpenTask, Work};
use ferrotask_engine::exit::{self, Exit, Exited, Settled, SettledItem};
use ferrotask_engine::group::aggregate::{Member, Progress};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::Necessity;
use ferrotask_engine::lifecycle::{
    self, Cause, Commits, EngineMove, Item as LifecycleItem, Task, WorkedBy,
};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::hold::{self, Answerer};
use ferrotask_engine::phase::{plan_item, repeat_of};
use ferrotask_engine::repeat::instances;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;

/// The exit the definition arms on the plan item `item`.
pub(super) fn exit_spec(run: &Run, item: &str) -> Result<ExitSpec, String> {
    fn find<'a>(value: &'a Value, item: &str) -> Option<&'a Value> {
        match value {
            Value::Object(members) => {
                if members.get("id").and_then(Value::as_str) == Some(item) {
                    return members.get("exit");
                }
                members.values().find_map(|value| find(value, item))
            }
            Value::Array(values) => values.iter().find_map(|value| find(value, item)),
            _ => None,
        }
    }
    let plan = serde_json::to_value(run.plan.as_ref().ok_or("exit before create")?)
        .map_err(|e| e.to_string())?;
    let spec = find(&plan, item).ok_or_else(|| format!("{item} arms no exit"))?;
    serde_json::from_value(spec.clone()).map_err(|e| e.to_string())
}

/// Whether the task execution `task` lies within the group execution `group`.
pub(super) fn within(run: &Run, task: &TaskExecution, group: &HierObjectId) -> bool {
    let mut parent = task.parent.as_ref();
    for _ in 0..=run.groups.len() {
        let Some(uid) = parent else {
            return false;
        };
        if uid == group {
            return true;
        }
        parent = run
            .groups
            .iter()
            .find(|candidate| &candidate.uid == uid)
            .and_then(|candidate| candidate.parent.as_ref());
    }
    false
}

/// Runs an `exit` step: the exit the definition arms on the group `item`,
/// triggered by a notification, over the open tasks within it, each a
/// person's.
pub(super) fn exit_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("an exit names its item")?;
    let attribution = Attribution::new(
        EventSource::Notification,
        Some(PartyProxy::PartySelf(PartySelf { external_ref: None })),
    )
    .map_err(|e| e.to_string())?;
    if let Some(error) = exit_group(run, item, attribution, &now(step)?)? {
        return Ok(serde_json::json!({ "error": error }));
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// Applies the exit the definition arms on the group `item`, caused as
/// `attribution` says, at `now`; the engine's refusal when it refuses.
pub(super) fn exit_group(
    run: &mut Run,
    item: &str,
    attribution: Attribution,
    now: &ZonedDateTime,
) -> Result<Option<String>, String> {
    let spec = exit_spec(run, item)?;
    let group = run
        .groups
        .iter()
        .find(|group| group.item_id == item)
        .cloned()
        .ok_or_else(|| format!("no group execution of {item}"))?;
    let execution = run.execution.clone().ok_or("exit before create")?;
    let open: Vec<TaskExecution> = run
        .tasks
        .iter()
        .filter(|task| within(run, task, &group.uid))
        .filter(|task| lifecycle::outcome(&task.state).is_ok_and(|outcome| !outcome.is_terminal()))
        .cloned()
        .collect();
    let scope: Vec<OpenTask<'_>> = open
        .iter()
        .map(|execution| OpenTask {
            execution,
            work: Work::Person,
            commits: Commits::NotToEhr,
        })
        .collect();
    let mut next = run.next_uid;
    let exited = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &execution.uid,
            attribution,
            proposal: None,
            now,
        },
        &mut || {
            next += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    );
    run.next_uid = next;
    let exiting = match exited {
        Ok(exiting) => exiting,
        Err(error) => return Ok(Some(error.to_string())),
    };
    for moved in exiting.tasks {
        if let Some(task) = run.tasks.iter_mut().find(|task| task.uid == moved.uid) {
            *task = moved;
        }
    }
    run.holds.extend(exiting.holds);
    match exiting.settled {
        Some(settled) => settle(run, settled),
        None => run.exits.push(PendingExit {
            group: group.uid.clone(),
            outcome: spec.outcome.unwrap_or(ExitOutcome::Cancelled),
            open: exiting.open,
        }),
    }
    Ok(None)
}

/// Runs a `join` step: the state of the parallel repeat `item` over its
/// instances, each a person's task, cancelling the open instances its end
/// closes that nobody started.
pub(super) fn join_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a join names its item")?;
    let plan = run.plan.clone().ok_or("join before create")?;
    let repeat = plan_item(&plan, item)
        .and_then(repeat_of)
        .cloned()
        .ok_or_else(|| format!("{item} is no repeat"))?;
    let mut instances: Vec<usize> = (0..run.tasks.len())
        .filter(|index| run.tasks[*index].item_id == item)
        .collect();
    instances.sort_by_key(|index| run.tasks[*index].execution_number);
    let members: Vec<Member> = instances
        .iter()
        .map(|index| {
            let task = &run.tasks[*index];
            Member {
                state: task.state.clone(),
                required: Necessity::Required,
                progress: match task.state {
                    TaskState::Planned => Progress::NotEnabled,
                    TaskState::Available => Progress::Enabled,
                    _ => Progress::Started,
                },
                ended_at: Some(i64::from(task.execution_number)),
            }
        })
        .collect();
    let joined = match instances::join(&repeat, &members) {
        Ok(joined) => joined,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    let person = LifecycleItem::Task(Task {
        worked_by: WorkedBy::Person,
        commits: Commits::NotToEhr,
    });
    for closed in joined.close {
        let index = instances[closed];
        let task = &mut run.tasks[index];
        task.state = lifecycle::transition(
            person,
            &task.state,
            &TaskTransition::Cancel,
            &Cause::Engine(EngineMove::JoinCompleted),
        )
        .map_err(|e| e.to_string())?;
    }
    let mut got = records_outcome(run, &step["expect"]);
    if let Value::Object(members) = &mut got {
        members.insert("repeat".to_owned(), Value::from(joined.state.as_str()));
    }
    Ok(got)
}

/// Writes the group an exit settled.
pub(super) fn settle(run: &mut Run, settled: Settled) {
    if let SettledItem::Group(exited) = settled.item
        && let Some(group) = run.groups.iter_mut().find(|group| group.uid == exited.uid)
    {
        *group = exited;
    }
}

/// The task execution `uid` may have ended: its open hold is released,
/// and each exit whose scope has no open task left settles.
pub(super) fn ended(run: &mut Run, uid: &HierObjectId) -> Result<(), String> {
    let terminal = |run: &Run, uid: &HierObjectId| {
        run.tasks.iter().any(|task| {
            &task.uid == uid
                && lifecycle::outcome(&task.state).is_ok_and(lifecycle::Outcome::is_terminal)
        })
    };
    if !terminal(run, uid) {
        return Ok(());
    }
    let now = now(&Value::Null)?;
    for hold in run
        .holds
        .iter_mut()
        .filter(|hold| &hold.task_execution == uid && hold.state == HoldState::Open)
    {
        let released = hold::release(
            hold,
            Stamp {
                sequence: 0,
                now: &now,
            },
        )
        .map_err(|e| e.to_string())?;
        *hold = released.hold;
    }
    let mut pending = std::mem::take(&mut run.exits);
    let mut settled = Vec::new();
    pending.retain(|exit| {
        let done = exit.open.iter().all(|open| terminal(run, open));
        if done {
            settled.push((exit.group.clone(), exit.outcome.clone()));
        }
        !done
    });
    run.exits = pending;
    for (uid, outcome) in settled {
        let group = run
            .groups
            .iter()
            .find(|group| group.uid == uid)
            .cloned()
            .ok_or("no exited group")?;
        let done =
            exit::settle(Exited::Group(&group), &outcome, &now).map_err(|e| e.to_string())?;
        settle(run, done);
    }
    Ok(())
}

/// Runs an `acknowledge_hold` step by the held task's owner, or an
/// `expire_hold` step at the step's `at`, on the open hold of the newest
/// execution of `item`.
pub(super) fn hold_step(run: &mut Run, step: &Value, acknowledge: bool) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("a hold step names its item")?;
    let task = latest(run, item)?.clone();
    let index = run
        .holds
        .iter()
        .position(|hold| hold.task_execution == task.uid && hold.state == HoldState::Open)
        .ok_or_else(|| format!("no open hold on {item}"))?;
    let now = now(step)?;
    let stamp = Stamp {
        sequence: 0,
        now: &now,
    };
    let person = Task {
        worked_by: WorkedBy::Person,
        commits: Commits::NotToEhr,
    };
    let hold = &run.holds[index];
    let result = if acknowledge {
        hold::acknowledge(
            hold,
            Answerer::Owner,
            PartyProxy::PartySelf(PartySelf { external_ref: None }),
            None,
            person,
            &task.state,
            stamp,
        )
    } else {
        hold::expire(hold, person, &task.state, stamp)
    };
    let ended_hold = match result {
        Ok(ended_hold) => ended_hold,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    run.holds[index] = ended_hold.hold;
    if let Some(applied) = ended_hold.applied {
        latest(run, item)?.state = applied.to;
        ended(run, &task.uid)?;
    }
    Ok(records_outcome(run, &step["expect"]))
}
