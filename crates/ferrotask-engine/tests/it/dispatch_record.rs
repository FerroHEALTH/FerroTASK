// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A dispatch task's record as a dispatch or a callback leaves it, with
//! its events (PROC 2.0.0 draft, `TASK_EXECUTION`, `CALLBACK_NOTIFICATION`,
//! `EXECUTION_EVENT` and "History model").

use ferrotask_engine::dispatch::exchange::{Dispatches, callback, send};
use ferrotask_engine::dispatch::record::{called_back, sent};
use ferrotask_engine::dispatch::resolve::resolve;
use ferrotask_engine::dispatch::{Channel, CorrelationId, Dispatchable, Receipt, Request};
use ferrotask_engine::execution::{Caller, Source};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::dispatch_task::DispatchTask;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::json;

const TASK: &str = "6b1f0a52-4c8e-4a39-9a42-2f6f1d6c1a10";

/// A channel that takes every dispatch, or refuses every one when down.
struct Lab {
    down: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("the lab is down")]
struct Down;

impl Channel for Lab {
    type Error = Down;

    fn send(&self, _request: &Request) -> impl Future<Output = Result<Receipt, Down>> + Send {
        std::future::ready(if self.down {
            Err(Down)
        } else {
            Ok(Receipt::default())
        })
    }

    fn cancel(&self, _id: &CorrelationId) -> impl Future<Output = Result<(), Down>> + Send {
        std::future::ready(Ok(()))
    }
}

fn now() -> ZonedDateTime {
    "2026-12-11T09:00:00+00:00[UTC]".parse().unwrap()
}

fn uid() -> HierObjectId {
    HierObjectId::new(TASK).unwrap()
}

/// A blocking system request, or a non-blocking one.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn dispatchable(blocking: bool) -> Dispatchable {
    let task: DispatchTask = serde_json::from_value(json!({
        "_type": "SYSTEM_REQUEST_TASK", "id": "order", "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "Order the panel"}, "required": true,
        "blocking": blocking,
        "call": {"_type": "SYSTEM_CALL",
            "service": {"_type": "DV_URI", "value": "urn:example:lab"}, "operation": "order"}
    }))
    .unwrap();
    resolve(&task, None, &uid()).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn task(state: &TaskState) -> TaskExecution {
    serde_json::from_value(json!({
        "_type": "TASK_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": TASK},
        "plan_execution": {"_type": "HIER_OBJECT_ID", "value": "0c9d1e7f-5a2b-4d68-8f41-3b7e6a2c9d55"},
        "item_id": "order",
        "execution_number": 1,
        "discretionary": false,
        "state": state.as_str()
    }))
    .unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn lab() -> PartyProxy {
    serde_json::from_value(json!({"_type": "PARTY_IDENTIFIED", "name": "lab-client"})).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn coded(code: &str) -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT", "value": code,
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": code}
    }))
    .unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn entry() -> LocatableRef {
    serde_json::from_value(json!({
        "_type": "LOCATABLE_REF", "namespace": "local", "type": "OBSERVATION",
        "id": {"_type": "OBJECT_VERSION_ID", "value": "8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1"}
    }))
    .unwrap()
}

fn notification(outcome: CallbackOutcome) -> CallbackNotification {
    CallbackNotification {
        correlation_id: "c-1".to_owned(),
        outcome,
        time: Iso8601DateTime {
            value: "2026-12-11T09:00:00Z".to_owned(),
        },
        business_status: None,
        entries: None,
        reason: None,
    }
}

/// The transition event among `events`, with its source and reason.
fn transition(events: Vec<ExecutionEvent>) -> Option<(TaskTransition, EventSource, bool)> {
    events.into_iter().find_map(|event| match event {
        ExecutionEvent::TaskTransitionEvent(event) => {
            Some((event.transition, event.source, event.reason.is_some()))
        }
        _ => None,
    })
}

fn appended(
    recorded: ferrotask_engine::dispatch::record::Recorded,
) -> (TaskExecution, Vec<ExecutionEvent>) {
    let events = recorded
        .events
        .into_iter()
        .enumerate()
        .map(|(index, pending)| pending.at(i64::try_from(index).unwrap() + 1))
        .collect();
    (recorded.task, events)
}

