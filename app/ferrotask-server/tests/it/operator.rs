// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator API's documents and access records (docs/architecture.md
//! sections 11.5 and 12): no attribute section 12 leaves out reaches a
//! document, and every view stores its access record before it answers.

#![expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

use ehds_logging::category::Category;
use ferrotask_operator_api::execution::{Attention, AttentionCondition, AttentionTask};
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::api::error::ApiError;
use ferrotask_server::api::operator::project;
use ferrotask_server::api::operator::record::{UNRECORDED, View, Viewed, viewed};
use ferrotask_server::settings::rights::Person;
use http::StatusCode;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::proposal_state::ProposalState;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::{Value, json};

/// The marker every value a document must not carry holds.
const SECRET: &str = "LEAK";

/// The EHR the fixtures' instance belongs to, invented for the case.
const EHR: &str = "7d1c2b3a-0e1f-4e5f-8a9b-0c1d2e3f4a5b";

/// The decision record a task names, invented for the case.
const DECISION: &str = "1a2b3c4d-0000-4000-8000-00000000d0c5";

/// The attributes of the draft's execution records section 12 leaves out.
const LEFT_OUT: [&str; 18] = [
    "subject",
    "ehr_id",
    "encounter",
    "based_on",
    "focus",
    "owner",
    "performer",
    "business_status",
    "entries",
    "reported_entries",
    "decision_result",
    "actor",
    "change",
    "branch_id",
    "arguments",
    "basis",
    "results",
    "decided_by",
];

fn uid(value: &str) -> Value {
    json!({"_type": "HIER_OBJECT_ID", "value": value})
}

fn time(value: &str) -> Value {
    json!({"_type": "Iso8601_date_time", "value": value})
}

fn reference(kind: &str) -> Value {
    json!({"_type": "OBJECT_REF", "namespace": "local", "type": kind,
        "id": {"_type": "GENERIC_ID", "value": format!("{SECRET}-{kind}"), "scheme": "local"}})
}

fn entry() -> Value {
    json!({"_type": "LOCATABLE_REF", "namespace": "local", "type": "COMPOSITION",
        "id": {"_type": "OBJECT_VERSION_ID", "value": "8f9e0d1c-2b3a-4c5d-9e8f-7a6b5c4d3e2f::LEAK.example::1"},
        "path": "/content[openEHR-EHR-OBSERVATION.leak.v1]"})
}

fn coded(text: &str) -> Value {
    json!({"_type": "DV_CODED_TEXT", "value": format!("{SECRET} {text}"),
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at1"}})
}

fn person() -> Value {
    json!({"_type": "PARTY_IDENTIFIED", "name": format!("{SECRET} Person")})
}

/// A work plan execution whose every left-out attribute holds the marker.
fn work_plan() -> WorkPlanExecution {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN_EXECUTION",
        "uid": uid("1a2b3c4d-0000-4000-8000-000000000001"),
        "definition": {"_type": "DEFINITION_ID",
            "value": "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0"},
        "subject_kind": "individual",
        "subject": person(),
        "ehr_id": uid(EHR),
        "time_zone": "Europe/Amsterdam",
        "encounter": reference("ENCOUNTER"),
        "based_on": [entry()],
        "replaces": uid("1a2b3c4d-0000-4000-8000-000000000009"),
        "status": "active",
        "created_time": time("2026-03-01T08:00:00Z"),
        "activation_time": time("2026-03-01T08:01:00Z"),
        "history_head": uid("1a2b3c4d-0000-4000-8000-000000000002")
    }))
    .unwrap()
}

fn task_plan() -> TaskPlanExecution {
    serde_json::from_value(json!({
        "_type": "TASK_PLAN_EXECUTION",
        "uid": uid("1a2b3c4d-0000-4000-8000-000000000003"),
        "work_plan_execution": uid("1a2b3c4d-0000-4000-8000-000000000001"),
        "plan_id": "p1",
        "execution_number": 1,
        "performer": person(),
        "status": "active",
        "start_time": time("2026-03-01T08:01:00Z")
    }))
    .unwrap()
}

