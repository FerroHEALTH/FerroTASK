// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The phase steps of a case, create, update and activate, and the
//! transition table read from the draft.

use super::records::fixture_cdr;
use super::*;
use std::collections::BTreeSet;

use serde_json::Value;

use ferrotask_engine::execution::{Act, Loaded};
use ferrotask_engine::focus;
use ferrotask_engine::halt::Halts;
use ferrotask_engine::lifecycle::{
    self, Cause, Commits, EngineMove, Item as LifecycleItem, STATES, Task, WorkedBy,
};
use ferrotask_engine::phase::{self};
use ferrotask_engine::phase::{Activate, Create, Supplied, Update, activate, create, update};
use ferrotask_engine::repeat::instances;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;

/// The verbs of the `TASK_TRANSITION` set.
pub(super) const VERBS: [&str; 12] = [
    "enable",
    "start_early",
    "commence",
    "complete",
    "finish",
    "suspend",
    "resume",
    "release",
    "cancel",
    "abandon",
    "fail",
    "mark_in_error",
];

/// The rows of the draft's transition table, read from its text: each
/// (from, verb) pair it names.
pub(super) fn draft_rows() -> Result<BTreeSet<(String, String)>, String> {
    let text = std::fs::read_to_string(root().join("docs/drafts/proc/openehr_proc.adoc"))
        .map_err(|e| e.to_string())?;
    let start = text
        .find("==== Transitions")
        .ok_or("the draft has no Transitions section")?;
    let section = text
        .get(start..)
        .and_then(|rest| rest.split("==== State machine").next())
        .ok_or("the Transitions section does not end")?;
    let mut rows = BTreeSet::new();
    for line in section.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let (Some(from), Some(verb)) = (cells.get(1), cells.get(2)) else {
            continue;
        };
        let verb = verb.trim_matches('`');
        if !VERBS.contains(&verb) {
            continue;
        }
        if from.starts_with("any state but") {
            for state in STATES.iter().filter(|s| **s != TaskState::EnteredInError) {
                rows.insert((state.as_str().to_owned(), verb.to_owned()));
            }
        } else {
            rows.insert((from.trim_matches('`').to_owned(), verb.to_owned()));
        }
    }
    Ok(rows)
}

/// Runs a `transition_table` step: every (state, verb) pair outside the
/// draft's table is refused for every cause, and the step reports how many
/// rows the table has and whether every pair outside it was refused.
pub(super) fn transition_table_step() -> Result<Value, String> {
    let rows = draft_rows()?;
    let causes = [Cause::Performer, Cause::Engine(EngineMove::Availability)];
    let mut refused_all = true;
    for state in &STATES {
        for verb in VERBS {
            if rows.contains(&(state.as_str().to_owned(), verb.to_owned())) {
                continue;
            }
            let verb: TaskTransition =
                serde_json::from_value(Value::from(verb)).map_err(|e| e.to_string())?;
            for item in [
                LifecycleItem::Task(Task {
                    worked_by: WorkedBy::Person,
                    commits: Commits::NotToEhr,
                }),
                LifecycleItem::Group,
            ] {
                for cause in &causes {
                    if lifecycle::transition(item, state, &verb, cause).is_ok() {
                        refused_all = false;
                    }
                }
            }
        }
    }
    Ok(serde_json::json!({
        "rows": rows.len(),
        "outside_refused": refused_all
    }))
}

