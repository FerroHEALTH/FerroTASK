// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan graph in the notation of the PROC 2.0.0 draft's appendix
//! "Visual notation": a synthetic work plan with every plan item class,
//! group, badge, repeat and tag drawn in design mode on its artefact's page
//! (`design`), and an execution of it drawn in run mode on the execution's
//! page (`run`), each with the notice in the graph's place when the
//! definition, its load report or the execution cannot be read.

#![expect(
    clippy::disallowed_types,
    reason = "the definitions are written as the draft's JSON, their wire form"
)]

mod design;
mod run;

use ferrotask_operator_api::artefact::{
    ApprovalState, Artefact, Described, LoadReport, Move, MoveKind,
};
use ferrotask_operator_api::execution::WorkPlanExecution;
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN};

/// The synthetic work plan's identifier.
const WORK_PLAN: &str = "org.example.synthetic::openEHR-PROC-WORK_PLAN.admission.v1.0.0";

/// The work plan the hand-off names, which the graph does not hold.
const OTHER: &str = "org.example.synthetic::openEHR-PROC-WORK_PLAN.ward.v1.0.0";

/// The task definition a task refines.
const TASK_DEFINITION: &str =
    "org.example.synthetic::openEHR-PROC-TASK_DEFINITION.record_signs.v1.0.0";

/// The synthetic execution's uid.
const EXECUTION: &str = "5b0e1c7a-0000-4000-8000-0000000c0001";

/// The JSON pointer of the admission plan's choice.
const CHOICE: &str = "/plans/0/body/members/2";

/// The JSON pointer of the admission plan's first task.
const RECORD: &str = "/plans/0/body/members/0";

/// `id` as one segment of a path, as the console writes it.
fn encoded(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

/// A plan item of the draft's JSON: `_type`, `id`, `name` and the
/// `archetype_node_id` a `LOCATABLE` carries, with the members of `more`.
fn node(kind: &str, id: &str, at: &str, more: Value) -> Value {
    let mut node = json!({
        "_type": kind,
        "id": id,
        "name": {"_type": "DV_TEXT", "value": format!("Synthetic {id}")},
        "archetype_node_id": at,
    });
    if let (Some(node), Value::Object(more)) = (node.as_object_mut(), more) {
        node.extend(more);
    }
    node
}

/// A task's `description`.
fn described_as(words: &str) -> Value {
    json!({"_type": "DV_TEXT", "value": words})
}

/// An inline context expression.
fn expression(text: &str) -> Value {
    json!({"_type": "CONTEXT_EXPRESSION", "expression": text})
}

/// An ISO 8601 duration.
fn duration(value: &str) -> Value {
    json!({"_type": "Iso8601_duration", "value": value})
}

/// A local coded text.
fn coded(value: &str, code: &str) -> Value {
    json!({
        "_type": "DV_CODED_TEXT",
        "value": value,
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": code,
        },
    })
}

/// The admission plan's sequential body.
fn steps() -> Value {
    let [notify, hand] = dispatches();
    node(
        "TASK_GROUP",
        "steps",
        "id3",
        json!({"members": [record(), checks(), result(), notify, hand]}),
    )
}

/// The first task: start badges, a due time with its outcome, a repeat and
/// a priority.
fn record() -> Value {
    node(
        "PERFORMABLE_TASK",
        "record",
        "id11",
        json!({
            "description": described_as("Record vital signs"),
            "definition_ref": {"_type": "DEFINITION_ID", "value": TASK_DEFINITION},
            "start": {
                "_type": "START_SPEC",
                "events": [{"_type": "DURATION_EVENT", "duration": duration("PT2H")}],
                "preconditions": [expression("$ready")],
                "override": "allowed",
            },
            "timeout": {
                "_type": "TIMEOUT_SPEC",
                "after": duration("PT1H"),
                "outcome": "notify",
                "notify": {"_type": "PERFORMER_SPEC", "roles": [coded("Ward nurse", "at10")]},
            },
            "repeat": {"_type": "REPEAT_SPEC", "period": duration("PT3H"), "max_count": 4},
            "priority": expression("$urgency"),
        }),
    )
}

