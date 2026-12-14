// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Dispatch tasks against a stubbed receiver (PROC 2.0.0 draft,
//! `DISPATCH_TASK` and its kinds, `CALLBACK_NOTIFICATION`, `TIMEOUT_SPEC`,
//! "Task lifecycle, Transitions" and "Interruption of underway work").

use std::sync::Mutex;

use ferrotask_engine::dispatch::exchange::{
    Callback, CallbackError, Dispatches, EndError, SendError, callback, end_wait, send, timed_out,
};
use ferrotask_engine::dispatch::resolve::{ResolveError, resolve};
use ferrotask_engine::dispatch::{
    Channel, CorrelationId, Dispatchable, Receipt, Request, Start, Target,
};
use ferrotask_engine::lifecycle::{Commits, Refusal};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::dispatch_task::DispatchTask;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;

const EXECUTION: &str = "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10";
const OTHER_EXECUTION: &str = "0c9d1e7f-5a2b-4d68-8f41-3b7e6a2c9d55";

/// The stubbed receiver: it keeps every request and cancellation it is
/// sent, and refuses them all when it is down.
#[derive(Debug, Default)]
struct Receiver {
    down: bool,
    sent: Mutex<Vec<Request>>,
    cancelled: Mutex<Vec<CorrelationId>>,
    started: Option<HierObjectId>,
}

#[derive(Debug, thiserror::Error)]
#[error("the receiver is down")]
struct Down;

impl Channel for Receiver {
    type Error = Down;

    fn send(&self, request: &Request) -> impl Future<Output = Result<Receipt, Down>> + Send {
        let answer = if self.down {
            Err(Down)
        } else {
            self.sent.lock().unwrap().push(request.clone());
            Ok(Receipt {
                started_execution: self.started.clone(),
            })
        };
        std::future::ready(answer)
    }

    fn cancel(
        &self,
        correlation_id: &CorrelationId,
    ) -> impl Future<Output = Result<(), Down>> + Send {
        let answer = if self.down {
            Err(Down)
        } else {
            self.cancelled.lock().unwrap().push(correlation_id.clone());
            Ok(())
        };
        std::future::ready(answer)
    }
}

impl Receiver {
    fn sent(&self) -> Vec<Request> {
        self.sent.lock().unwrap().clone()
    }

    fn cancelled(&self) -> Vec<CorrelationId> {
        self.cancelled.lock().unwrap().clone()
    }
}

fn execution() -> HierObjectId {
    HierObjectId::new(EXECUTION).unwrap()
}

/// A dispatch task of `kind` with `members` added.
fn task(kind: &str, members: &str) -> DispatchTask {
    serde_json::from_str(&format!(
        r#"{{"_type": "{kind}", "id": "t", "archetype_node_id": "id9",
            "name": {{"_type": "DV_TEXT", "value": "A dispatch"}}, "required": true{members}}}"#
    ))
    .unwrap()
}

/// A task definition of `kind` with `members` added.
fn definition(kind: &str, members: &str) -> TaskDefinition {
    serde_json::from_str(&format!(
        r#"{{"_type": "TASK_DEFINITION",
            "definition_id": {{"_type": "DEFINITION_ID", "value": "org.example::openEHR-PROC-TASK_DEFINITION.request.v1.0.0"}},
            "name": {{"_type": "DV_TEXT", "value": "A request"}}, "archetype_node_id": "id1",
            "original_language": {{"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"}},
            "task_kind": "{kind}"{members}}}"#
    ))
    .unwrap()
}

const KIND: &str = r#", "request_kind": {"_type": "DV_CODED_TEXT", "value": "Radiology",
    "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at1"}}"#;

const CALL: &str = r#", "call": {"_type": "SYSTEM_CALL",
    "service": {"_type": "DV_URI", "value": "urn:example:lab"}, "operation": "order"}"#;

const CAPTURE: &str = r#", "capture": {"_type": "DATA_SET_SPEC",
    "template_id": {"_type": "TEMPLATE_ID", "value": "ferrotask.report.v1"}}"#;

fn timeout(outcome: &str) -> String {
    format!(
        r#", "callback_timeout": {{"_type": "TIMEOUT_SPEC",
            "after": {{"_type": "Iso8601_duration", "value": "PT4H"}}, "outcome": "{outcome}"}}"#
    )
}

fn resolved(kind: &str, members: &str) -> Dispatchable {
    resolve(&task(kind, members), None, &execution()).unwrap()
}

