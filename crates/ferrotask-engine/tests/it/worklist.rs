// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The worklist of the PROC 2.0.0 draft ("Worklist operations", rule W1):
//! who sees a task, the `WORKLIST_FILTER` members, the `WORKLIST_ENTRY` and
//! the draft's order.

#![expect(
    clippy::disallowed_types,
    reason = "the records are built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::worklist::{
    Offered, Viewer, WorklistError, matches, order, party_ref, visible,
};
use ferrotask_tp::priority::Priority;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::execution::worklist_entry::WorklistEntry;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::{Value, json};

fn uid(n: u32) -> String {
    format!("6f1d2a3b-0000-4000-8000-{n:012}")
}

fn coded(terminology: &str, code: &str) -> Value {
    json!({
        "_type": "DV_CODED_TEXT",
        "value": code,
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": terminology},
            "code_string": code
        }
    })
}

fn term(terminology: &str, code: &str) -> Value {
    json!({"_type": "Terminology_code", "terminology_id": terminology, "code_string": code})
}

fn role(code: &str) -> DvCodedText {
    serde_json::from_value(coded("local", code)).unwrap()
}

fn person(id: &str) -> Value {
    json!({
        "_type": "PARTY_IDENTIFIED",
        "external_ref": {
            "_type": "PARTY_REF",
            "namespace": "ferrotask",
            "type": "PERSON",
            "id": {"_type": "GENERIC_ID", "value": id, "scheme": "subject"}
        }
    })
}

fn party(id: &str) -> PartyProxy {
    serde_json::from_value(person(id)).unwrap()
}

fn execution() -> WorkPlanExecution {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid(900)},
        "definition": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"},
        "subject_kind": "individual",
        "subject": {"_type": "PARTY_SELF", "external_ref": {
            "_type": "PARTY_REF", "namespace": "patients", "type": "PERSON",
            "id": {"_type": "GENERIC_ID", "value": "p-1", "scheme": "local"}
        }},
        "time_zone": "Europe/Amsterdam",
        "status": "active",
        "created_time": {"_type": "Iso8601_date_time", "value": "2027-01-04T08:00:00Z"},
        "history_head": {"_type": "HIER_OBJECT_ID", "value": uid(901)}
    }))
    .unwrap()
}

/// A performable task whose performer names `roles`, merged with `extra`.
fn item(roles: &[&str], extra: &Value) -> PlanItem {
    let mut item = json!({
        "_type": "PERFORMABLE_TASK",
        "id": "give_fluids",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "give fluids"},
        "required": true,
        "performer": {
            "_type": "PERFORMER_SPEC",
            "roles": roles.iter().map(|code| coded("local", code)).collect::<Vec<_>>(),
            "location": coded("local", "ward-3")
        }
    });
    if let (Some(item), Some(extra)) = (item.as_object_mut(), extra.as_object()) {
        item.extend(extra.clone());
    }
    serde_json::from_value(item).unwrap()
}

fn task(n: u32, extra: &Value) -> TaskExecution {
    let mut task = json!({
        "_type": "TASK_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid(n)},
        "plan_execution": {"_type": "HIER_OBJECT_ID", "value": uid(800)},
        "item_id": "give_fluids",
        "execution_number": 1,
        "discretionary": false,
        "state": "available"
    });
    if let (Some(task), Some(extra)) = (task.as_object_mut(), extra.as_object()) {
        task.extend(extra.clone());
    }
    serde_json::from_value(task).unwrap()
}

fn at(value: &str) -> Value {
    json!({"_type": "Iso8601_date_time", "value": value})
}

fn offered<'a>(
    task: &'a TaskExecution,
    execution: &'a WorkPlanExecution,
    item: &'a PlanItem,
) -> Offered<'a> {
    Offered {
        task,
        execution,
        item,
        refined: None,
        pending_proposal: None,
        open_hold: None,
    }
}

