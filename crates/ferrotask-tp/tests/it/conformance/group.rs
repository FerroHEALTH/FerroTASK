// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The performer's and the group steps of the TP cases: `perform`, a
//! performer's verb with the checks the table leaves to the caller;
//! `aggregate`, a group's state read from its members; `override_choice`,
//! a performer's choice of another branch; and `add_discretionary`, an
//! addition checked against its offer. The case format is our own: no
//! specification governs it.

use ferrotask_engine::execution::Act;
use ferrotask_engine::group::aggregate::{self, Member, Progress, Shape};
use ferrotask_engine::group::{choice, discretionary};
use ferrotask_engine::lifecycle::{
    self, Cause, Commits, Enclosing, EngineMove, Item as LifecycleItem, Necessity, Task, WorkedBy,
};
use ferrotask_engine::perform;
use ferrotask_engine::phase::plan_item;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::Value;

use super::exits::ended;
use super::{Run, latest, now, records_outcome};

/// Runs a `perform` step: a performer's verb on the newest execution of
/// `item` through the task operation `transition` of "Service model", with
/// the step's coded `reason`, so the performer's checks the table leaves to
/// the caller apply (a `start_early` its override allows, no `cancel` of a
/// required task).
pub(super) fn perform_step(run: &mut Run, step: &Value, act: &Act<'_>) -> Result<Value, String> {
    let item = step["item"]
        .as_str()
        .ok_or("a perform step names its item")?;
    let verb: TaskTransition =
        serde_json::from_value(step["verb"].clone()).map_err(|e| e.to_string())?;
    let reason: Option<DvCodedText> = step
        .get("reason")
        .map(|reason| serde_json::from_value(reason.clone()).map_err(|e| e.to_string()))
        .transpose()?;
    let plan = run.plan.clone().ok_or("perform before create")?;
    let work = perform::work_of(&plan, &[], item).ok_or_else(|| format!("{item} is no task"))?;
    let now = now(step)?;
    let task = latest(run, item)?.clone();
    let request = perform::Transition {
        task: &task,
        work: &work,
        verb: &verb,
        entries: Vec::new(),
        rights: perform::Rights::default(),
        act: Act {
            caller: act.caller,
            at: act.at,
            reason: reason.as_ref(),
        },
        comment: None,
        now: &now,
    };
    match perform::transition(&request) {
        Ok(done) => {
            let uid = done.task.uid.clone();
            *latest(run, item)? = done.task;
            ended(run, &uid)?;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(refusal) => Ok(serde_json::json!({ "error": refusal.to_string() })),
    }
}

/// Runs an `aggregate` step: the state of each task group execution
/// `items` names, read from its member executions in the definition's
/// member order by "Aggregate state", with each open member its end closes
/// cancelled as the engine's move.
pub(super) fn aggregate_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let plan = run.plan.clone().ok_or("aggregate before create")?;
    for item in step["items"]
        .as_array()
        .ok_or("an aggregate step lists its items")?
    {
        let item = item.as_str().ok_or("an item is no id")?;
        let definition = match plan_item(&plan, item) {
            Some(PlanItem::TaskGroup(group)) => group,
            Some(_) => return Err(format!("{item} is no task group")),
            None => plan
                .plans
                .iter()
                .map(|task_plan| &task_plan.body)
                .find(|body| body.id == item)
                .ok_or_else(|| format!("{item} is no task group"))?,
        };
        let group = run
            .groups
            .iter()
            .find(|group| group.item_id == item)
            .cloned()
            .ok_or_else(|| format!("no group execution of {item}"))?;
        let mut members = Vec::new();
        let mut closable = Vec::new();
        for (order, member) in definition.members.iter().enumerate() {
            let id = discretionary::item_id(member);
            let required = if plan_required(member) {
                Necessity::Required
            } else {
                Necessity::Optional
            };
            let state = if let Some(task) = run
                .tasks
                .iter()
                .filter(|task| task.item_id == id && task.parent.as_ref() == Some(&group.uid))
                .max_by_key(|task| task.execution_number)
            {
                closable.push(Some(task.uid.clone()));
                task.state.clone()
            } else if let Some(sub) = run
                .groups
                .iter()
                .find(|sub| sub.item_id == id && sub.parent.as_ref() == Some(&group.uid))
            {
                closable.push(None);
                sub.state.clone()
            } else {
                continue;
            };
            let terminal = lifecycle::outcome(&state)
                .map_err(|e| e.to_string())?
                .is_terminal();
            members.push(Member {
                progress: match state {
                    TaskState::Planned => Progress::NotEnabled,
                    TaskState::Available => Progress::Enabled,
                    _ => Progress::Started,
                },
                state,
                required,
                ended_at: terminal.then(|| i64::try_from(order).unwrap_or(i64::MAX)),
            });
        }
        let aggregate = match Shape::of(definition).map_err(|e| e.to_string())? {
            Shape::Sequential => aggregate::sequential(&members),
            Shape::Parallel(join) => aggregate::parallel(join, &members),
        }
        .map_err(|e| e.to_string())?;
        let person = LifecycleItem::Task(Task {
            worked_by: WorkedBy::Person,
            commits: Commits::NotToEhr,
        });
        for index in aggregate.close {
            let Some(Some(uid)) = closable.get(index) else {
                continue;
            };
            if let Some(task) = run.tasks.iter_mut().find(|task| &task.uid == uid) {
                task.state = lifecycle::transition(
                    person,
                    &task.state,
                    &TaskTransition::Cancel,
                    &Cause::Engine(EngineMove::ScopeEnded),
                )
                .map_err(|e| e.to_string())?;
            }
        }
        if let Some(stored) = run.groups.iter_mut().find(|stored| stored.uid == group.uid) {
            stored.state = aggregate.state;
        }
    }
    Ok(records_outcome(run, &step["expect"]))
}