fn request(dispatchable: &Dispatchable, id: &str) -> Request {
    Request {
        correlation_id: CorrelationId::new(id),
        task_execution: execution(),
        target: dispatchable.target().clone(),
        arguments: Vec::new(),
        proposal: None,
    }
}

/// The four kinds of dispatch, each blocking.
fn every_kind() -> Vec<(&'static str, Dispatchable)> {
    vec![
        (
            "hand-off to a plan",
            resolved(
                "HAND_OFF_TASK",
                r#", "blocking": true, "target_plan": "follow_up""#,
            ),
        ),
        (
            "hand-off to a definition",
            resolved(
                "HAND_OFF_TASK",
                r#", "blocking": true, "target_definition": {"_type": "DEFINITION_ID",
                    "value": "org.example::openEHR-PROC-WORK_PLAN.follow_up.v1.0.0"}"#,
            ),
        ),
        (
            "external request",
            resolved(
                "EXTERNAL_REQUEST_TASK",
                &format!(r#", "blocking": true{KIND}"#),
            ),
        ),
        (
            "system request",
            resolved(
                "SYSTEM_REQUEST_TASK",
                &format!(r#", "blocking": true{CALL}"#),
            ),
        ),
    ]
}

fn notification(id: &str, outcome: CallbackOutcome) -> CallbackNotification {
    CallbackNotification {
        correlation_id: id.to_owned(),
        outcome,
        time: Iso8601DateTime {
            value: "2026-12-11T09:00:00Z".to_owned(),
        },
        business_status: None,
        entries: None,
        reason: None,
    }
}

/// A blocking external request already sent as `id`, underway.
async fn underway(
    receiver: &Receiver,
    dispatches: &mut Dispatches,
    members: &str,
    id: &str,
) -> Dispatchable {
    let dispatchable = resolved(
        "EXTERNAL_REQUEST_TASK",
        &format!(r#", "blocking": true{KIND}{members}"#),
    );
    let made = send(
        receiver,
        dispatches,
        &dispatchable,
        &TaskState::Available,
        (&request(&dispatchable, id), None),
    )
    .await
    .unwrap();
    assert_eq!(TaskState::Underway, made.state);
    dispatchable
}

/// Answers the open dispatch of `dispatchable`, a task underway in this
/// execution, with `notification`, every entry it reports being in the EHR.
fn answer(
    dispatches: &mut Dispatches,
    dispatchable: &Dispatchable,
    notification: &CallbackNotification,
) -> Result<Callback, CallbackError> {
    callback(
        dispatches,
        dispatchable,
        &execution(),
        &TaskState::Underway,
        notification,
        |_| true,
    )
}

#[tokio::test]
async fn each_kind_sends_once_and_records_its_dispatch() {
    for (kind, dispatchable) in every_kind() {
        let receiver = Receiver::default();
        let mut dispatches = Dispatches::default();
        let request = request(&dispatchable, "c-1");
        let made = send(
            &receiver,
            &mut dispatches,
            &dispatchable,
            &TaskState::Available,
            (&request, None),
        )
        .await
        .unwrap();
        assert_eq!(vec![request.clone()], receiver.sent(), "{kind}");
        assert_eq!(TaskTransition::Commence, made.verb, "{kind}");
        assert_eq!(TaskState::Underway, made.state, "{kind}");
        let [record] = made.records.as_slice() else {
            panic!("{kind}: one record");
        };
        assert_eq!(DispatchKind::Sent, record.kind, "{kind}");
        assert_eq!(EventSource::System, record.source, "{kind}");
        assert_eq!("c-1", record.correlation_id.as_str(), "{kind}");
        assert!(
            dispatches.open(&CorrelationId::new("c-1")).is_some(),
            "{kind}: a blocking dispatch stays open"
        );
    }
}

#[tokio::test]
async fn a_non_blocking_dispatch_completes_and_opens_nothing() {
    let dispatchable = resolved(
        "EXTERNAL_REQUEST_TASK",
        &format!(r#", "blocking": false{KIND}"#),
    );
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let made = send(
        &receiver,
        &mut dispatches,
        &dispatchable,
        &TaskState::Available,
        (&request(&dispatchable, "c-1"), None),
    )
    .await
    .unwrap();
    assert_eq!(TaskTransition::Complete, made.verb);
    assert_eq!(TaskState::Completed, made.state);
    assert_eq!(1, receiver.sent().len());
    assert!(dispatches.open(&CorrelationId::new("c-1")).is_none());
}

#[tokio::test]
async fn a_non_blocking_dispatch_of_a_task_that_commits_to_an_ehr_sends_nothing() {
    let dispatchable = resolved(
        "EXTERNAL_REQUEST_TASK",
        &format!(r#", "blocking": false{KIND}{CAPTURE}"#),
    );
    assert_eq!(Commits::ToEhr, dispatchable.commits());
    let receiver = Receiver::default();
    let refused = send(
        &receiver,
        &mut Dispatches::default(),
        &dispatchable,
        &TaskState::Available,
        (&request(&dispatchable, "c-1"), None),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(refused, SendError::Refused(Refusal::Never { .. })),
        "{refused:?}"
    );
    assert_eq!(Vec::<Request>::new(), receiver.sent());
}

#[tokio::test]
async fn a_dispatch_of_a_task_that_is_not_available_sends_nothing() {
    let (_, dispatchable) = every_kind().remove(2);
    let receiver = Receiver::default();
    let refused = send(
        &receiver,
        &mut Dispatches::default(),
        &dispatchable,
        &TaskState::Planned,
        (&request(&dispatchable, "c-1"), None),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(refused, SendError::Refused(Refusal::NoTransition { .. })),
        "{refused:?}"
    );
    assert_eq!(Vec::<Request>::new(), receiver.sent());
}

#[tokio::test]
async fn a_dispatch_that_cannot_be_made_fails_the_task() {
    let (_, dispatchable) = every_kind().remove(3);
    let receiver = Receiver {
        down: true,
        ..Receiver::default()
    };
    let mut dispatches = Dispatches::default();
    let made = send(
        &receiver,
        &mut dispatches,
        &dispatchable,
        &TaskState::Available,
        (&request(&dispatchable, "c-1"), None),
    )
    .await
    .unwrap();
    assert_eq!(TaskTransition::Fail, made.verb);
    assert_eq!(TaskState::Failed, made.state);
    assert!(made.failure.is_some(), "the channel's failure is kept");
    assert_eq!(DispatchKind::Failed, made.records[0].kind);
    assert!(dispatches.open(&CorrelationId::new("c-1")).is_none());
}

#[tokio::test]
async fn a_correlation_id_is_never_sent_twice() {
    let (_, dispatchable) = every_kind().remove(2);
    let receiver = Receiver {
        down: true,
        ..Receiver::default()
    };
    let mut dispatches = Dispatches::default();
    let request = request(&dispatchable, "c-1");
    send(
        &receiver,
        &mut dispatches,
        &dispatchable,
        &TaskState::Available,
        (&request, None),
    )
    .await
    .unwrap();
    let up = Receiver::default();
    let refused = send(
        &up,
        &mut dispatches,
        &dispatchable,
        &TaskState::Available,
        (&request, None),
    )
    .await
    .unwrap_err();
    assert!(matches!(refused, SendError::Reused(_)), "{refused:?}");
    assert_eq!(
        Vec::<Request>::new(),
        up.sent(),
        "a retry needs a new correlation id"
    );
}

#[tokio::test]
async fn a_hand_off_to_a_plan_passes_the_work_to_the_plan() {
    let (_, dispatchable) = every_kind().remove(0);
    let Target::HandOff { start, .. } = dispatchable.target() else {
        panic!("a hand-off");
    };
    assert_eq!(&Start::Plan("follow_up".to_owned()), start);
}

#[tokio::test]
async fn a_hand_off_to_a_definition_starts_a_work_plan_part_of_the_task_execution() {
    let (_, dispatchable) = every_kind().remove(1);
    let started = HierObjectId::new(OTHER_EXECUTION).unwrap();
    let receiver = Receiver {
        started: Some(started.clone()),
        ..Receiver::default()
    };
    let made = send(
        &receiver,
        &mut Dispatches::default(),
        &dispatchable,
        &TaskState::Available,
        (&request(&dispatchable, "c-1"), None),
    )
    .await
    .unwrap();
    let [sent] = receiver.sent().try_into().unwrap();
    let Target::HandOff {
        start: Start::WorkPlan {
            definition,
            part_of,
        },
        ..
    } = sent.target
    else {
        panic!("a hand-off to a definition");
    };
    assert_eq!(
        "org.example::openEHR-PROC-WORK_PLAN.follow_up.v1.0.0",
        definition.value
    );
    assert_eq!(execution(), part_of);
    assert_eq!(Some(started), made.receipt.unwrap().started_execution);
}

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

#[tokio::test]
async fn a_callback_timeout_ends_the_wait_at_once_by_its_outcome_and_cancels() {
    for (outcome, verb, state) in [
        (
            TimeoutOutcome::Abandon,
            TaskTransition::Abandon,
            TaskState::Abandoned,
        ),
        (
            TimeoutOutcome::Fail,
            TaskTransition::Fail,
            TaskState::Failed,
        ),
    ] {
        let receiver = Receiver::default();
        let mut dispatches = Dispatches::default();
        let dispatchable = underway(
            &receiver,
            &mut dispatches,
            &timeout(outcome.as_str()),
            "c-1",
        )
        .await;
        let ended = timed_out(
            &receiver,
            &mut dispatches,
            &dispatchable,
            &CorrelationId::new("c-1"),
            &TaskState::Underway,
            &outcome,
        )
        .await
        .unwrap();
        assert_eq!(Some((verb, state)), ended.moved, "{outcome:?}");
        let kinds: Vec<DispatchKind> = ended.records.iter().map(|r| r.kind.clone()).collect();
        assert_eq!(
            vec![DispatchKind::TimedOut, DispatchKind::CancelSent],
            kinds
        );
        assert_eq!(EventSource::Timer, ended.records[0].source);
        assert_eq!(vec![CorrelationId::new("c-1")], receiver.cancelled());
        assert!(dispatches.open(&CorrelationId::new("c-1")).is_none());
    }
}

#[tokio::test]
async fn a_callback_timeout_with_outcome_notify_leaves_the_task_waiting() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, &timeout("notify"), "c-1").await;
    let ended = timed_out(
        &receiver,
        &mut dispatches,
        &dispatchable,
        &CorrelationId::new("c-1"),
        &TaskState::Underway,
        &TimeoutOutcome::Notify,
    )
    .await
    .unwrap();
    assert_eq!(None, ended.moved);
    assert_eq!(DispatchKind::TimedOut, ended.records[0].kind);
    assert_eq!(Vec::<CorrelationId>::new(), receiver.cancelled());
    assert!(dispatches.open(&CorrelationId::new("c-1")).is_some());
}

#[tokio::test]
async fn a_callback_timeout_of_an_ended_dispatch_is_refused() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, &timeout("abandon"), "c-1").await;
    let refused = timed_out(
        &receiver,
        &mut dispatches,
        &dispatchable,
        &CorrelationId::new("c-2"),
        &TaskState::Underway,
        &TimeoutOutcome::Abandon,
    )
    .await
    .unwrap_err();
    assert_eq!(EndError::NoOpenDispatch, refused);
    assert_eq!(Vec::<CorrelationId>::new(), receiver.cancelled());
}

