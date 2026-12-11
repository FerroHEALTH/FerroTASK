// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The history model of the PROC 2.0.0 draft: every row of the transition
//! table recorded as its `TASK_TRANSITION_EVENT` with the source its cause
//! can have, one admitted event per `EXECUTION_EVENT` class, and a refusal
//! per invariant the classes name. Every id is synthetic.

use ferrotask_engine::history::{
    Attribution, EventRefusal, Header, ItemExecution, Move, Pending, aggregate, sources, transition,
};
use ferrotask_engine::lifecycle::{Cause, Commits, EngineMove, Item, TABLE, Task, WorkedBy};
use jiff::ZonedDateTime;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;

const PERSON: Item = Item::Task(Task {
    worked_by: WorkedBy::Person,
    commits: Commits::NotToEhr,
});
const SYSTEM: Item = Item::Task(Task {
    worked_by: WorkedBy::System,
    commits: Commits::NotToEhr,
});

const EXECUTION: &str = "7d0a3a4e-1b2c-4d5e-8f90-0a1b2c3d4e5f";
const ITEM: &str = "0b5f6c1e-2d3a-4b4c-9d5e-6f7a8b9c0d1e";

fn time() -> ZonedDateTime {
    "2026-12-11T09:30:00+01:00[Europe/Amsterdam]"
        .parse()
        .unwrap()
}

fn actor() -> PartyProxy {
    serde_json::from_value(serde_json::json!({
        "_type": "PARTY_IDENTIFIED",
        "external_ref": {
            "_type": "PARTY_REF",
            "namespace": "ferrotask.test",
            "type": "PERSON",
            "id": {"_type": "GENERIC_ID", "value": "staff-17", "scheme": "test"}
        }
    }))
    .unwrap()
}

fn attribution(source: &EventSource) -> Attribution {
    let names_actor = matches!(
        source,
        EventSource::Performer
            | EventSource::Notification
            | EventSource::Callback
            | EventSource::Service
    );
    Attribution::new(source.clone(), names_actor.then(actor)).unwrap()
}

fn execution() -> ItemExecution {
    ItemExecution {
        uid: ITEM.parse().unwrap(),
        item_id: "screen".to_owned(),
        execution_number: 1,
    }
}

fn causes() -> Vec<Cause> {
    let mut engine = vec![
        EngineMove::Availability,
        EngineMove::Exit(ExitOutcome::Cancelled),
        EngineMove::Exit(ExitOutcome::Abandoned),
        EngineMove::JoinCompleted,
        EngineMove::ScopeEnded,
        EngineMove::Timeout(TimeoutOutcome::Abandon),
        EngineMove::Timeout(TimeoutOutcome::Fail),
        EngineMove::BlockingDispatch,
        EngineMove::DecisionStart,
        EngineMove::SubPlanStart,
        EngineMove::NonBlockingDispatch,
        EngineMove::NotMade,
        EngineMove::CallFailed,
        EngineMove::DecisionEnded(EvaluationStatus::Completed),
        EngineMove::StartedPlanEnded(ExecutionStatus::Completed),
        EngineMove::StartedPlanEnded(ExecutionStatus::Cancelled),
        EngineMove::CallbackWaitEnded,
    ];
    for verb in [
        TaskTransition::Cancel,
        TaskTransition::Abandon,
        TaskTransition::Fail,
    ] {
        engine.push(EngineMove::HoldEnded(verb));
    }
    let mut causes = vec![Cause::Performer];
    for outcome in [
        CallbackOutcome::Completed,
        CallbackOutcome::Suspended,
        CallbackOutcome::InProgress,
        CallbackOutcome::Failed,
    ] {
        causes.push(Cause::Callback(outcome));
    }
    causes.extend(engine.iter().cloned().map(Cause::Engine));
    causes.extend(engine.into_iter().map(Cause::Confirmed));
    causes
}

fn proposal_for(
    cause: &Cause,
) -> Option<openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId> {
    matches!(cause, Cause::Confirmed(_))
        .then(|| "3c1d2e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5".parse().unwrap())
}

#[test]
fn every_row_of_the_table_is_recorded_as_its_transition_event() {
    let mut recorded = 0;
    for row in &TABLE {
        let mut covered = false;
        for item in [PERSON, SYSTEM] {
            for cause in causes() {
                let step = Move {
                    item,
                    from: row.from(),
                    verb: row.verb(),
                    cause: &cause,
                };
                for source in sources(&cause) {
                    let header = Header::new(&time(), attribution(source));
                    let Ok((to, pending)) = transition(
                        &execution(),
                        &step,
                        header,
                        Vec::new(),
                        proposal_for(&cause),
                    ) else {
                        continue;
                    };
                    covered = true;
                    assert_eq!(row.to(), &to);
                    let ExecutionEvent::TaskTransitionEvent(event) = pending.at(9) else {
                        panic!("a move is a TASK_TRANSITION_EVENT");
                    };
                    let TaskTransitionEvent::TaskTransitionEvent(data) = *event else {
                        panic!("a move after creation is no creation event");
                    };
                    assert_eq!(9, data.sequence);
                    assert_eq!(Some(row.from().clone()), data.from_state);
                    assert_eq!(Some(row.verb().clone()), data.transition);
                    assert_eq!(*row.to(), data.to_state);
                    assert_eq!(source, &data.source);
                    assert_eq!(ITEM, data.item_execution.value());
                    assert_eq!(
                        matches!(cause, Cause::Confirmed(_)),
                        data.proposal.is_some()
                    );
                }
            }
        }
        assert!(covered, "no cause records {row:?}");
        recorded += 1;
    }
    assert_eq!(29, recorded);
}

