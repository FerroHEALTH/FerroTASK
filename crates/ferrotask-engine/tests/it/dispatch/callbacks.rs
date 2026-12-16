// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A callback on an open dispatch: each outcome's move, the refusals, and
//! the entries it reports (PROC 2.0.0 draft, `CALLBACK_NOTIFICATION`).

use super::{CAPTURE, OTHER_EXECUTION, Receiver, answer, execution, notification, underway};
use ferrotask_engine::dispatch::CorrelationId;
use ferrotask_engine::dispatch::exchange::{CallbackError, Dispatches, callback};
use ferrotask_engine::lifecycle::Commits;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;

#[tokio::test]
async fn a_callback_completed_finishes_the_task_and_closes_its_dispatch() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, CAPTURE, "c-1").await;
    assert_eq!(Commits::ToEhr, dispatchable.commits());
    let applied = answer(
        &mut dispatches,
        &dispatchable,
        &notification("c-1", CallbackOutcome::Completed),
    )
    .unwrap();
    assert_eq!(
        Some((TaskTransition::Finish, TaskState::Completed)),
        applied.moved,
        "a callback from the party that did the work completes a task that commits to an EHR"
    );
    assert_eq!(DispatchKind::Callback, applied.record.kind);
    assert_eq!(EventSource::Callback, applied.record.source);
    assert_eq!(Some(CallbackOutcome::Completed), applied.record.outcome);
    let late = callback(
        &mut dispatches,
        &dispatchable,
        &execution(),
        &TaskState::Completed,
        &notification("c-1", CallbackOutcome::Completed),
        |_| true,
    );
    assert_eq!(
        Err(CallbackError::NoOpenDispatch),
        late,
        "an ended dispatch"
    );
}

#[tokio::test]
async fn a_callback_for_an_unknown_dispatch_is_refused() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let refused = answer(
        &mut dispatches,
        &dispatchable,
        &notification("c-unknown", CallbackOutcome::Completed),
    );
    assert_eq!(Err(CallbackError::NoOpenDispatch), refused);
    assert!(dispatches.open(&CorrelationId::new("c-1")).is_some());
}

#[tokio::test]
async fn a_callback_names_its_own_task_execution() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let refused = callback(
        &mut dispatches,
        &dispatchable,
        &HierObjectId::new(OTHER_EXECUTION).unwrap(),
        &TaskState::Underway,
        &notification("c-1", CallbackOutcome::Completed),
        |_| true,
    );
    assert_eq!(Err(CallbackError::OtherTask), refused);
}

#[tokio::test]
async fn accepted_and_in_progress_on_an_underway_task_change_no_state() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    for outcome in [CallbackOutcome::Accepted, CallbackOutcome::InProgress] {
        let applied = answer(
            &mut dispatches,
            &dispatchable,
            &notification("c-1", outcome.clone()),
        )
        .unwrap();
        assert_eq!(None, applied.moved, "{outcome:?}");
        assert_eq!(Some(outcome), applied.record.outcome);
    }
    assert!(dispatches.open(&CorrelationId::new("c-1")).is_some());
}

#[tokio::test]
async fn suspended_and_in_progress_suspend_and_resume_the_task() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let suspended = answer(
        &mut dispatches,
        &dispatchable,
        &notification("c-1", CallbackOutcome::Suspended),
    )
    .unwrap();
    assert_eq!(
        Some((TaskTransition::Suspend, TaskState::Suspended)),
        suspended.moved
    );
    let resumed = callback(
        &mut dispatches,
        &dispatchable,
        &execution(),
        &TaskState::Suspended,
        &notification("c-1", CallbackOutcome::InProgress),
        |_| true,
    )
    .unwrap();
    assert_eq!(
        Some((TaskTransition::Resume, TaskState::Underway)),
        resumed.moved
    );
}