/// Sends the blocking dispatch of an available task under `c-1` to `lab`,
/// and returns the task and the events its record appends.
async fn dispatched_to(lab: Lab) -> (TaskExecution, Vec<ExecutionEvent>) {
    dispatched_by(lab, None).await
}

/// Sends the dispatch as [`dispatched_to`] does, inside the request of `by`
/// when given.
async fn dispatched_by(lab: Lab, by: Option<&Caller>) -> (TaskExecution, Vec<ExecutionEvent>) {
    let dispatchable = dispatchable(true);
    let request = Request {
        correlation_id: CorrelationId::new("c-1"),
        task_execution: uid(),
        target: dispatchable.target().clone(),
        arguments: Vec::new(),
        proposal: None,
    };
    let available = task(&TaskState::Available);
    let made = send(
        &lab,
        &mut Dispatches::default(),
        &dispatchable,
        &available.state,
        (&request, by),
    )
    .await
    .unwrap();
    appended(
        sent(
            &available,
            &dispatchable,
            &made,
            &request.correlation_id,
            &now(),
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn a_blocking_dispatch_commences_the_task_under_its_correlation_id() {
    let (task, events) = dispatched_to(Lab { down: false }).await;
    assert_eq!(TaskState::Underway, task.state);
    assert_eq!(Some("c-1"), task.correlation_id.as_deref());
    assert!(task.start_time.is_some() && task.end_time.is_none());
    assert!(matches!(
        &events[0],
        ExecutionEvent::DispatchEvent(event) if event.kind == DispatchKind::Sent
    ));
    assert_eq!(
        Some((TaskTransition::Commence, EventSource::System, false)),
        transition(events)
    );
}

#[tokio::test]
async fn a_performer_s_dispatch_is_the_performer_s_move_and_its_failure_the_engine_s() {
    let nurse = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let (task, events) = dispatched_by(Lab { down: false }, Some(&nurse)).await;
    assert_eq!(TaskState::Underway, task.state);
    assert_eq!(
        Some((TaskTransition::Commence, EventSource::Performer, false)),
        transition(events)
    );
    let (task, events) = dispatched_by(Lab { down: true }, Some(&nurse)).await;
    assert_eq!(TaskState::Failed, task.state);
    assert_eq!(
        Some((TaskTransition::Fail, EventSource::System, false)),
        transition(events)
    );
}

#[tokio::test]
async fn a_dispatch_that_cannot_be_made_fails_the_task_and_records_it() {
    let (task, events) = dispatched_to(Lab { down: true }).await;
    assert_eq!(TaskState::Failed, task.state);
    assert!(task.end_time.is_some());
    assert!(matches!(
        &events[0],
        ExecutionEvent::DispatchEvent(event) if event.kind == DispatchKind::Failed
    ));
    assert_eq!(
        Some((TaskTransition::Fail, EventSource::System, false)),
        transition(events)
    );
}

// NOTE: PROC 2.0.0 draft, EXECUTION_EVENT Inv_actor_for_callbacks: an event a callback causes
// names its actor, the sender.
#[test]
fn a_completed_callback_finishes_the_task_under_its_sender_with_its_entries() {
    let dispatchable = dispatchable(true);
    let underway = task(&TaskState::Underway);
    let mut completed = notification(CallbackOutcome::Completed);
    completed.entries = Some(vec![entry()]);
    completed.business_status = Some(Box::new(coded("resulted")));
    let accepted = callback(
        &mut Dispatches::opened(CorrelationId::new("c-1"), uid()),
        &dispatchable,
        &uid(),
        &underway.state,
        &completed,
        |_| true,
    )
    .unwrap();
    let (task, events) = appended(
        called_back(
            &underway,
            &dispatchable,
            &accepted,
            &completed,
            &lab(),
            &now(),
        )
        .unwrap(),
    );
    assert_eq!(TaskState::Completed, task.state);
    assert!(task.end_time.is_some());
    assert_eq!(Some(vec![entry()]), task.reported_entries);
    assert_eq!(Some(Box::new(coded("resulted"))), task.business_status);
    let ExecutionEvent::DispatchEvent(dispatch) = &events[0] else {
        panic!("the callback's dispatch event comes first");
    };
    assert_eq!(DispatchKind::Callback, dispatch.kind);
    assert_eq!(Some(Box::new(lab())), dispatch.actor);
    assert_eq!(
        Some((TaskTransition::Finish, EventSource::Callback, false)),
        transition(events)
    );
}

#[test]
fn an_accepted_callback_moves_nothing_and_records_its_dispatch_event() {
    let dispatchable = dispatchable(true);
    let underway = task(&TaskState::Underway);
    let accepted_outcome = notification(CallbackOutcome::Accepted);
    let accepted = callback(
        &mut Dispatches::opened(CorrelationId::new("c-1"), uid()),
        &dispatchable,
        &uid(),
        &underway.state,
        &accepted_outcome,
        |_| true,
    )
    .unwrap();
    let (task, events) = appended(
        called_back(
            &underway,
            &dispatchable,
            &accepted,
            &accepted_outcome,
            &lab(),
            &now(),
        )
        .unwrap(),
    );
    assert_eq!(underway, task);
    assert_eq!(1, events.len());
    assert_eq!(None, transition(events));
}

#[test]
fn a_failed_callback_carries_its_reason_on_the_move() {
    let dispatchable = dispatchable(true);
    let underway = task(&TaskState::Underway);
    let mut failed = notification(CallbackOutcome::Failed);
    failed.reason = Some(Box::new(coded("sample_lost")));
    let accepted = callback(
        &mut Dispatches::opened(CorrelationId::new("c-1"), uid()),
        &dispatchable,
        &uid(),
        &underway.state,
        &failed,
        |_| true,
    )
    .unwrap();
    let (task, events) = appended(
        called_back(&underway, &dispatchable, &accepted, &failed, &lab(), &now()).unwrap(),
    );
    assert_eq!(TaskState::Failed, task.state);
    assert_eq!(
        Some((TaskTransition::Fail, EventSource::Callback, true)),
        transition(events)
    );
}

/// Sends the blocking dispatch of an available task as the confirmation of
/// a proposal, by `by` or by the engine, and returns what `sent` makes of
/// it with the dispatch's own `Debug` rendering.
async fn confirmed_by(by: Option<&Caller>) -> (Result<Vec<ExecutionEvent>, String>, String) {
    let dispatchable = dispatchable(true);
    let request = Request {
        correlation_id: CorrelationId::new("c-1"),
        task_execution: uid(),
        target: dispatchable.target().clone(),
        arguments: Vec::new(),
        proposal: Some("3c1d2e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5".parse().unwrap()),
    };
    let available = task(&TaskState::Available);
    let made = send(
        &Lab { down: false },
        &mut Dispatches::default(),
        &dispatchable,
        &available.state,
        (&request, by),
    )
    .await
    .unwrap();
    let rendered = format!("{made:?}");
    let recorded = sent(
        &available,
        &dispatchable,
        &made,
        &request.correlation_id,
        &now(),
    )
    .map(|recorded| appended(recorded).1)
    .map_err(|refusal| refusal.to_string());
    (recorded, rendered)
}

#[tokio::test]
async fn only_a_person_confirms_a_dispatch_proposal() {
    let person = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let (events, _) = confirmed_by(Some(&person)).await;
    let moved = events.unwrap().into_iter().find_map(|event| match event {
        ExecutionEvent::TaskTransitionEvent(event) => Some((event.source, event.proposal)),
        _ => None,
    });
    assert_eq!(
        Some((
            EventSource::Performer,
            Some("3c1d2e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5".parse().unwrap())
        )),
        moved,
        "the person's move names the proposal"
    );
    let service = Caller {
        source: Source::Service,
        ..person
    };
    let (refused, _) = confirmed_by(Some(&service)).await;
    assert!(refused.is_err(), "a service confirms no proposal");
    let (unattended, _) = confirmed_by(None).await;
    let moved = unattended
        .unwrap()
        .into_iter()
        .find_map(|event| match event {
            ExecutionEvent::TaskTransitionEvent(event) => Some((event.source, event.proposal)),
            _ => None,
        });
    assert_eq!(
        Some((EventSource::System, None)),
        moved,
        "the engine's own dispatch confirms nothing"
    );
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn the_debug_rendering_of_a_confirmed_dispatch_names_no_person() {
    let person = Caller {
        source: Source::Performer,
        actor: serde_json::from_value(json!({
            "_type": "PARTY_IDENTIFIED", "name": "nurse-a"
        }))
        .unwrap(),
    };
    let (_, rendered) = confirmed_by(Some(&person)).await;
    assert!(!rendered.contains("nurse-a"), "{rendered}");
}