fn entry(n: u32, extra: &Value) -> WorklistEntry {
    let execution = execution();
    let item = item(&["nurse"], &json!({}));
    let task = task(n, extra);
    offered(&task, &execution, &item).entry()
}

fn uids(entries: &[WorklistEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| entry.task_execution.value().to_owned())
        .collect()
}

#[test]
fn a_viewer_sees_a_task_by_a_role_its_performer_names() {
    let execution = execution();
    let item = item(&["nurse", "physician"], &json!({}));
    let task = task(1, &json!({}));
    let me = party("u-1");
    let offered = offered(&task, &execution, &item);
    assert!(visible(
        &offered,
        &Viewer {
            party: &me,
            roles: &[role("physician")]
        }
    ));
    assert!(
        !visible(
            &offered,
            &Viewer {
                party: &me,
                roles: &[role("pharmacist")]
            }
        ),
        "a role the performer names none of hides the task"
    );
}

#[test]
fn a_viewer_sees_a_task_they_own_whatever_their_roles() {
    let execution = execution();
    let item = item(&["nurse"], &json!({}));
    let task = task(1, &json!({"owner": person("u-1")}));
    let me = party("u-1");
    assert!(visible(
        &offered(&task, &execution, &item),
        &Viewer {
            party: &me,
            roles: &[]
        }
    ));
    let other = party("u-2");
    assert!(
        !visible(
            &offered(&task, &execution, &item),
            &Viewer {
                party: &other,
                roles: &[]
            }
        ),
        "another person's claimed task with no role of theirs stays hidden"
    );
}

#[test]
fn a_role_matches_by_terminology_and_code_not_by_text() {
    let execution = execution();
    let item = item(&["nurse"], &json!({}));
    let task = task(1, &json!({}));
    let me = party("u-1");
    let other_terminology: DvCodedText =
        serde_json::from_value(coded("SNOMED-CT", "nurse")).unwrap();
    assert!(!visible(
        &offered(&task, &execution, &item),
        &Viewer {
            party: &me,
            roles: &[other_terminology]
        }
    ));
}

#[test]
fn the_entry_carries_the_task_and_its_execution() {
    let execution = execution();
    let item = item(&["nurse"], &json!({}));
    let task = task(
        1,
        &json!({"priority": term("openehr", "urgent"), "due_time": at("2027-01-04T10:00:00Z")}),
    );
    let proposal = HierObjectId::new(uid(70)).unwrap();
    let mut offered = offered(&task, &execution, &item);
    offered.pending_proposal = Some(&proposal);
    let entry = offered.entry();
    assert_eq!(task.uid, entry.task_execution);
    assert_eq!(execution.uid, entry.work_plan_execution);
    assert_eq!(execution.definition, entry.definition);
    let openehr_rm::v1_2::data_types::text::dv_text::DvText::DvText(name) = &entry.name else {
        panic!("the item's name is a DV_TEXT");
    };
    assert_eq!("give fluids", name.value);
    assert_eq!(TaskState::Available, entry.state);
    assert_eq!(
        Some(Priority::Urgent),
        entry.priority.as_deref().and_then(Priority::of)
    );
    assert_eq!(Some(proposal), entry.pending_proposal);
    assert_eq!(None, entry.open_hold);
    assert!(
        entry.is_coordination,
        "a task with no entry action commits nothing to an EHR"
    );
}

#[test]
fn a_task_that_commits_to_an_ehr_is_no_coordination_task() {
    let execution = execution();
    let item = item(
        &["nurse"],
        &json!({"action": {
            "_type": "ENTRY_ACTION",
            "template_id": {"_type": "TEMPLATE_ID", "value": "fluids.administration.v1"}
        }}),
    );
    let task = task(1, &json!({}));
    assert!(!offered(&task, &execution, &item).entry().is_coordination);
}