fn task() -> ItemExecution {
    serde_json::from_value(json!({
        "_type": "TASK_EXECUTION",
        "uid": uid("1a2b3c4d-0000-4000-8000-000000000004"),
        "plan_execution": uid("1a2b3c4d-0000-4000-8000-000000000003"),
        "item_id": "t1",
        "execution_number": 2,
        "iteration": 3,
        "discretionary": false,
        "focus": reference("PERSON"),
        "ehr_id": uid(EHR),
        "state": "available",
        "due_time": time("2026-03-01T09:00:00Z"),
        "owner": person(),
        "business_status": coded("status"),
        "priority": {"_type": "Terminology_code", "terminology_id": "local", "code_string": "urgent"},
        "entries": [entry()],
        "reported_entries": [entry()],
        "decision_result": uid(DECISION)
    }))
    .unwrap()
}

fn group() -> ItemExecution {
    serde_json::from_value(json!({
        "_type": "GROUP_EXECUTION",
        "uid": uid("1a2b3c4d-0000-4000-8000-000000000006"),
        "plan_execution": uid("1a2b3c4d-0000-4000-8000-000000000003"),
        "item_id": "g1",
        "execution_number": 1,
        "discretionary": false,
        "focus": reference("PERSON"),
        "ehr_id": uid(EHR),
        "state": "running",
        "chosen_branch": "b2",
        "added_items": ["t9"]
    }))
    .unwrap()
}

/// Asserts that `document` names no left-out attribute and carries no
/// marked value, at any depth.
fn clean(document: &Value, at: &str) {
    match document {
        Value::Object(members) => {
            for (name, value) in members {
                assert!(
                    !LEFT_OUT.contains(&name.as_str()),
                    "{at}/{name} is left out"
                );
                clean(value, &format!("{at}/{name}"));
            }
        }
        Value::Array(items) => items.iter().for_each(|item| clean(item, at)),
        Value::String(text) => assert!(
            !text.contains(SECRET) && !text.contains(EHR) && !text.contains(DECISION),
            "{at} carries {text}"
        ),
        _ => {}
    }
}

#[test]
fn a_task_and_its_execution_say_that_a_document_is_not_in_the_record_yet() {
    use ferrotask_cdr::commit::key::CommitKey;
    let items = [task(), group()];
    let document = |waiting: &[CommitKey]| {
        serde_json::to_value(project::execution(
            &work_plan(),
            [],
            &items,
            [],
            [],
            waiting,
        ))
        .unwrap()
    };
    let item = document(&[])["items"][0]["item_id"].clone();
    let key = |number| {
        CommitKey::new(uuid::Uuid::nil(), item.as_str().unwrap(), "output", number).unwrap()
    };
    let waits = |document: &Value| {
        [
            &document["document_waits"],
            &document["items"][0]["document_waits"],
            &document["items"][1]["document_waits"],
        ]
        .map(|flag| flag == &json!(true))
    };
    assert_eq!([false, false, false], waits(&document(&[])));
    assert_eq!([true, true, false], waits(&document(&[key(2)])));
    assert_eq!(
        [true, false, false],
        waits(&document(&[key(1)])),
        "the document of the task's earlier execution"
    );
}

#[test]
fn an_execution_document_keeps_the_section_12_attributes_and_nothing_else() {
    let plan = task_plan();
    let items = [task(), group()];
    let document = serde_json::to_value(project::execution(
        &work_plan(),
        [&plan],
        &items,
        [],
        [],
        &[],
    ))
    .unwrap();
    clean(&document, "");
    assert_eq!("active", document["status"]);
    assert_eq!("1a2b3c4d-0000-4000-8000-000000000009", document["replaces"]);
    assert_eq!("2026-03-01T08:01:00Z", document["activation_time"]);
    assert_eq!("p1", document["plans"][0]["plan_id"]);
    let task = &document["items"][0];
    assert_eq!(
        (json!("TASK_EXECUTION"), json!(2), json!(3)),
        (
            task["kind"].clone(),
            task["execution_number"].clone(),
            task["iteration"].clone()
        )
    );
    assert_eq!(
        json!({"terminology": "local", "code": "urgent"}),
        task["priority"]
    );
    assert_eq!("2026-03-01T09:00:00Z", task["due_time"]);
    let group = &document["items"][1];
    assert_eq!(
        ("b2", json!(["t9"])),
        (
            group["chosen_branch"].as_str().unwrap(),
            group["added_items"].clone()
        )
    );
    let summary = serde_json::to_value(project::summary(&work_plan(), None)).unwrap();
    clean(&summary, "");
    assert_eq!(
        BTreeSet::from(["created_time", "definition", "status", "uid"]),
        summary
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    );
    let attended = serde_json::to_value(project::summary(
        &work_plan(),
        Some(Attention {
            condition: AttentionCondition::TaskFailed,
            since: None,
            refusal: None,
            task: Some(AttentionTask {
                item_id: String::from("t1"),
                name: String::from("Check fluid balance"),
                due_time: Some(String::from("2026-03-01T08:30:00Z")),
            }),
        }),
    ))
    .unwrap();
    clean(&attended, "");
    assert_eq!(
        json!({"condition": "task_failed", "task": {"item_id": "t1", "name": "Check fluid balance", "due_time": "2026-03-01T08:30:00Z"}}),
        attended["attention"]
    );
}