#[tokio::test]
async fn ending_the_wait_cancels_the_task_and_its_dispatch_at_once() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let ended = end_wait(
        &receiver,
        &mut dispatches,
        &dispatchable,
        &CorrelationId::new("c-1"),
        &TaskState::Suspended,
    )
    .await
    .unwrap();
    assert_eq!(
        Some((TaskTransition::Cancel, TaskState::Cancelled)),
        ended.moved
    );
    assert_eq!(DispatchKind::CancelSent, ended.records[0].kind);
    assert_eq!(vec![CorrelationId::new("c-1")], receiver.cancelled());
}

#[tokio::test]
async fn a_cancellation_the_channel_cannot_deliver_is_recorded_as_failed() {
    let receiver = Receiver::default();
    let mut dispatches = Dispatches::default();
    let dispatchable = underway(&receiver, &mut dispatches, "", "c-1").await;
    let down = Receiver {
        down: true,
        ..Receiver::default()
    };
    let ended = end_wait(
        &down,
        &mut dispatches,
        &dispatchable,
        &CorrelationId::new("c-1"),
        &TaskState::Underway,
    )
    .await
    .unwrap();
    assert_eq!(
        Some((TaskTransition::Cancel, TaskState::Cancelled)),
        ended.moved
    );
    assert!(ended.cancel_failure.is_some());
    assert_eq!(DispatchKind::Failed, ended.records[0].kind);
}

