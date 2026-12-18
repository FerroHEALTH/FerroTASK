// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The plan graph: a work plan drawn from the PROC 2.0.0 draft's
//! definition model on its artefact's page, and with an execution's states
//! over it on the execution's page, each node kind, branch, discretionary
//! item, repeat, exit and reference included, and a notice in its place
//! when the definition cannot be read.

#![expect(
    clippy::disallowed_types,
    reason = "the definitions are written as the draft's JSON, their wire form"
)]

use ferrotask_operator_api::artefact::{ApprovalState, Artefact, Described};
use ferrotask_operator_api::execution::{
    ItemExecution, ItemKind, TaskPlanExecution, WorkPlanExecution,
};
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN};

/// The synthetic work plan's identifier.
const WORK_PLAN: &str = "org.example.synthetic::openEHR-PROC-WORK_PLAN.admission.v1.0.0";

/// The work plan another hand-off names, which the graph does not hold.
const OTHER: &str = "org.example.synthetic::openEHR-PROC-WORK_PLAN.ward.v1.0.0";

/// The task definition a task refines.
const TASK_DEFINITION: &str =
    "org.example.synthetic::openEHR-PROC-TASK_DEFINITION.record_signs.v1.0.0";

/// The synthetic execution's uid.
const EXECUTION: &str = "5b0e1c7a-0000-4000-8000-0000000c0001";

/// The uid of the admission plan's execution.
const PLAN_EXECUTION: &str = "5b0e1c7a-0000-4000-8000-0000000c0002";

/// `id` as one segment of a path, as the console writes it.
fn encoded(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

/// A named node of the draft's JSON: `_type`, `id`, `name` and the
/// `archetype_node_id` a `LOCATABLE` carries.
fn named(kind: &str, id: &str, name: &str, node: &str) -> serde_json::Value {
    serde_json::json!({
        "_type": kind,
        "id": id,
        "name": {"_type": "DV_TEXT", "value": name},
        "archetype_node_id": node,
    })
}

/// A copy of `node` with the members of `more` added.
fn with(mut node: serde_json::Value, more: serde_json::Value) -> serde_json::Value {
    if let (Some(node), serde_json::Value::Object(more)) = (node.as_object_mut(), more) {
        node.extend(more);
    }
    node
}

/// An inline context expression.
fn expression(text: &str) -> serde_json::Value {
    serde_json::json!({"_type": "CONTEXT_EXPRESSION", "expression": text})
}

/// A synthetic admission work plan of two plans with every kind of node:
/// a task that refines a task definition, a parallel group with a
/// discretionary item, a choice whose condition branch runs the fluids
/// plan and whose default branch repeats a task until it exits, and a
/// hand-off to a work plan the graph does not hold.
fn definition() -> serde_json::Value {
    let record = with(
        named("PERFORMABLE_TASK", "record", "Record vital signs", "id11"),
        serde_json::json!({"definition_ref": {"_type": "DEFINITION_ID", "value": TASK_DEFINITION}}),
    );
    let cultures = named(
        "PERFORMABLE_TASK",
        "cultures",
        "Draw blood cultures",
        "id12",
    );
    let allergies = with(
        named(
            "PERFORMABLE_TASK",
            "allergies",
            "Ask about allergies",
            "id13",
        ),
        serde_json::json!({"required": false}),
    );
    let checks = with(
        named("TASK_GROUP", "checks", "Initial checks", "id14"),
        serde_json::json!({
            "ordering": "parallel",
            "members": [cultures],
            "discretionary_items": [{"_type": "DISCRETIONARY_ITEM", "item": allergies}],
        }),
    );
    let fluids_run = with(
        named("SUB_PLAN_TASK", "fluids_run", "Start fluids", "id15"),
        serde_json::json!({"target_plan": "fluids"}),
    );
    let reassess = with(
        named("PERFORMABLE_TASK", "reassess", "Reassess", "id16"),
        serde_json::json!({
            "repeat": {"_type": "REPEAT_SPEC", "period": {"_type": "Iso8601_duration", "value": "PT3H"}, "max_count": 4},
            "exit": {"_type": "EXIT_SPEC", "condition": expression("$stable")},
        }),
    );
    let choice = with(
        named("CHOICE_GROUP", "result", "Lactate result", "id17"),
        serde_json::json!({
            "choice_kind": "condition",
            "branches": [
                {"_type": "CHOICE_BRANCH", "id": "high", "condition": expression("$lactate_high"), "body": fluids_run},
                {"_type": "CHOICE_BRANCH", "id": "low", "is_default": true, "body": reassess},
            ],
        }),
    );
    let hand = with(
        named("HAND_OFF_TASK", "hand", "Hand off to the ward", "id18"),
        serde_json::json!({"blocking": false, "target_definition": {"_type": "DEFINITION_ID", "value": OTHER}}),
    );
    let steps = with(
        named("TASK_GROUP", "steps", "Admission steps", "id3"),
        serde_json::json!({"members": [record, checks, choice, hand]}),
    );
    let give = named("PERFORMABLE_TASK", "give", "Give fluids", "id21");
    let fluid_steps = with(
        named("TASK_GROUP", "fluid_steps", "Fluid steps", "id20"),
        serde_json::json!({"members": [give]}),
    );
    serde_json::json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID", "value": WORK_PLAN},
        "name": {"_type": "DV_TEXT", "value": "Synthetic admission"},
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "plans": [
            with(named("TASK_PLAN", "admission", "Admission", "id2"), serde_json::json!({"body": steps})),
            with(named("TASK_PLAN", "fluids", "Fluids", "id19"), serde_json::json!({"body": fluid_steps})),
        ],
    })
}