/// A proposal of `kind` in `state` whose every attribute section 12 leaves
/// out holds the marker or a patient-derived value.
fn proposal(index: usize, kind: ProposalKind, state: ProposalState) -> Proposal {
    let decided = !matches!(state, ProposalState::Pending);
    Proposal {
        uid: serde_json::from_value(uid(&format!(
            "1a2b3c4d-0000-4000-8000-0000000001{index:02}"
        )))
        .unwrap(),
        work_plan_execution: serde_json::from_value(uid("1a2b3c4d-0000-4000-8000-000000000001"))
            .unwrap(),
        target: serde_json::from_value(uid("1a2b3c4d-0000-4000-8000-000000000004")).unwrap(),
        source: format!("{SECRET}/start"),
        transition: Some(TaskTransition::Enable),
        branch_id: Some(format!("{SECRET}-branch")),
        priority: Some(Box::new(
            serde_json::from_value(json!({"terminology_id": "local", "code_string": SECRET}))
                .unwrap(),
        )),
        arguments: Some(vec![ParameterValue {
            name: format!("{SECRET}-argument"),
            r#type: "Real".to_owned(),
            value: json!(SECRET),
        }]),
        basis: Some(vec![format!("{SECRET}_pressure")]),
        results: Some(vec![serde_json::from_value(uid(DECISION)).unwrap()]),
        state,
        created_time: serde_json::from_value(time("2026-03-01T08:05:00Z")).unwrap(),
        decided_time: decided
            .then(|| Box::new(serde_json::from_value(time("2026-03-01T08:06:00Z")).unwrap())),
        decided_by: decided.then(|| Box::new(serde_json::from_value(person()).unwrap())),
        kind,
    }
}

#[test]
fn a_proposal_of_each_kind_and_state_keeps_its_kind_verb_state_and_times() {
    let kinds = [
        ProposalKind::Enable,
        ProposalKind::Choice,
        ProposalKind::Exit,
        ProposalKind::Trigger,
        ProposalKind::DecisionMove,
        ProposalKind::DataAbsent,
        ProposalKind::Priority,
        ProposalKind::Dispatch,
    ];
    let states = [
        ProposalState::Pending,
        ProposalState::Confirmed,
        ProposalState::Rejected,
        ProposalState::Withdrawn,
    ];
    let proposals: Vec<Proposal> = kinds
        .into_iter()
        .enumerate()
        .flat_map(|(k, kind)| {
            states
                .iter()
                .enumerate()
                .map(move |(s, state)| proposal(k * 4 + s, kind.clone(), state.clone()))
        })
        .collect();
    let document = serde_json::to_value(project::execution(
        &work_plan(),
        [],
        [],
        &proposals,
        [],
        &[],
    ))
    .unwrap();
    clean(&document, "");
    let served = document["proposals"].as_array().unwrap();
    assert_eq!(32, served.len());
    for (record, served) in proposals.iter().zip(served) {
        let decided = record.state.as_str() != "pending";
        let mut expected = json!({
            "uid": record.uid.value(),
            "work_plan_execution": "1a2b3c4d-0000-4000-8000-000000000001",
            "target": "1a2b3c4d-0000-4000-8000-000000000004",
            "kind": record.kind.as_str(),
            "transition": "enable",
            "state": record.state.as_str(),
            "created_time": "2026-03-01T08:05:00Z"
        });
        if decided {
            expected["decided_time"] = json!("2026-03-01T08:06:00Z");
        }
        assert_eq!(&expected, served, "{}", record.kind.as_str());
    }
}