/// Runs an `override_choice` step: a performer's choice of the branch
/// `requested` over the branch `chosen` of the choice group `item`, whose
/// body has got as far as `body` (`not_enabled`, `enabled` or `started`),
/// with the step's coded `reason`, checked by the group's `override`
/// (`CHOICE_GROUP`; "Aggregate state", choosing a branch).
pub(super) fn override_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("an override names its item")?;
    let plan = run.plan.clone().ok_or("override before create")?;
    let Some(PlanItem::ChoiceGroup(group)) = plan_item(&plan, item) else {
        return Err(format!("{item} is no choice group"));
    };
    let reason: Option<DvCodedText> = step
        .get("reason")
        .map(|reason| serde_json::from_value(reason.clone()).map_err(|e| e.to_string()))
        .transpose()?;
    let body = match step["body"].as_str() {
        Some("not_enabled") => Progress::NotEnabled,
        Some("enabled") => Progress::Enabled,
        Some("started") => Progress::Started,
        _ => return Err("an override states how far the chosen body has got".to_owned()),
    };
    let chosen = step["chosen"]
        .as_str()
        .ok_or("an override names the chosen branch")?;
    let requested = step["requested"]
        .as_str()
        .ok_or("an override names the requested branch")?;
    Ok(
        match choice::override_branch(group, chosen, requested, body, reason.as_ref()) {
            Ok(branch) => serde_json::json!({ "chosen": branch }),
            Err(refusal) => serde_json::json!({ "error": refusal.to_string() }),
        },
    )
}

/// Runs an `add_discretionary` step: `add_discretionary_item` of the offer
/// whose item is `offer` to the open execution of the task group `item`, by
/// a performer holding `roles` (each `value`, `terminology` and `code`) who
/// is the group's performer when `performs_group` is true, checked against
/// the offer's `authorised_roles` and `max_additions` (`DISCRETIONARY_ITEM`).
pub(super) fn discretionary_step(run: &mut Run, step: &Value) -> Result<Value, String> {
    let item = step["item"].as_str().ok_or("an addition names its group")?;
    let offer_id = step["offer"]
        .as_str()
        .ok_or("an addition names its offer")?;
    let plan = run.plan.clone().ok_or("addition before create")?;
    let group = match plan_item(&plan, item) {
        Some(PlanItem::TaskGroup(group)) => group,
        Some(_) => return Err(format!("{item} is no task group")),
        None => plan
            .plans
            .iter()
            .map(|task_plan| &task_plan.body)
            .find(|body| body.id == item)
            .ok_or_else(|| format!("{item} is no task group"))?,
    };
    let offer = group
        .discretionary_items
        .iter()
        .flatten()
        .find(|offer| discretionary::item_id(&offer.item) == offer_id)
        .ok_or_else(|| format!("{item} offers no {offer_id}"))?;
    let execution = run
        .groups
        .iter()
        .find(|group| group.item_id == item)
        .ok_or_else(|| format!("no group execution of {item}"))?;
    let enclosing = if lifecycle::outcome(&execution.state)
        .map_err(|e| e.to_string())?
        .is_terminal()
    {
        Enclosing::Ended
    } else {
        Enclosing::Open
    };
    let roles = step["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|role| {
            serde_json::from_value::<DvCodedText>(serde_json::json!({
                "_type": "DV_CODED_TEXT",
                "value": role["value"],
                "defining_code": {
                    "_type": "CODE_PHRASE",
                    "terminology_id": {"_type": "TERMINOLOGY_ID", "value": role["terminology"]},
                    "code_string": role["code"],
                },
            }))
            .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let requester = discretionary::Requester {
        roles: &roles,
        performs_group: if step["performs_group"].as_bool() == Some(true) {
            discretionary::Performs::Group
        } else {
            discretionary::Performs::Other
        },
    };
    let key = (execution.uid.value().to_owned(), offer_id.to_owned());
    let added = run.additions.get(&key).copied().unwrap_or_default();
    Ok(
        match discretionary::admit(offer, enclosing, None, &requester, added) {
            Ok(()) => {
                run.additions.insert(key, added + 1);
                serde_json::json!({ "added": added + 1 })
            }
            Err(refusal) => serde_json::json!({ "error": refusal.to_string() }),
        },
    )
}

/// `PLAN_ITEM._required_` of a member.
fn plan_required(item: &PlanItem) -> bool {
    // NOTE: PROC 2.0.0 draft, PLAN_ITEM.required: absent is True.
    let required = match item {
        PlanItem::ChoiceGroup(item) => item.required,
        PlanItem::DecisionTask(item) => item.required,
        PlanItem::ExternalRequestTask(item) => item.required,
        PlanItem::HandOffTask(item) => item.required,
        PlanItem::PerformableTask(item) => item.required,
        PlanItem::SubPlanTask(item) => item.required,
        PlanItem::SystemRequestTask(item) => item.required,
        PlanItem::TaskGroup(item) => item.required,
    };
    required != Some(false)
}