#[tokio::test]
async fn failed_and_rejected_fail_the_task() {
    for outcome in [CallbackOutcome::Failed, CallbackOutcome::Rejected] {
        let receiver = Receiver::default();
        let mut dispatches = Dispatches::default();
        let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
        let applied = answer(
            &mut dispatches,
            &dispatchable,
            &notification("c-1", outcome.clone()),
        )
        .unwrap();
        assert_eq!(
            Some((TaskTransition::Fail, TaskState::Failed)),
            applied.moved,
            "{outcome:?}"
        );
        assert!(dispatches.open(&CorrelationId::new("c-1")).is_none());
    }
}

#[tokio::test]
async fn an_outcome_with_no_transition_from_the_state_is_refused() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let refused = callback(
        &mut dispatches,
        &dispatchable,
        &execution(),
        &TaskState::Suspended,
        &notification("c-1", CallbackOutcome::Suspended),
        |_| true,
    );
    assert!(
        matches!(refused, Err(CallbackError::NoTransition(_))),
        "{refused:?}"
    );
}

fn entry(id: &str) -> LocatableRef {
    serde_json::from_str(&format!(
        r#"{{"_type": "LOCATABLE_REF", "namespace": "local", "type": "OBSERVATION",
            "id": {{"_type": "OBJECT_VERSION_ID", "value": "{id}::ferroehr.test::1"}}}}"#
    ))
    .unwrap()
}

#[tokio::test]
async fn reported_entries_of_the_task_s_ehr_are_kept() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let mut completed = notification("c-1", CallbackOutcome::Completed);
    completed.entries = Some(vec![entry("8849182c-82ad-4088-a07f-48ead4180515")]);
    let applied = answer(&mut dispatches, &dispatchable, &completed).unwrap();
    assert_eq!(completed.entries.unwrap(), applied.reported_entries);
}

#[tokio::test]
async fn a_callback_with_an_entry_of_another_ehr_is_refused() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let mut completed = notification("c-1", CallbackOutcome::Completed);
    completed.entries = Some(vec![entry("8849182c-82ad-4088-a07f-48ead4180515")]);
    let refused = callback(
        &mut dispatches,
        &dispatchable,
        &execution(),
        &TaskState::Underway,
        &completed,
        |_| false,
    );
    assert_eq!(Err(CallbackError::EntriesOutsideEhr), refused);
    assert!(dispatches.open(&CorrelationId::new("c-1")).is_some());
}

/// The testkit's fixture CDR, which holds one composition in one EHR.
fn fixture_cdr() -> ferrotask_testkit::cdr::FixtureCdr {
    ferrotask_testkit::cdr::FixtureCdr::from_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/ferrotask-testkit/fixtures/cdr"),
    )
    .unwrap()
}

#[tokio::test]
async fn a_callback_entry_outside_the_task_s_patient_s_ehr_is_refused_and_moves_nothing() {
    // NOTE: PROC 2.0.0 draft, "Group subjects": an engine refuses a callback for any other EHR.
    let version = "8849182c-82ad-4088-a07f-48ead4180515";
    for (home, accepted) in [
        ("7d44b88c-4199-4bad-97dc-d78268e01398", true),
        ("0b5c1e2d-3f4a-4b6c-8d7e-9f0a1b2c3d4e", false),
    ] {
        let receiver = Receiver::default();
        let mut dispatches = Dispatches::default();
        let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
        let mut completed = notification("c-1", CallbackOutcome::Completed);
        completed.entries = Some(vec![entry(version)]);
        let home = HierObjectId::new(home).unwrap();
        let placement = ferrotask_engine::patient::place(
            &fixture_cdr(),
            Some(&home),
            completed.entries.clone().unwrap(),
        )
        .await
        .unwrap();
        let applied = callback(
            &mut dispatches,
            &dispatchable,
            &execution(),
            &TaskState::Underway,
            &completed,
            |entry| placement.holds(entry),
        );
        if accepted {
            assert_eq!(vec![entry(version)], applied.unwrap().reported_entries);
            assert!(dispatches.open(&CorrelationId::new("c-1")).is_none());
        } else {
            assert_eq!(Err(CallbackError::EntriesOutsideEhr), applied);
            assert!(dispatches.open(&CorrelationId::new("c-1")).is_some());
        }
    }
}