#[test]
fn a_record_becomes_the_dispatch_event_the_history_appends() {
    let dispatchable = resolved(
        "EXTERNAL_REQUEST_TASK",
        &format!(r#", "blocking": true{KIND}"#),
    );
    let record = ferrotask_engine::dispatch::Record {
        task_execution: execution(),
        correlation_id: CorrelationId::new("c-1"),
        kind: DispatchKind::Sent,
        outcome: None,
        source: EventSource::System,
    };
    assert_eq!(
        ferrotask_engine::history::Verb::Dispatch {
            correlation_id: "c-1".to_owned(),
            kind: DispatchKind::Sent,
            outcome: None,
        },
        record.verb()
    );
    assert!(dispatchable.blocking());
}

#[test]
fn blocking_and_request_kind_come_from_the_task_definition_when_the_task_leaves_them() {
    let definition = definition(
        "EXTERNAL_REQUEST_TASK",
        &format!(r#", "blocking": true{KIND}"#),
    );
    let dispatchable = resolve(
        &task("EXTERNAL_REQUEST_TASK", ""),
        Some(&definition),
        &execution(),
    )
    .unwrap();
    assert!(dispatchable.blocking());
    assert!(matches!(
        dispatchable.target(),
        Target::ExternalRequest { .. }
    ));
}

#[test]
fn the_task_s_blocking_overrides_its_definition_s() {
    let definition = definition(
        "EXTERNAL_REQUEST_TASK",
        &format!(r#", "blocking": true{KIND}"#),
    );
    let dispatchable = resolve(
        &task("EXTERNAL_REQUEST_TASK", r#", "blocking": false"#),
        Some(&definition),
        &execution(),
    )
    .unwrap();
    assert!(!dispatchable.blocking());
}

#[test]
fn a_definition_call_serves_a_system_request() {
    let definition = definition(
        "SYSTEM_REQUEST_TASK",
        &format!(r#", "blocking": true{CALL}"#),
    );
    let dispatchable = resolve(
        &task("SYSTEM_REQUEST_TASK", ""),
        Some(&definition),
        &execution(),
    )
    .unwrap();
    let Target::SystemRequest { call, .. } = dispatchable.target() else {
        panic!("a system request");
    };
    assert_eq!("order", call.operation);
}

#[test]
fn an_entry_action_of_the_definition_makes_the_task_commit_to_an_ehr() {
    let definition = definition(
        "EXTERNAL_REQUEST_TASK",
        &format!(
            r#", "blocking": true{KIND}, "action": {{"_type": "ENTRY_ACTION",
                "template_id": {{"_type": "TEMPLATE_ID", "value": "ferrotask.report.v1"}}}}"#
        ),
    );
    let dispatchable = resolve(
        &task("EXTERNAL_REQUEST_TASK", ""),
        Some(&definition),
        &execution(),
    )
    .unwrap();
    assert_eq!(Commits::ToEhr, dispatchable.commits());
}

#[test]
fn the_draft_s_dispatch_invariants_are_refused() {
    let cases = [
        (
            task("EXTERNAL_REQUEST_TASK", KIND),
            ResolveError::BlockingUnresolved,
        ),
        (
            task(
                "EXTERNAL_REQUEST_TASK",
                &format!(r#", "blocking": false{KIND}{}"#, timeout("abandon")),
            ),
            ResolveError::TimeoutNotBlocking,
        ),
        (
            task(
                "HAND_OFF_TASK",
                r#", "blocking": true, "target_plan": "a", "target_definition":
                    {"_type": "DEFINITION_ID", "value": "org.example::openEHR-PROC-WORK_PLAN.b.v1.0.0"}"#,
            ),
            ResolveError::NotOneTarget,
        ),
        (
            task("HAND_OFF_TASK", r#", "blocking": true"#),
            ResolveError::NotOneTarget,
        ),
        (
            task("EXTERNAL_REQUEST_TASK", r#", "blocking": true"#),
            ResolveError::RequestKindUnresolved,
        ),
        (
            task("SYSTEM_REQUEST_TASK", r#", "blocking": true"#),
            ResolveError::CallUnresolved,
        ),
    ];
    for (task, expected) in cases {
        assert_eq!(
            Err(expected.clone()),
            resolve(&task, None, &execution()),
            "{expected}"
        );
    }
    // NOTE: PROC 2.0.0 draft, SYSTEM_REQUEST_TASK.call is a SYSTEM_CALL, so only a refined definition can name a DECISION_CALL.
    let decision = definition(
        "SYSTEM_REQUEST_TASK",
        r#", "call": {"_type": "DECISION_CALL", "module": {"_type": "MODULE_ID", "value": "org.example::screen.v1.0.0"}}"#,
    );
    assert_eq!(
        Err(ResolveError::NotASystemCall),
        resolve(
            &task("SYSTEM_REQUEST_TASK", r#", "blocking": true"#),
            Some(&decision),
            &execution()
        )
    );
}