/// The parallel group: an interrupting exit, a decision task, an optional
/// external request and a discretionary item, joined by a count.
fn checks() -> Value {
    let cultures = node(
        "PERFORMABLE_TASK",
        "cultures",
        "id12",
        json!({
            "exit": {
                "_type": "EXIT_SPEC",
                "condition": expression("$stable"),
                "interrupting": true,
                "outcome": "completed",
                "hold": duration("PT15M"),
            },
        }),
    );
    let lactate = node(
        "DECISION_TASK",
        "lactate",
        "id13",
        json!({"description": described_as("Evaluate the lactate")}),
    );
    let order = node(
        "EXTERNAL_REQUEST_TASK",
        "order",
        "id14",
        json!({"description": described_as("Order imaging"), "required": false}),
    );
    let allergies = node(
        "PERFORMABLE_TASK",
        "allergies",
        "id15",
        json!({"description": described_as("Ask about allergies"), "required": false}),
    );
    node(
        "TASK_GROUP",
        "checks",
        "id16",
        json!({
            "ordering": "parallel",
            "join": "count",
            "join_count": 2,
            "members": [cultures, lactate, order],
            "discretionary_items": [{"_type": "DISCRETIONARY_ITEM", "item": allergies}],
        }),
    )
}

/// The choice: a condition branch that runs the fluids plan and a default
/// branch of instances that exit on a notification.
fn result() -> Value {
    let fluids_run = node(
        "SUB_PLAN_TASK",
        "fluids_run",
        "id17",
        json!({"description": described_as("Start fluids"), "target_plan": "fluids"}),
    );
    let reassess = node(
        "PERFORMABLE_TASK",
        "reassess",
        "id18",
        json!({
            "description": described_as("Reassess"),
            "repeat": {
                "_type": "REPEAT_SPEC",
                "parallel": true,
                "instances": expression("$tubes"),
                "join_count": 2,
            },
            "exit": {
                "_type": "EXIT_SPEC",
                "events": [{"_type": "NOTIFICATION_EVENT", "kind": coded("Ward round", "at11")}],
            },
        }),
    );
    node(
        "CHOICE_GROUP",
        "result",
        "id19",
        json!({
            "choice_kind": "condition",
            "override": "with_reason",
            "branches": [
                {"_type": "CHOICE_BRANCH", "id": "high", "condition": expression("$lactate_high"), "body": fluids_run},
                {"_type": "CHOICE_BRANCH", "id": "low", "is_default": true, "body": reassess},
            ],
        }),
    )
}

/// The system request that starts after another task ends, and the
/// hand-off with a callback timeout.
fn dispatches() -> [Value; 2] {
    let notify = node(
        "SYSTEM_REQUEST_TASK",
        "notify",
        "id20",
        json!({
            "description": described_as("Notify the pharmacy"),
            "start": {
                "_type": "START_SPEC",
                "related": [{
                    "_type": "RELATED_TIMING",
                    "target_id": "cultures",
                    "relationship": "after_end",
                    "offset_min": duration("PT30M"),
                    "offset_max": duration("PT60M"),
                }],
            },
        }),
    );
    let hand = node(
        "HAND_OFF_TASK",
        "hand",
        "id21",
        json!({
            "description": described_as("Hand off to the ward"),
            "blocking": false,
            "target_definition": {"_type": "DEFINITION_ID", "value": OTHER},
            "callback_timeout": {"_type": "TIMEOUT_SPEC", "after": duration("PT4H"), "outcome": "fail"},
        }),
    );
    [notify, hand]
}