#[test]
fn the_order_is_priority_then_due_then_available_then_uid() {
    let entries = vec![
        entry(1, &json!({})),
        entry(2, &json!({"priority": term("openehr", "routine")})),
        entry(3, &json!({"priority": term("openehr", "stat")})),
        entry(
            4,
            &json!({"priority": term("openehr", "urgent"), "due_time": at("2027-01-04T11:00:00Z")}),
        ),
        entry(
            5,
            &json!({"priority": term("openehr", "urgent"), "due_time": at("2027-01-04T10:00:00Z")}),
        ),
        entry(6, &json!({"priority": term("openehr", "asap")})),
        entry(7, &json!({"priority": term("local", "very-high")})),
        entry(8, &json!({"priority": term("openehr", "urgent")})),
    ];
    let ordered = order(entries).unwrap();
    assert_eq!(
        vec![
            uid(3),
            uid(6),
            uid(5),
            uid(4),
            uid(8),
            uid(2),
            uid(1),
            uid(7)
        ],
        uids(&ordered),
        "stat, asap, urgent by due time with none last, routine, then any other code and none by uid"
    );
}

#[test]
fn ties_on_priority_and_due_time_order_by_available_time_then_uid_twice_alike() {
    let due = at("2027-01-04T10:00:00Z");
    let entries = || {
        vec![
            entry(
                14,
                &json!({"priority": term("openehr", "urgent"), "due_time": due}),
            ),
            entry(
                11,
                &json!({"priority": term("openehr", "urgent"), "due_time": due,
                "available_time": at("2027-01-04T09:00:00Z")}),
            ),
            entry(
                12,
                &json!({"priority": term("openehr", "urgent"), "due_time": due,
                "available_time": at("2027-01-04T08:00:00Z")}),
            ),
            entry(
                13,
                &json!({"priority": term("openehr", "urgent"), "due_time": due}),
            ),
        ]
    };
    let first = order(entries()).unwrap();
    let mut reversed = entries();
    reversed.reverse();
    let second = order(reversed).unwrap();
    assert_eq!(vec![uid(12), uid(11), uid(13), uid(14)], uids(&first));
    assert_eq!(
        uids(&first),
        uids(&second),
        "rule W1: the defined order, twice in a row"
    );
}

#[test]
fn an_unreadable_due_time_is_refused_not_sorted() {
    let entries = vec![entry(1, &json!({"due_time": at("tomorrow")}))];
    assert_eq!(Err(WorklistError::Instant), order(entries));
}

#[test]
fn a_priority_code_reads_only_from_the_openehr_task_priority_group() {
    for priority in Priority::ALL {
        let coded = priority.coded();
        assert_eq!(Some(priority), Priority::of(&code(&coded)));
        assert_eq!("openehr", coded.defining_code.terminology_id.value);
    }
    let local: DvCodedText = serde_json::from_value(coded("local", "stat")).unwrap();
    assert_eq!(None, Priority::of(&code(&local)));
}

fn filter(members: &Value) -> WorklistFilter {
    let mut filter = json!({"_type": "WORKLIST_FILTER"});
    if let (Some(filter), Some(members)) = (filter.as_object_mut(), members.as_object()) {
        filter.extend(members.clone());
    }
    serde_json::from_value(filter).unwrap()
}

fn passes(members: &Value, task_extra: &Value) -> bool {
    let execution = execution();
    let item = item(&["nurse"], &json!({}));
    let task = task(1, task_extra);
    matches(&filter(members), &offered(&task, &execution, &item)).unwrap()
}

#[test]
fn the_default_states_are_available_underway_and_suspended() {
    for state in ["available", "underway", "suspended"] {
        assert!(passes(&json!({}), &json!({"state": state})), "{state}");
    }
    for state in ["planned", "completed", "cancelled"] {
        assert!(!passes(&json!({}), &json!({"state": state})), "{state}");
    }
    assert!(passes(
        &json!({"states": ["planned"]}),
        &json!({"state": "planned"})
    ));
}

