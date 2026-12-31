// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every operator document, populated in full, names only the attributes
//! `docs/architecture.md` section 12 keeps, and a document naming one it
//! leaves out is refused.

#![expect(
    clippy::disallowed_types,
    reason = "the documents are read and written as JSON, their wire form"
)]

use ferrotask_operator_api::execution::{
    Attention, AttentionCondition, AttentionTask, Code, ExecutionPage, ExecutionSummary, Hold,
    ItemExecution, ItemKind, Proposal, TaskPlanExecution, WorkPlanExecution,
};
use ferrotask_operator_api::history::{EventClass, HistoryEvent, HistoryPage};
use serde_json::Value;

/// The attributes of the draft's records and events no document carries.
const LEFT_OUT: [&str; 20] = [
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
    "context",
    "actor",
    "reason",
    "comment",
    "change",
    "arguments",
    "basis",
    "results",
    "decided_by",
];

fn item(kind: ItemKind) -> ItemExecution {
    ItemExecution {
        kind,
        uid: "item-1".to_owned(),
        plan_execution: "plan-1".to_owned(),
        item_id: "t1".to_owned(),
        execution_number: 1,
        iteration: Some(2),
        parent: Some("group-1".to_owned()),
        retry_of: Some("item-0".to_owned()),
        started_execution: Some("execution-2".to_owned()),
        state: "available".to_owned(),
        available_time: Some("2026-03-01T08:00:00Z".to_owned()),
        earliest_start: Some("2026-03-01T08:00:00Z".to_owned()),
        due_time: Some("2026-03-01T09:00:00Z".to_owned()),
        start_time: Some("2026-03-01T08:10:00Z".to_owned()),
        end_time: Some("2026-03-01T08:20:00Z".to_owned()),
        priority: Some(Code {
            terminology: "local".to_owned(),
            code: "urgent".to_owned(),
        }),
        chosen_branch: Some("b1".to_owned()),
        added_items: vec!["t9".to_owned()],
        document_waits: true,
    }
}

fn execution() -> WorkPlanExecution {
    WorkPlanExecution {
        uid: "execution-1".to_owned(),
        definition: "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0".to_owned(),
        replaces: Some("execution-0".to_owned()),
        replaced_by: Some("execution-3".to_owned()),
        status: "active".to_owned(),
        created_time: "2026-03-01T07:59:00Z".to_owned(),
        activation_time: Some("2026-03-01T08:00:00Z".to_owned()),
        timeline_origin: Some("2026-03-01T08:00:00Z".to_owned()),
        termination_time: Some("2026-03-01T10:00:00Z".to_owned()),
        document_waits: true,
        plans: vec![TaskPlanExecution {
            uid: "plan-1".to_owned(),
            work_plan_execution: "execution-1".to_owned(),
            plan_id: "p1".to_owned(),
            execution_number: 1,
            started_by: Some("item-7".to_owned()),
            status: "active".to_owned(),
            start_time: Some("2026-03-01T08:00:00Z".to_owned()),
            end_time: Some("2026-03-01T10:00:00Z".to_owned()),
        }],
        items: vec![
            item(ItemKind::TaskExecution),
            item(ItemKind::GroupExecution),
        ],
        proposals: vec![Proposal {
            uid: "proposal-1".to_owned(),
            work_plan_execution: "execution-1".to_owned(),
            target: "item-1".to_owned(),
            kind: "enable".to_owned(),
            transition: Some("enable".to_owned()),
            state: "confirmed".to_owned(),
            created_time: "2026-03-01T08:05:00Z".to_owned(),
            decided_time: Some("2026-03-01T08:06:00Z".to_owned()),
        }],
        holds: vec![Hold {
            uid: "hold-1".to_owned(),
            work_plan_execution: "execution-1".to_owned(),
            task_execution: "item-1".to_owned(),
            cause: "exit".to_owned(),
            outcome: "cancel".to_owned(),
            hold_until: Some("2026-03-01T09:30:00Z".to_owned()),
            state: "acknowledged".to_owned(),
            created_time: "2026-03-01T09:00:00Z".to_owned(),
            ended_time: Some("2026-03-01T09:10:00Z".to_owned()),
        }],
    }
}