#[test]
fn a_hold_of_each_cause_and_state_keeps_its_cause_outcome_state_and_times() {
    let causes = [
        (HoldCause::Exit, TaskTransition::Cancel),
        (HoldCause::Join, TaskTransition::Abandon),
        (HoldCause::Timeout, TaskTransition::Fail),
        (HoldCause::ExecutionEnd, TaskTransition::Cancel),
    ];
    let states = [
        HoldState::Open,
        HoldState::Acknowledged,
        HoldState::Expired,
        HoldState::Released,
    ];
    let holds: Vec<Hold> = causes
        .iter()
        .enumerate()
        .flat_map(|(c, (cause, outcome))| {
            states.iter().enumerate().map(move |(s, state)| {
                let ended = !matches!(state, HoldState::Open);
                Hold {
                    uid: serde_json::from_value(uid(&format!(
                        "1a2b3c4d-0000-4000-8000-0000000002{:02}",
                        c * 4 + s
                    )))
                    .unwrap(),
                    work_plan_execution: serde_json::from_value(uid(
                        "1a2b3c4d-0000-4000-8000-000000000001",
                    ))
                    .unwrap(),
                    task_execution: serde_json::from_value(uid(
                        "1a2b3c4d-0000-4000-8000-000000000004",
                    ))
                    .unwrap(),
                    cause: cause.clone(),
                    outcome: outcome.clone(),
                    hold_until: (c % 2 == 0).then(|| {
                        Box::new(serde_json::from_value(time("2026-03-01T09:30:00Z")).unwrap())
                    }),
                    state: state.clone(),
                    created_time: serde_json::from_value(time("2026-03-01T09:00:00Z")).unwrap(),
                    ended_time: ended.then(|| {
                        Box::new(serde_json::from_value(time("2026-03-01T09:10:00Z")).unwrap())
                    }),
                }
            })
        })
        .collect();
    let document =
        serde_json::to_value(project::execution(&work_plan(), [], [], [], &holds, &[])).unwrap();
    clean(&document, "");
    let served = document["holds"].as_array().unwrap();
    assert_eq!(16, served.len());
    for (record, served) in holds.iter().zip(served) {
        let mut expected = json!({
            "uid": record.uid.value(),
            "work_plan_execution": "1a2b3c4d-0000-4000-8000-000000000001",
            "task_execution": "1a2b3c4d-0000-4000-8000-000000000004",
            "cause": record.cause.as_str(),
            "outcome": record.outcome.as_str(),
            "state": record.state.as_str(),
            "created_time": "2026-03-01T09:00:00Z"
        });
        if record.hold_until.is_some() {
            expected["hold_until"] = json!("2026-03-01T09:30:00Z");
        }
        if record.state.as_str() != "open" {
            expected["ended_time"] = json!("2026-03-01T09:10:00Z");
        }
        assert_eq!(&expected, served, "{}", record.cause.as_str());
    }
}

#[test]
fn a_history_event_keeps_its_class_verb_and_state_and_no_actor_or_payload() {
    let event: ExecutionEvent = serde_json::from_value(json!({
        "_type": "TASK_TRANSITION_EVENT",
        "sequence": 4,
        "time": time("2026-03-01T08:30:00Z"),
        "source": "user",
        "actor": person(),
        "target": uid("1a2b3c4d-0000-4000-8000-000000000004"),
        "reason": coded("reason"),
        "comment": format!("{SECRET} comment"),
        "change": {"state": "completed", "owner": person(), "ehr_id": uid(EHR)},
        "transition": "finish"
    }))
    .unwrap();
    let document = serde_json::to_value(project::event(&event, 4)).unwrap();
    clean(&document, "");
    assert_eq!(
        json!({"sequence": 4, "class": "TASK_TRANSITION_EVENT", "verb": "finish",
            "time": "2026-03-01T08:30:00Z", "target": "1a2b3c4d-0000-4000-8000-000000000004",
            "state": "completed", "source": "user"}),
        document
    );
    let erased = project::class("DECISION_EVENT").map(|class| project::erased(class, 9));
    assert_eq!(
        Some(json!({"sequence": 9, "class": "DECISION_EVENT", "erased": true})),
        erased.map(|event| serde_json::to_value(event).unwrap())
    );
    assert_eq!(
        None,
        project::class("HISTORY_SEGMENT"),
        "a row of another kind is no event"
    );
}