#[test]
fn a_move_the_table_refuses_is_never_recorded() {
    let step = Move {
        item: PERSON,
        from: &TaskState::Completed,
        verb: &TaskTransition::Commence,
        cause: &Cause::Performer,
    };
    let header = Header::new(&time(), attribution(&EventSource::Performer));
    assert!(matches!(
        transition(&execution(), &step, header, Vec::new(), None),
        Err(EventRefusal::Move(_))
    ));
}

#[test]
fn a_source_the_cause_cannot_have_is_refused() {
    let step = Move {
        item: SYSTEM,
        from: &TaskState::Underway,
        verb: &TaskTransition::Finish,
        cause: &Cause::Callback(CallbackOutcome::Completed),
    };
    let header = Header::new(&time(), attribution(&EventSource::Performer));
    assert!(matches!(
        transition(&execution(), &step, header, Vec::new(), None),
        Err(EventRefusal::Source { .. })
    ));
    let timeout = Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Fail));
    assert_eq!(&[EventSource::Timer], sources(&timeout));
}

#[test]
fn a_proposal_is_named_exactly_by_a_confirmed_move() {
    let confirmed = Cause::Confirmed(EngineMove::Availability);
    let step = Move {
        item: PERSON,
        from: &TaskState::Planned,
        verb: &TaskTransition::Enable,
        cause: &confirmed,
    };
    let header = || Header::new(&time(), attribution(&EventSource::Performer));
    assert_eq!(
        Err(EventRefusal::Proposal),
        transition(&execution(), &step, header(), Vec::new(), None).map(|_| ())
    );
    let performer = Move {
        cause: &Cause::Performer,
        verb: &TaskTransition::Cancel,
        ..step
    };
    assert_eq!(
        Err(EventRefusal::Proposal),
        transition(
            &execution(),
            &performer,
            header(),
            Vec::new(),
            proposal_for(&confirmed)
        )
        .map(|_| ())
    );
}

#[test]
fn the_actor_is_named_exactly_when_the_source_is_a_party() {
    for source in [
        EventSource::Performer,
        EventSource::Notification,
        EventSource::Callback,
        EventSource::Service,
    ] {
        assert!(Attribution::new(source.clone(), Some(actor())).is_ok());
        assert!(matches!(
            Attribution::new(source, None),
            Err(EventRefusal::Actor { .. })
        ));
    }
    for source in [
        EventSource::System,
        EventSource::Timer,
        EventSource::StateTrigger,
    ] {
        assert!(Attribution::new(source.clone(), None).is_ok());
        assert!(matches!(
            Attribution::new(source, Some(actor())),
            Err(EventRefusal::Actor { .. })
        ));
    }
    assert!(matches!(
        Attribution::new(EventSource::Other("cron".to_owned()), None),
        Err(EventRefusal::NotASource(_))
    ));
}

#[test]
fn an_aggregate_change_names_no_verb_and_is_the_engines() {
    let pending = aggregate(
        &execution(),
        &TaskState::Underway,
        &TaskState::Completed,
        Header::new(&time(), Attribution::system()),
    )
    .unwrap();
    let ExecutionEvent::TaskTransitionEvent(event) = pending.at(3) else {
        panic!("an aggregate change is a TASK_TRANSITION_EVENT");
    };
    let TaskTransitionEvent::TaskTransitionEvent(data) = *event else {
        panic!("an aggregate change is no creation event");
    };
    assert_eq!(None, data.transition);
    assert!(
        aggregate(
            &execution(),
            &TaskState::Underway,
            &TaskState::Completed,
            Header::new(&time(), attribution(&EventSource::Performer)),
        )
        .is_err()
    );
}