fn history() -> HistoryPage {
    HistoryPage {
        events: vec![
            HistoryEvent {
                sequence: 1,
                class: EventClass::TaskTransitionEvent,
                verb: Some("finish".to_owned()),
                time: Some("2026-03-01T08:20:00Z".to_owned()),
                target: Some("item-1".to_owned()),
                state: Some("completed".to_owned()),
                source: Some("user".to_owned()),
                erased: false,
            },
            HistoryEvent {
                sequence: 2,
                class: EventClass::DecisionEvent,
                verb: None,
                time: None,
                target: None,
                state: None,
                source: None,
                erased: true,
            },
        ],
    }
}

/// Every member name of `document` at any depth.
fn names(document: &Value, into: &mut Vec<String>) {
    match document {
        Value::Object(members) => {
            for (name, value) in members {
                into.push(name.clone());
                names(value, into);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| names(item, into)),
        _ => {}
    }
}

#[test]
fn no_document_names_an_attribute_section_12_leaves_out() {
    let page = ExecutionPage {
        executions: vec![ExecutionSummary {
            uid: "execution-1".to_owned(),
            definition: "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0".to_owned(),
            status: "active".to_owned(),
            created_time: "2026-03-01T07:59:00Z".to_owned(),
            attention: Some(Attention {
                condition: AttentionCondition::TimerOverdue,
                since: Some("2026-03-01T08:30:00Z".to_owned()),
                refusal: None,
                task: Some(AttentionTask {
                    item_id: "t1".to_owned(),
                    name: "Check fluid balance".to_owned(),
                    due_time: Some("2026-03-01T08:30:00Z".to_owned()),
                }),
            }),
        }],
        continuation: Some("1772351940000000_execution-1".to_owned()),
    };
    for document in [
        serde_json::to_value(page).unwrap(),
        serde_json::to_value(execution()).unwrap(),
        serde_json::to_value(history()).unwrap(),
    ] {
        let mut found = Vec::new();
        names(&document, &mut found);
        for name in &found {
            assert!(!LEFT_OUT.contains(&name.as_str()), "{name} is left out");
        }
    }
}

#[test]
fn every_document_reads_back_as_it_was_written() {
    let written = serde_json::to_value(execution()).unwrap();
    assert_eq!(
        execution(),
        serde_json::from_value::<WorkPlanExecution>(written).unwrap()
    );
    let written = serde_json::to_value(history()).unwrap();
    assert_eq!(
        history(),
        serde_json::from_value::<HistoryPage>(written).unwrap()
    );
}

#[test]
fn a_document_naming_a_left_out_attribute_is_refused() {
    for left_out in LEFT_OUT {
        let mut execution = serde_json::to_value(execution()).unwrap();
        execution[left_out] = Value::from("7d1c2b3a-0000-4e5f-8a9b-0c1d2e3f4a5b");
        assert!(
            serde_json::from_value::<WorkPlanExecution>(execution).is_err(),
            "{left_out} is refused on an execution"
        );
        let mut page = serde_json::to_value(history()).unwrap();
        page["events"][0][left_out] = Value::from("operator-1");
        assert!(
            serde_json::from_value::<HistoryPage>(page).is_err(),
            "{left_out} is refused on an event"
        );
    }
}

#[test]
fn an_erased_event_says_so_and_a_kept_one_names_no_erasure() {
    let written = serde_json::to_value(history()).unwrap();
    assert_eq!(Value::Null, written["events"][0]["erased"]);
    assert_eq!(Value::Bool(true), written["events"][1]["erased"]);
    assert_eq!(
        serde_json::json!({"sequence": 2, "class": "DECISION_EVENT", "erased": true}),
        written["events"][1]
    );
}

#[test]
fn a_proposal_naming_what_its_move_rests_on_is_refused() {
    for left_out in [
        "source",
        "branch_id",
        "priority",
        "arguments",
        "basis",
        "results",
        "decided_by",
    ] {
        let mut execution = serde_json::to_value(execution()).unwrap();
        execution["proposals"][0][left_out] = Value::from("systolic_pressure");
        assert!(
            serde_json::from_value::<WorkPlanExecution>(execution).is_err(),
            "{left_out} is refused on a proposal"
        );
    }
}

#[test]
fn a_hold_naming_an_attribute_the_draft_does_not_give_it_is_refused() {
    let mut execution = serde_json::to_value(execution()).unwrap();
    execution["holds"][0]["performer"] = Value::from("operator-1");
    assert!(serde_json::from_value::<WorkPlanExecution>(execution).is_err());
}