/// The view of the operator `person` on the case's instance.
fn view<'a>(person: &'a Person, cdr: Option<&str>) -> View<'a> {
    View {
        operator: person,
        operation: "get_execution",
        resource: Some("1a2b3c4d-0000-4000-8000-000000000001"),
        origin: "https://task.ferrotask.test",
        cdr: cdr.map(str::to_owned),
    }
}

/// A read that shows the case's EHR and notes that it ran once polled.
#[expect(
    clippy::unused_async,
    reason = "a view takes the read as a future, which runs only once polled"
)]
async fn read(ran: &AtomicBool) -> Result<Viewed<&'static str>, ApiError> {
    ran.store(true, Ordering::SeqCst);
    Ok(Viewed {
        document: "the instance",
        ehrs: BTreeSet::from([EHR.to_owned()]),
        delivered: 1,
    })
}

/// Asserts that `answer` is the refusal of a view with no access record.
async fn unrecorded<T: std::fmt::Debug>(answer: Result<T, ApiError>) {
    let response = axum::response::IntoResponse::into_response(answer.unwrap_err());
    assert_eq!(StatusCode::SERVICE_UNAVAILABLE, response.status());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let rendered = String::from_utf8(body.to_vec()).unwrap();
    assert!(rendered.contains(UNRECORDED), "{rendered}");
    assert!(!rendered.contains(EHR), "{rendered}");
}

#[tokio::test]
async fn a_view_stores_its_access_record_naming_the_operator_category_ehr_and_origin() {
    let (log, sink) = crate::access::memory();
    let operator = Person::new("operator-1", [Role::Operator]);
    let ran = AtomicBool::new(false);
    let answer = viewed(
        &log,
        view(&operator, Some("https://cdr.example.org/")),
        read(&ran),
    )
    .await;
    assert_eq!("the instance", answer.unwrap());
    let records = sink.records();
    assert_eq!(1, records.len());
    let record = &records[0];
    assert_eq!("operator-1", record.accessor.subject);
    assert!(
        record
            .categories
            .categories()
            .contains_key(&Category::PatientSummary)
    );
    assert_eq!(
        vec![(String::from("https://cdr.example.org/"), EHR.to_owned())],
        record
            .subject
            .ehrs
            .iter()
            .map(|ehr| (ehr.endpoint.clone(), ehr.ehr_id.clone()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec![Some(String::from("https://task.ferrotask.test"))],
        record
            .origins
            .iter()
            .map(|origin| origin.endpoint.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!("get_execution", record.request.operation);
}

#[tokio::test]
async fn a_view_whose_record_has_no_place_reads_nothing() {
    let operator = Person::new("operator-1", [Role::Operator]);
    let ran = AtomicBool::new(false);
    let answer = viewed(
        &crate::access::full(),
        view(&operator, Some("https://cdr.example.org/")),
        read(&ran),
    )
    .await;
    unrecorded(answer).await;
    assert!(!ran.load(Ordering::SeqCst), "the instance is never read");
}

#[tokio::test]
async fn a_view_whose_record_is_lost_withholds_its_answer() {
    let operator = Person::new("operator-1", [Role::Operator]);
    let ran = AtomicBool::new(false);
    let answer = viewed(
        &crate::access::lost(),
        view(&operator, Some("https://cdr.example.org/")),
        read(&ran),
    )
    .await;
    assert!(ran.load(Ordering::SeqCst));
    unrecorded(answer).await;
}

#[tokio::test]
async fn a_view_of_an_ehr_with_no_cdr_named_is_withheld_and_stores_nothing() {
    let (log, sink) = crate::access::memory();
    let operator = Person::new("operator-1", [Role::Operator]);
    let ran = AtomicBool::new(false);
    unrecorded(viewed(&log, view(&operator, None), read(&ran)).await).await;
    assert!(sink.records().is_empty());
}