/// The work plan as `GET /definition/{id}` answers it, with `definition`.
fn described(kind: ArtefactKind, definition: &serde_json::Value) -> String {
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

/// One item execution of the admission plan.
fn item(kind: ItemKind, id: &str, number: i32, state: &str) -> ItemExecution {
    ItemExecution {
        kind,
        uid: format!("synthetic-{id}-{number}"),
        plan_execution: String::from(PLAN_EXECUTION),
        item_id: String::from(id),
        execution_number: number,
        iteration: None,
        parent: None,
        retry_of: None,
        started_execution: None,
        state: String::from(state),
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        priority: None,
        chosen_branch: None,
        added_items: Vec::new(),
    }
}

/// An execution of the work plan: the record done, the cultures retried
/// and underway, and the choice gone down its default branch.
fn execution() -> WorkPlanExecution {
    let mut choice = item(ItemKind::GroupExecution, "result", 1, "completed");
    choice.chosen_branch = Some(String::from("low"));
    WorkPlanExecution {
        uid: String::from(EXECUTION),
        definition: String::from(WORK_PLAN),
        replaces: None,
        replaced_by: None,
        status: String::from("active"),
        created_time: String::from("2026-03-01T08:00:00Z"),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        plans: vec![TaskPlanExecution {
            uid: String::from(PLAN_EXECUTION),
            work_plan_execution: String::from(EXECUTION),
            plan_id: String::from("admission"),
            execution_number: 1,
            started_by: None,
            status: String::from("active"),
            start_time: None,
            end_time: None,
        }],
        items: vec![
            item(ItemKind::TaskExecution, "record", 1, "completed"),
            item(ItemKind::TaskExecution, "cultures", 1, "failed"),
            item(ItemKind::TaskExecution, "cultures", 2, "underway"),
            choice,
            item(ItemKind::TaskExecution, "reassess", 1, "suspended"),
        ],
        proposals: Vec::new(),
        holds: Vec::new(),
    }
}

/// Mounts the artefact page's reads of the work plan, its definition read
/// answering `status` with `body`.
async fn mount_artefact(console: &Console, status: u16, body: String) {
    Mock::given(method("GET"))
        .and(path(format!(
            "{REST}/definition/{}/approval",
            encoded(WORK_PLAN)
        )))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(WORK_PLAN))))
        .and(query_param("view", "load_report"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                r#"{"outputs":[],"dispatches":[],"a2b":[],"refusals":[],"moves":[]}"#,
            ),
        )
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(WORK_PLAN))))
        .and(query_param_is_missing("view"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&console.ferrotask)
        .await;
}

/// Mounts the execution's read and its definition read answering `status`
/// with `body`.
async fn mount_execution(console: &Console, status: u16, body: String) {
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution/{EXECUTION}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                serde_json::to_string(&execution()).expect("the fixture serializes"),
            ),
        )
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{}", encoded(WORK_PLAN))))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&console.ferrotask)
        .await;
}

