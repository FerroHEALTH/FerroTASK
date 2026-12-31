// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EHR a task's entries belong to (PROC 2.0.0 draft, "Group subjects",
//! `TASK_EXECUTION.Inv_entries_per_patient`): the home of a task in an
//! individual and in a group-subject execution, the refusal of a commit
//! and of entries for another EHR.

use crate::fixture::{blank_task, cdr, uid};
use ferrotask_engine::cdr::EhrId;
use ferrotask_engine::patient::{self, PatientRefusal};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;

/// The EHR the testkit's fixture CDR holds the one composition in.
const HELD_IN: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
/// The fixture composition's version.
const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";
/// Another patient's EHR.
const OTHER: &str = "0b5c1e2d-3f4a-4b6c-8d7e-9f0a1b2c3d4e";

fn ehr(id: &str) -> HierObjectId {
    HierObjectId::new(id).unwrap()
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

fn execution(subject_kind: SubjectKind, ehr_id: Option<HierObjectId>) -> WorkPlanExecution {
    WorkPlanExecution {
        uid: uid(700),
        definition: DefinitionId {
            value: "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0".to_owned(),
        },
        manifest: None,
        modules: None,
        subject_kind,
        subject: Box::new(PartyProxy::PartySelf(PartySelf { external_ref: None })),
        ehr_id,
        time_zone: "Europe/Amsterdam".to_owned(),
        encounter: None,
        based_on: None,
        part_of: None,
        replaces: None,
        replaced_by: None,
        status: ExecutionStatus::Active,
        created_time: at(),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        history_head: uid(702),
    }
}

fn task(parent: Option<HierObjectId>, ehr_id: Option<HierObjectId>) -> TaskExecution {
    TaskExecution {
        uid: uid(1),
        plan_execution: uid(800),
        item_id: "draw".to_owned(),
        parent,
        ehr_id,
        state: TaskState::Underway,
        ..blank_task()
    }
}

fn group(n: u32, parent: Option<HierObjectId>, ehr_id: Option<HierObjectId>) -> GroupExecution {
    GroupExecution {
        uid: uid(n),
        plan_execution: uid(800),
        item_id: format!("g{n}"),
        execution_number: 1,
        iteration: None,
        parent,
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id,
        state: TaskState::Underway,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        chosen_branch: None,
        added_items: None,
    }
}

fn entry(version: &str) -> LocatableRef {
    serde_json::from_str(&format!(
        r#"{{"_type": "LOCATABLE_REF", "namespace": "local", "type": "OBSERVATION",
            "id": {{"_type": "OBJECT_VERSION_ID", "value": "{version}"}}}}"#
    ))
    .unwrap()
}

#[test]
fn an_individual_execution_s_entries_belong_to_its_ehr() {
    let execution = execution(SubjectKind::Individual, Some(ehr(HELD_IN)));
    let task = task(Some(uid(900)), None);
    assert_eq!(Some(&ehr(HELD_IN)), patient::home(&execution, &task, &[]));
}

#[test]
fn a_group_task_s_entries_belong_to_its_own_or_its_nearest_focused_item_s_ehr() {
    let execution = execution(SubjectKind::Group, None);
    let outer = group(900, None, Some(ehr(OTHER)));
    let inner = group(901, Some(uid(900)), Some(ehr(HELD_IN)));
    let plain = group(902, Some(uid(901)), None);
    let groups = [outer, inner, plain];
    assert_eq!(
        Some(&ehr(HELD_IN)),
        patient::home(&execution, &task(Some(uid(902)), None), &groups),
        "the nearest enclosing item execution with an ehr_id"
    );
    assert_eq!(
        Some(&ehr(OTHER)),
        patient::home(&execution, &task(Some(uid(902)), Some(ehr(OTHER))), &groups),
        "the task's own ehr_id"
    );
    assert_eq!(
        None,
        patient::home(&execution, &task(Some(uid(999)), None), &groups),
        "no focused item execution"
    );
}

#[test]
fn a_commit_to_another_ehr_is_refused() {
    let home = ehr(HELD_IN);
    assert_eq!(Ok(()), patient::commit(Some(&home), &EhrId::new(HELD_IN)));
    assert_eq!(
        Err(PatientRefusal::OtherEhr),
        patient::commit(Some(&home), &EhrId::new(OTHER))
    );
    assert_eq!(
        Err(PatientRefusal::NoPatient),
        patient::commit(None, &EhrId::new(HELD_IN))
    );
}

#[tokio::test]
async fn entries_held_in_the_task_s_ehr_are_placed() {
    let home = ehr(HELD_IN);
    let placement = patient::place(&cdr(), Some(&home), vec![entry(VERSION)])
        .await
        .unwrap();
    assert!(placement.holds(&entry(VERSION)));
    assert_eq!(Ok(vec![entry(VERSION)]), placement.into_entries());
}

#[tokio::test]
async fn an_entry_of_another_ehr_is_refused() {
    let home = ehr(OTHER);
    let placement = patient::place(&cdr(), Some(&home), vec![entry(VERSION)])
        .await
        .unwrap();
    assert!(!placement.holds(&entry(VERSION)));
    assert_eq!(
        Err(PatientRefusal::EntryOutside(0)),
        placement.into_entries()
    );
}

#[tokio::test]
async fn entries_of_a_task_with_no_ehr_are_refused_without_asking_the_cdr() {
    let cdr = cdr();
    let placement = patient::place(&cdr, None, vec![entry(VERSION)])
        .await
        .unwrap();
    assert_eq!(Vec::<ferrotask_testkit::cdr::Call>::new(), cdr.calls());
    assert_eq!(Err(PatientRefusal::NoPatient), placement.into_entries());
    let none = patient::place(&cdr, None, Vec::new()).await.unwrap();
    assert_eq!(Ok(Vec::new()), none.into_entries());
}

// NOTE: PROC 2.0.0 draft, REST binding, UPDATE_TASK_TRANSITION.composition: a `finish` is refused for an entry of a version whose state is not complete.
#[tokio::test]
async fn a_placement_says_when_an_entry_is_of_a_version_that_is_not_complete() {
    use ferrotask_engine::cdr::{
        CdrPort as _, LifecycleCode, StoredVersion, VersionContent, VersionUid,
    };
    let home = ehr(HELD_IN);
    for (code, unfinished) in [("532", false), ("553", true), ("801", true), ("800", true)] {
        let read = cdr()
            .composition(&EhrId::new(HELD_IN), &VersionUid::new(VERSION))
            .await
            .unwrap()
            .unwrap();
        let cdr = cdr().with_version(
            EhrId::new(HELD_IN),
            StoredVersion {
                uid: VersionUid::new(VERSION),
                state: LifecycleCode::of(Some(code)),
                preceding: None,
                committed: None,
                content: VersionContent::Composition(read),
            },
        );
        let placement = patient::place(&cdr, Some(&home), vec![entry(VERSION)])
            .await
            .unwrap();
        assert_eq!(unfinished, placement.unfinished(), "{code}");
        assert!(placement.holds(&entry(VERSION)), "{code}");
    }
}