/// Runs an `update` step: `update_execution` with the step's parameters
/// and `timeline_origin`, reporting the classes of the events it records.
pub(super) fn update_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let (Some(plan), Some(execution)) = (run.plan.clone(), run.execution.clone()) else {
        return Err("update before create".to_owned());
    };
    let parameters: Vec<Supplied> = step
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|parameter| Supplied {
            name: parameter["name"].as_str().unwrap_or_default().to_owned(),
            r#type: parameter["type"].as_str().unwrap_or_default().to_owned(),
            value: parameter["value"].clone(),
        })
        .collect();
    let timeline_origin = step
        .get("timeline_origin")
        .and_then(Value::as_str)
        .map(|value| Iso8601DateTime {
            value: value.to_owned(),
        });
    match update(&Update {
        execution: &execution,
        definition: &plan,
        parameters: &parameters,
        based_on: None,
        encounter: None,
        timeline_origin,
        act,
    }) {
        Ok(updated) => {
            run.events = updated
                .events
                .iter()
                .map(|event| {
                    serde_json::to_value(event.event()).expect("an event serialises")["_type"]
                        .clone()
                })
                .collect();
            run.execution = Some(updated.execution);
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}

/// Runs a `create` step: `create_execution` over the step's definition.
pub(super) fn create_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let plan: WorkPlan =
        serde_json::from_slice(&definition(&step["definition"])?).map_err(|e| e.to_string())?;
    let modules = step.get("modules").map(|ids| {
        ids.as_array()
            .into_iter()
            .flatten()
            .map(|id| {
                serde_json::from_value::<ModuleId>(
                    serde_json::json!({"_type": "MODULE_ID", "value": id}),
                )
                .expect("a module id")
            })
            .collect()
    });
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let parameters = step
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|parameter| {
            Ok(Supplied {
                name: parameter["name"]
                    .as_str()
                    .ok_or("a parameter has a name")?
                    .to_owned(),
                r#type: parameter["type"]
                    .as_str()
                    .ok_or("a parameter has a type")?
                    .to_owned(),
                value: parameter["value"].clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let uid = run.mint();
    let head = run.mint();
    let created = create(
        &Create {
            definition: &plan,
            content_hash: "ab",
            loaded: Loaded::Usable,
            manifest: None,
            modules,
            subject_kind: plan
                .subject_kind
                .as_ref()
                .unwrap_or(&SubjectKind::Individual),
            subject: &subject,
            ehr_id: (plan.subject_kind != Some(SubjectKind::Group)).then(|| run.mint()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &parameters,
            uid,
            history_head: head,
            act,
        },
        &Halts::none(),
    );
    match created {
        Ok(created) => {
            run.execution = Some(created.execution);
            run.plan = Some(plan);
            run.values = parameters;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}

/// Runs an `activate` step over the execution the case created.
pub(super) fn activate_step(run: &mut Run, step: &Value, act: Act<'_>) -> Result<Value, String> {
    let (Some(plan), Some(execution)) = (run.plan.clone(), run.execution.clone()) else {
        return Err("activate before create".to_owned());
    };
    let reach_act = act.clone();
    let origin = match phase::origin(&plan, &execution, &run.values) {
        Ok(origin) => origin,
        Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
    };
    let mut next = run.next_uid;
    let activated = activate(
        &Activate {
            execution: &execution,
            definition: &plan,
            task_definitions: &[],
            content_hash: "ab",
            origin,
            act,
        },
        &Halts::none(),
        &mut || {
            next += 1;
            HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                .expect("a UUID is a HIER_OBJECT_ID")
        },
    );
    run.next_uid = next;
    match activated {
        Ok(mut activated) => {
            let cdr = fixture_cdr()?;
            let now = now(step)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .map_err(|e| e.to_string())?;
            let mut next = run.next_uid;
            let instanced = runtime.block_on(instances::reached(
                &cdr,
                &plan,
                &run.values,
                &mut activated.reached,
                instances::Reach {
                    work_plan_execution: &execution.uid,
                    act: &reach_act,
                    task_definitions: &[],
                    now: &now,
                },
                &mut || {
                    next += 1;
                    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{next:012}"))
                        .expect("a UUID is a HIER_OBJECT_ID")
                },
            ));
            run.next_uid = next;
            match instanced {
                Ok(bound) => run.bound.extend(bound),
                Err(error) => return Ok(serde_json::json!({ "error": error.to_string() })),
            }
            let resolved = runtime.block_on(focus::reached(
                &cdr,
                &plan,
                &run.values,
                &mut activated.reached,
                &now,
            ));
            if let Err(error) = resolved {
                return Ok(serde_json::json!({ "error": error.to_string() }));
            }
            timing::reached(
                run,
                &plan,
                &activated.execution,
                &mut activated.reached,
                &mut activated.events,
                &activated.plans,
            )?;
            run.plans.extend(activated.plans);
            run.groups.extend(activated.reached.groups);
            run.tasks.extend(activated.reached.tasks);
            run.execution = Some(activated.execution);
            timing::moved(run, &now)?;
            Ok(records_outcome(run, &step["expect"]))
        }
        Err(error) => Ok(serde_json::json!({ "error": error.to_string() })),
    }
}