/// A synthetic event of each concrete class, as canonical JSON.
#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
fn event(class: &str) -> serde_json::Value {
    let id = |value: &str| serde_json::json!({"_type": "HIER_OBJECT_ID", "value": value});
    let mut body = serde_json::json!({
        "_type": class,
        "sequence": 1,
        "time": {"_type": "Iso8601_date_time", "value": "2026-12-11T09:30:00+01:00"},
        "source": "system"
    });
    let fields = match class {
        "EXECUTION_STATUS_EVENT" => serde_json::json!({
            "target": id(EXECUTION), "from_status": "active", "to_status": "completed"
        }),
        "WORK_PLAN_EXECUTION_CREATED_EVENT" => serde_json::json!({
            "target": id(EXECUTION), "to_status": "planned",
            "definition": {"_type": "DEFINITION_ID",
                "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"},
            "subject_kind": "individual",
            "subject": {"_type": "PARTY_SELF"},
            "time_zone": "Europe/Amsterdam"
        }),
        "TASK_PLAN_EXECUTION_CREATED_EVENT" => serde_json::json!({
            "target": id(ITEM), "to_status": "planned", "plan_id": "main", "execution_number": 1
        }),
        "TASK_TRANSITION_EVENT" => serde_json::json!({
            "item_execution": id(ITEM), "item_id": "screen", "execution_number": 1,
            "transition": "enable", "from_state": "planned", "to_state": "available"
        }),
        "ITEM_EXECUTION_CREATED_EVENT" => serde_json::json!({
            "item_execution": id(ITEM), "item_id": "screen", "execution_number": 1,
            "to_state": "planned", "plan_execution": id(EXECUTION), "is_group": false,
            "discretionary": false
        }),
        "ALLOCATION_EVENT" => serde_json::json!({"target": id(ITEM), "kind": "released"}),
        "DISPATCH_EVENT" => serde_json::json!({
            "task_execution": id(ITEM), "correlation_id": "c-1", "kind": "sent"
        }),
        "DECISION_EVENT" => serde_json::json!({
            "module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
            "bound_variables": ["risk"]
        }),
        "CONTEXT_EVENT" => serde_json::json!({"variable": "lactate", "kind": "populated"}),
        "STRUCTURE_EVENT" => serde_json::json!({"kind": "timer_fired", "item_id": "screen"}),
        other => panic!("{other} is no event class"),
    };
    for (key, value) in fields.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

const CLASSES: [&str; 10] = [
    "EXECUTION_STATUS_EVENT",
    "WORK_PLAN_EXECUTION_CREATED_EVENT",
    "TASK_PLAN_EXECUTION_CREATED_EVENT",
    "TASK_TRANSITION_EVENT",
    "ITEM_EXECUTION_CREATED_EVENT",
    "ALLOCATION_EVENT",
    "DISPATCH_EVENT",
    "DECISION_EVENT",
    "CONTEXT_EVENT",
    "STRUCTURE_EVENT",
];

#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
fn pending(body: serde_json::Value) -> Result<Pending, EventRefusal> {
    Pending::new(serde_json::from_value::<ExecutionEvent>(body).unwrap())
}

#[test]
fn an_event_of_every_class_is_admitted_and_numbered_by_the_history() {
    for class in CLASSES {
        let pending = pending(event(class)).unwrap();
        let numbered = serde_json::to_value(pending.at(42)).unwrap();
        assert_eq!(class, numbered["_type"], "{class}");
        assert_eq!(42, numbered["sequence"], "{class}");
    }
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
fn each_class_invariant_refuses_its_negative_case() {
    let refused = |class: &str, patch: serde_json::Value| {
        let mut body = event(class);
        for (key, value) in patch.as_object().unwrap() {
            if value.is_null() {
                body.as_object_mut().unwrap().remove(key);
            } else {
                body[key] = value.clone();
            }
        }
        assert!(pending(body).is_err(), "{class} {patch}");
    };
    let actor = serde_json::to_value(actor()).unwrap();
    refused("CONTEXT_EVENT", serde_json::json!({"actor": actor}));
    refused("CONTEXT_EVENT", serde_json::json!({"source": "performer"}));
    refused(
        "EXECUTION_STATUS_EVENT",
        serde_json::json!({"from_status": null}),
    );
    refused(
        "EXECUTION_STATUS_EVENT",
        serde_json::json!({"from_status": "completed"}),
    );
    refused(
        "EXECUTION_STATUS_EVENT",
        serde_json::json!({"from_status": "completed", "to_status": "active"}),
    );
    refused(
        "TASK_TRANSITION_EVENT",
        serde_json::json!({"from_state": null}),
    );
    refused(
        "ITEM_EXECUTION_CREATED_EVENT",
        serde_json::json!({"from_state": "planned"}),
    );
    refused(
        "ALLOCATION_EVENT",
        serde_json::json!({"owner": actor, "source": "system"}),
    );
    refused("ALLOCATION_EVENT", serde_json::json!({"kind": "claimed"}));
    refused(
        "DISPATCH_EVENT",
        serde_json::json!({"outcome": "completed"}),
    );
    refused(
        "DISPATCH_EVENT",
        serde_json::json!({"kind": "callback", "outcome": "completed"}),
    );
    refused(
        "STRUCTURE_EVENT",
        serde_json::json!({"kind": "proposal_made"}),
    );
    refused(
        "STRUCTURE_EVENT",
        serde_json::json!({"record": {"_type": "HIER_OBJECT_ID", "value": ITEM}}),
    );
    refused(
        "STRUCTURE_EVENT",
        serde_json::json!({"kind": "due_time_set"}),
    );
    let marked = serde_json::json!({"from_status": "completed", "to_status": "entered_in_error"});
    let mut body = event("EXECUTION_STATUS_EVENT");
    for (key, value) in marked.as_object().unwrap() {
        body[key] = value.clone();
    }
    assert!(
        pending(body).is_ok(),
        "a terminal execution is marked in error"
    );
}