/// The artefact page of the synthetic work plan.
async fn artefact_page(console: &Console) -> String {
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let address = format!("/definitions/{}", encoded(WORK_PLAN));
    let (response, body) = console.get(&address, &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    body
}

/// The page of the synthetic execution.
async fn execution_page(console: &Console) -> String {
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/instances/{EXECUTION}"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    body
}

#[tokio::test]
async fn a_work_plan_draws_every_kind_of_node() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(body.contains("fui-plangraph"), "the graph is drawn");
    for node in [
        "Sequential: Admission steps",
        "Task: Record vital signs",
        "Parallel: Initial checks",
        "Task: Draw blood cultures",
        "Choice: Lactate result",
        "Branch: $lactate_high",
        "Branch: Otherwise",
        "Sub-plan: Start fluids",
        "Hand-off: Hand off to the ward",
        "Sequential: Fluid steps",
    ] {
        assert!(body.contains(node), "{node} is drawn");
    }
}

#[tokio::test]
async fn a_task_links_the_definition_it_refines() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(body.contains(&format!("Definition: {TASK_DEFINITION}")));
    let link = encoded(TASK_DEFINITION);
    assert!(
        body.contains(&format!("/definitions/{link}")),
        "the task links its definition's page"
    );
}

#[tokio::test]
async fn a_discretionary_item_says_so() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(body.contains("Task: Ask about allergies. Discretionary."));
}

#[tokio::test]
async fn an_item_draws_its_repeat_and_its_exit() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(body.contains("Repeat: every PT3H, at most 4 times"));
    assert!(body.contains("Exit: when $stable"));
}

#[tokio::test]
async fn a_sub_plan_draws_its_reference_to_the_plan_it_runs() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(body.contains("Start fluids in Admission runs Fluids."));
    assert!(body.contains("Runs Fluids"));
}

#[tokio::test]
async fn a_hand_off_to_a_plan_the_graph_does_not_hold_names_it_with_no_arrow() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(
        body.contains(&format!("Hands off to {OTHER}")),
        "the node names the work plan it hands off to"
    );
    assert!(
        !body.contains("Hand off to the ward in Admission hands off to"),
        "no reference is drawn to a plan the graph does not hold"
    );
}

#[tokio::test]
async fn a_definition_drawn_alone_carries_no_state() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = artefact_page(&console).await;
    for drawn in [
        "Record vital signs. completed",
        "Draw blood cultures. underway",
        "Otherwise. Chosen",
    ] {
        assert!(!body.contains(drawn), "{drawn} is not drawn");
    }
}

#[tokio::test]
async fn an_execution_draws_its_states_over_the_graph() {
    let console = Console::start().await;
    mount_execution(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = execution_page(&console).await;
    assert!(body.contains("fui-plangraph"), "the graph is drawn");
    assert!(body.contains("Task: Record vital signs. completed."));
    assert!(
        body.contains("Task: Draw blood cultures. underway."),
        "the latest execution of a retried task gives its state"
    );
    assert!(body.contains("Task: Reassess. suspended."));
}

#[tokio::test]
async fn an_execution_marks_the_branch_it_chose() {
    let console = Console::start().await;
    mount_execution(&console, 200, described(ArtefactKind::Tp, &definition())).await;
    let body = execution_page(&console).await;
    assert!(body.contains("Branch: Otherwise. Chosen."));
    assert!(body.contains("Branch: $lactate_high. Not chosen."));
}

#[tokio::test]
async fn a_refused_definition_read_draws_a_notice_and_the_execution() {
    let console = Console::start().await;
    mount_execution(&console, 403, String::new()).await;
    let body = execution_page(&console).await;
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(body.contains("The plan graph cannot be drawn"));
    assert!(body.contains("Execution record"), "the execution is drawn");
}

#[tokio::test]
async fn a_definition_the_model_refuses_draws_a_notice() {
    let console = Console::start().await;
    let mut refused = definition();
    if let Some(members) = refused.as_object_mut() {
        members.insert(String::from("synthetic_member"), serde_json::json!(true));
    }
    mount_artefact(&console, 200, described(ArtefactKind::Tp, &refused)).await;
    let body = artefact_page(&console).await;
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(body.contains("the definition is not a work plan the Task Planning model reads"));
}

#[tokio::test]
async fn a_document_that_is_no_task_planning_artefact_draws_a_notice() {
    let console = Console::start().await;
    mount_artefact(&console, 200, described(ArtefactKind::Cds, &definition())).await;
    let body = artefact_page(&console).await;
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(body.contains("the definition is not a work plan the Task Planning model reads"));
}