#[test]
fn the_role_and_location_members_read_the_performer() {
    assert!(passes(
        &json!({"roles": [coded("local", "nurse")]}),
        &json!({})
    ));
    assert!(!passes(
        &json!({"roles": [coded("local", "physician")]}),
        &json!({})
    ));
    assert!(passes(
        &json!({"location": coded("local", "ward-3")}),
        &json!({})
    ));
    assert!(!passes(
        &json!({"location": coded("local", "ward-4")}),
        &json!({})
    ));
}

#[test]
fn the_owner_and_unowned_members_read_the_owner() {
    let owner_ref = person("u-1")["external_ref"].clone();
    assert!(passes(
        &json!({"owner": owner_ref}),
        &json!({"owner": person("u-1")})
    ));
    assert!(!passes(
        &json!({"owner": owner_ref}),
        &json!({"owner": person("u-2")})
    ));
    assert!(!passes(&json!({"owner": owner_ref}), &json!({})));
    assert!(passes(&json!({"unowned": true}), &json!({})));
    assert!(!passes(
        &json!({"unowned": true}),
        &json!({"owner": person("u-1")})
    ));
    assert!(passes(
        &json!({"unowned": false}),
        &json!({"owner": person("u-1")})
    ));
}

#[test]
fn the_subject_member_reads_the_execution_subject_or_the_focus() {
    let patient = json!({"_type": "PARTY_REF", "namespace": "patients", "type": "PERSON",
        "id": {"_type": "GENERIC_ID", "value": "p-1", "scheme": "local"}});
    let other = json!({"_type": "PARTY_REF", "namespace": "patients", "type": "PERSON",
        "id": {"_type": "GENERIC_ID", "value": "p-2", "scheme": "local"}});
    assert!(passes(&json!({"subjects": [patient]}), &json!({})));
    assert!(!passes(&json!({"subjects": [other]}), &json!({})));
    assert!(passes(
        &json!({"subjects": [other]}),
        &json!({"focus": other})
    ));
}

#[test]
fn the_definition_priority_due_and_coordination_members() {
    let mine = json!({"_type": "DEFINITION_ID",
        "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"});
    let other = json!({"_type": "DEFINITION_ID",
        "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.discharge.v1.0.0"});
    assert!(passes(&json!({"definitions": [mine]}), &json!({})));
    assert!(!passes(&json!({"definitions": [other]}), &json!({})));
    let urgent = json!({"priority": term("openehr", "urgent")});
    assert!(passes(
        &json!({"priorities": [term("openehr", "urgent")]}),
        &urgent
    ));
    assert!(!passes(
        &json!({"priorities": [term("openehr", "stat")]}),
        &urgent
    ));
    assert!(!passes(
        &json!({"priorities": [term("openehr", "urgent")]}),
        &json!({})
    ));
    let due = json!({"due_time": at("2027-01-04T10:00:00Z")});
    assert!(passes(
        &json!({"due_before": at("2027-01-04T11:00:00Z")}),
        &due
    ));
    assert!(!passes(
        &json!({"due_before": at("2027-01-04T10:00:00Z")}),
        &due
    ));
    assert!(!passes(
        &json!({"due_before": at("2027-01-04T11:00:00Z")}),
        &json!({})
    ));
    assert!(passes(&json!({"coordination_only": true}), &json!({})));
}

#[test]
fn a_party_ref_is_read_from_every_party_proxy_form() {
    let identified = party("u-1");
    assert_eq!(
        Some("ferrotask"),
        party_ref(&identified).map(|reference| reference.namespace.as_str())
    );
    let unnamed: PartyProxy = serde_json::from_value(json!({"_type": "PARTY_SELF"})).unwrap();
    assert_eq!(None, party_ref(&unnamed));
}

/// The `TERMINOLOGY_CODE` a coded text's defining code names.
fn code(
    coded: &DvCodedText,
) -> openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode {
    openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode {
        terminology_id: coded.defining_code.terminology_id.value.clone(),
        terminology_version: None,
        code_string: coded.defining_code.code_string.clone(),
        uri: None,
    }
}
