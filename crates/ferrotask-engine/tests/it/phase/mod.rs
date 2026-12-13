// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The phases of a PROC 2.0.0 work plan execution ("Phases"): creation
//! with its refusals, activation with what it reaches, and termination by
//! the aggregate of the top-level plans (rules E1 and E2).

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::halt::{Halted, Halts};
use ferrotask_engine::phase::{
    Activate, ActivateError, Create, CreateError, HandOffs, OriginError, Place, Supplied, activate,
    create, origin, reach, terminal_status, terminate,
};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;

const HASH: &str = "ab";

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

fn caller() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

fn subject() -> PartyProxy {
    PartyProxy::PartySelf(PartySelf { external_ref: None })
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn task(id: &str) -> serde_json::Value {
    json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true
    })
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn group(id: &str, ordering: &str, members: &[serde_json::Value]) -> serde_json::Value {
    json!({
        "_type": "TASK_GROUP",
        "id": id,
        "archetype_node_id": "id8",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true,
        "ordering": ordering,
        "join": "all",
        "members": members
    })
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn repeated(mut item: serde_json::Value) -> serde_json::Value {
    item["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 360,
        "period": {"_type": "Iso8601_duration", "value": "PT6H"},
        "parallel": false,
        "instance_is_focus": false
    });
    item
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn started(mut item: serde_json::Value) -> serde_json::Value {
    item["start"] = json!({
        "_type": "START_SPEC",
        "override": "prohibited",
        "confirmation": "none"
    });
    item
}

/// A work plan whose plans have these bodies, with one mandatory and one
/// optional parameter.
#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn work_plan(plans: Vec<serde_json::Value>) -> WorkPlan {
    let plans: Vec<serde_json::Value> = plans
        .into_iter()
        .enumerate()
        .map(|(index, plan)| {
            let mut plan = plan;
            plan["_type"] = json!("TASK_PLAN");
            plan["id"] = json!(format!("plan{index}"));
            plan["archetype_node_id"] = json!("id2");
            plan["name"] = json!({"_type": "DV_TEXT", "value": "plan"});
            plan
        })
        .collect();
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.ward::openEHR-PROC-WORK_PLAN.fluids.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "context": [
            {
                "_type": "PARAMETER_VARIABLE",
                "name": "target_volume",
                "type": "Integer",
                "patient_derived": false,
                "is_mandatory": true
            },
            {
                "_type": "PARAMETER_VARIABLE",
                "name": "rate",
                "type": "Integer",
                "patient_derived": false,
                "is_mandatory": false,
                "default": {"_type": "CONTEXT_EXPRESSION", "expression": "100", "type": "Integer"}
            }
        ],
        "plans": plans
    }))
    .unwrap()
}

fn plain() -> WorkPlan {
    work_plan(vec![
        json!({"body": group("body", "sequential", &[task("a"), task("b"), task("c")])}),
    ])
}

fn volume() -> Supplied {
    Supplied {
        name: "target_volume".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(500),
    }
}

fn creating<'a>(
    plan: &'a WorkPlan,
    parameters: &'a [Supplied],
    caller: &'a Caller,
    at: &'a Iso8601DateTime,
    subject: &'a PartyProxy,
) -> Create<'a> {
    Create {
        definition: plan,
        content_hash: HASH,
        loaded: Loaded::Usable,
        manifest: None,
        modules: None,
        subject_kind: &SubjectKind::Individual,
        subject,
        ehr_id: Some(uid(701)),
        time_zone: "Europe/Amsterdam",
        encounter: None,
        based_on: None,
        part_of: None,
        parameters,
        uid: uid(700),
        history_head: uid(702),
        act: Act {
            caller,
            at,
            reason: None,
        },
    }
}

/// Creates from a valid request that `change` may alter.
fn create_with(
    plan: &WorkPlan,
    parameters: &[Supplied],
    change: impl FnOnce(&mut Create<'_>),
) -> Result<ferrotask_engine::phase::Created, CreateError> {
    create_under(&Halts::none(), plan, parameters, change)
}

/// Creates from a valid request under `halts`.
fn create_under(
    halts: &Halts,
    plan: &WorkPlan,
    parameters: &[Supplied],
    change: impl FnOnce(&mut Create<'_>),
) -> Result<ferrotask_engine::phase::Created, CreateError> {
    let (caller, at, subject) = (caller(), at(), subject());
    let mut request = creating(plan, parameters, &caller, &at, &subject);
    change(&mut request);
    create(&request, halts)
}

fn planned() -> WorkPlanExecution {
    let parameters = [volume()];
    create_with(&plain(), &parameters, |_| {})
        .unwrap()
        .execution
}

/// Activates a planned execution of `plan`, minting uids from 1000.
fn activated(
    plan: &WorkPlan,
    execution: &WorkPlanExecution,
    origin: Option<Iso8601DateTime>,
) -> Result<ferrotask_engine::phase::Activated, ActivateError> {
    let (halts, caller, at) = (Halts::none(), caller(), at());
    let mut next = 1000;
    activate(
        &Activate {
            execution,
            definition: plan,
            task_definitions: &[],
            content_hash: HASH,
            origin,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &halts,
        &mut || {
            next += 1;
            uid(next)
        },
    )
}

mod activation;
mod creation;
mod termination;
mod timeline_origin;
mod updating;