/// The synthetic admission work plan: the admission plan and the fluids
/// plan its sub-plan task runs.
fn definition() -> Value {
    let give = node(
        "PERFORMABLE_TASK",
        "give",
        "id31",
        json!({"description": described_as("Give fluids")}),
    );
    let fluid_steps = node(
        "TASK_GROUP",
        "fluid_steps",
        "id30",
        json!({"members": [give]}),
    );
    json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID", "value": WORK_PLAN},
        "name": {"_type": "DV_TEXT", "value": "Synthetic admission"},
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "plans": [
            node("TASK_PLAN", "admission", "id2", json!({"body": steps()})),
            node("TASK_PLAN", "fluids", "id29", json!({"body": fluid_steps})),
        ],
    })
}

/// The definition with the member at the JSON pointer `at` set to
/// `value`.
fn edited(at: &str, value: Value) -> Value {
    let mut definition = definition();
    if let Some(member) = definition.pointer_mut(at) {
        *member = value;
    }
    definition
}

/// The work plan as `GET /definition/{id}` answers it, with `definition`.
fn described(kind: ArtefactKind, definition: &Value) -> String {
    let described = Described {
        artefact: Artefact {
            content_hash: "cd".repeat(32),
            kind,
            declared_id: String::from(WORK_PLAN),
            version_label: String::from("1.0.0"),
            authors: vec![String::from("synthetic-author")],
            approval_state: ApprovalState::Approved,
            uploaded_at: String::from("2026-03-01T07:00:00Z"),
        },
        definition: serde_json::value::to_raw_value(definition).expect("the fixture serializes"),
    };
    serde_json::to_string(&described).expect("the fixture serializes")
}

/// The load report of the work plan: its choice and its first task's
/// priority read patient data, and the system request's start does not.
fn report() -> String {
    let moved = |path: String, kind, person_confirms, authorisation_lifts| Move {
        path,
        kind,
        confirmation: None,
        person_confirms,
        authorisation_lifts,
    };
    serde_json::to_string(&LoadReport {
        outputs: Vec::new(),
        dispatches: Vec::new(),
        a2b: Vec::new(),
        refusals: Vec::new(),
        moves: vec![
            moved(format!("{RECORD}/priority"), MoveKind::Priority, true, true),
            moved(CHOICE.to_owned(), MoveKind::Choice, true, false),
            moved(
                String::from("/plans/0/body/members/3/start"),
                MoveKind::Start,
                false,
                false,
            ),
        ],
    })
    .expect("the fixture serializes")
}

/// Mounts the reads of the work plan's definition, answering `status` with
/// `body`, and of its load report, answering `report_status`.
async fn mount_definition(console: &Console, (status, body): (u16, String), report_status: u16) {
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(WORK_PLAN))))
        .and(query_param("view", "load_report"))
        .respond_with(ResponseTemplate::new(report_status).set_body_string(report()))
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(WORK_PLAN))))
        .and(query_param_is_missing("view"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&console.ferrotask)
        .await;
}

/// The artefact page of the work plan whose definition is `definition`.
async fn artefact_page(definition: &Value) -> String {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{REST}/definition/{}/approval",
            encoded(WORK_PLAN)
        )))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .mount(&console.ferrotask)
        .await;
    mount_definition(
        &console,
        (200, described(ArtefactKind::Tp, definition)),
        200,
    )
    .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let address = format!("/definitions/{}", encoded(WORK_PLAN));
    let (response, body) = console.get(&address, &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    body
}

/// The page of `execution`, its definition read answering `definition` and
/// its load report read answering `report_status`.
async fn execution_page(
    execution: &WorkPlanExecution,
    definition: (u16, String),
    report_status: u16,
) -> String {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution/{EXECUTION}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(serde_json::to_string(execution).expect("the fixture serializes")),
        )
        .mount(&console.ferrotask)
        .await;
    mount_definition(&console, definition, report_status).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/instances/{EXECUTION}"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    body
}
