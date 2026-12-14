// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The history model of the PROC 2.0.0 draft: every row of the transition
//! table recorded as its `TASK_TRANSITION_EVENT` with the source its cause
//! can have, every change carried as the attributes it set and cleared and
//! rebuilt by applying it, one admitted event per `EXECUTION_EVENT` class,
//! and a refusal per invariant the classes name. Every id is synthetic.

use ferrotask_engine::history::delta::{Delta, Record};
use ferrotask_engine::history::{
    self, Attribution, EventRefusal, Header, Move, Pending, sources, transition,
};
use ferrotask_engine::lifecycle::{Cause, Commits, EngineMove, Item, TABLE, Task, WorkedBy};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;

use crate::fixture::{self, blank_task};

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

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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

fn task(state: &TaskState) -> TaskExecution {
    TaskExecution {
        uid: ITEM.parse().unwrap(),
        item_id: "screen".to_owned(),
        state: state.clone(),
        ..blank_task()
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

fn proposal_for(cause: &Cause) -> Option<HierObjectId> {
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
                    let Ok(moved) = transition(&step, &header, proposal_for(&cause)) else {
                        continue;
                    };
                    covered = true;
                    assert_eq!(row.to(), moved.to());
                    let before = task(row.from());
                    let after = task(moved.to());
                    let pending = moved.event(header, &before, &after).unwrap();
                    let ExecutionEvent::TaskTransitionEvent(event) = pending.at(9) else {
                        panic!("a move is a TASK_TRANSITION_EVENT");
                    };
                    assert_eq!(9, event.sequence);
                    assert_eq!(*row.verb(), event.transition);
                    assert_eq!(source, &event.source);
                    assert_eq!(Some(ITEM), event.target.as_ref().map(HierObjectId::value));
                    let change = event.change.as_deref().unwrap();
                    assert_eq!(row.to().as_str(), change["state"], "{row:?}");
                    assert_eq!("TASK_EXECUTION", change["_type"]);
                    assert_eq!(
                        matches!(cause, Cause::Confirmed(_)),
                        event.proposal.is_some()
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
        transition(&step, &header, None),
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
        transition(&step, &header, None),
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
    let header = Header::new(&time(), attribution(&EventSource::Performer));
    assert_eq!(
        Err(EventRefusal::Proposal),
        transition(&step, &header, None).map(|_| ())
    );
    let performer = Move {
        cause: &Cause::Performer,
        verb: &TaskTransition::Cancel,
        ..step
    };
    assert_eq!(
        Err(EventRefusal::Proposal),
        transition(&performer, &header, proposal_for(&confirmed)).map(|_| ())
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

fn group(state: TaskState) -> ItemExecution {
    ItemExecution::GroupExecution(Box::new(GroupExecution {
        uid: ITEM.parse().unwrap(),
        plan_execution: EXECUTION.parse().unwrap(),
        item_id: "screen".to_owned(),
        execution_number: 1,
        iteration: None,
        parent: None,
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        chosen_branch: None,
        added_items: None,
    }))
}

#[test]
fn an_aggregate_change_is_a_record_event_of_the_groups_state() {
    let pending = history::changed(
        Header::new(&time(), Attribution::system()),
        &group(TaskState::Underway),
        &group(TaskState::Completed),
    )
    .unwrap();
    let ExecutionEvent::RecordEvent(event) = pending.at(3) else {
        panic!("an aggregate change names no verb");
    };
    let change = event.change.as_deref().unwrap().as_object().unwrap();
    assert_eq!(2, change.len(), "only _type and state: {change:?}");
    assert_eq!("completed", change["state"]);
    assert_eq!(
        Err(EventRefusal::Unchanged),
        history::changed(
            Header::new(&time(), Attribution::system()),
            &group(TaskState::Underway),
            &group(TaskState::Underway),
        )
        .map(|_| ())
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_creation_carries_every_attribute_and_a_change_only_what_it_set_and_cleared() {
    let mut before = fixture::task(1, "screen", TaskState::Available);
    before.owner = Some(Box::new(actor()));
    let created = Delta::of(None, &before).unwrap().unwrap();
    let event = history::event(
        Header::new(&time(), Attribution::system()),
        history::Verb::Record,
        Some(created),
    )
    .unwrap()
    .at(1);
    let mut record = serde_json::Map::new();
    history::read::apply(&mut record, &event);
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::Value::Object(record.clone())
    );

    let mut after = before.clone();
    after.owner = None;
    after.state = TaskState::Underway;
    let changed = history::changed(Header::new(&time(), Attribution::system()), &before, &after)
        .unwrap()
        .at(2);
    let change = history::read::change(&changed).unwrap();
    assert_eq!(2, change.len(), "only _type and state: {change:?}");
    assert_eq!(["owner".to_owned()], history::read::cleared(&changed));
    history::read::apply(&mut record, &changed);
    assert_eq!(
        serde_json::to_value(&after).unwrap(),
        serde_json::Value::Object(record)
    );
}

#[test]
fn a_context_values_value_and_the_history_head_are_in_no_change() {
    let mut execution = fixture::execution(ExecutionStatus::Planned);
    let created = Delta::of(None, &execution).unwrap().unwrap();
    let event = history::event(
        Header::new(&time(), Attribution::system()),
        history::Verb::Record,
        Some(created),
    )
    .unwrap()
    .at(1);
    assert!(
        !history::read::change(&event)
            .unwrap()
            .contains_key("history_head")
    );
    let before = execution.clone();
    execution.history_head = fixture::uid(5);
    assert_eq!(None, Delta::of(Some(&before), &execution).unwrap());
}

/// A record class with an attribute the generated model does not have yet,
/// to show that the history carries it with no change to its code.
#[derive(serde::Serialize)]
struct Later {
    #[serde(rename = "_type")]
    class: &'static str,
    uid: HierObjectId,
    state: &'static str,
    added_afterwards: Option<&'static str>,
}

impl Record for Later {
    fn uid(&self) -> &HierObjectId {
        &self.uid
    }
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn an_attribute_added_later_is_carried_and_rebuilt_by_the_generic_path() {
    let later = |added_afterwards| Later {
        class: "TASK_EXECUTION",
        uid: ITEM.parse().unwrap(),
        state: "underway",
        added_afterwards,
    };
    let header = || Header::new(&time(), Attribution::system());
    let created = history::record(header(), None, &later(None))
        .unwrap()
        .unwrap()
        .at(1);
    let set = history::changed(header(), &later(None), &later(Some("set")))
        .unwrap()
        .at(2);
    assert_eq!(
        "set",
        history::read::change(&set).unwrap()["added_afterwards"]
    );
    let mut record = serde_json::Map::new();
    history::read::apply(&mut record, &created);
    history::read::apply(&mut record, &set);
    assert_eq!(
        serde_json::to_value(later(Some("set"))).unwrap(),
        serde_json::Value::Object(record)
    );
}

#[test]
fn a_terminal_status_changes_only_to_entered_in_error() {
    let header = || Header::new(&time(), Attribution::system());
    let completed = fixture::execution(ExecutionStatus::Completed);
    let mut active = completed.clone();
    active.status = ExecutionStatus::Active;
    assert!(matches!(
        history::changed(header(), &completed, &active),
        Err(EventRefusal::Status { .. })
    ));
    let mut marked = completed.clone();
    marked.status = ExecutionStatus::EnteredInError;
    assert!(history::changed(header(), &completed, &marked).is_ok());
    assert!(matches!(
        history::changed(header(), &marked, &completed),
        Err(EventRefusal::Status { .. })
    ));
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
        "RECORD_EVENT" => serde_json::json!({
            "target": id(EXECUTION),
            "change": {"_type": "WORK_PLAN_EXECUTION", "status": "completed"}
        }),
        "TASK_TRANSITION_EVENT" => serde_json::json!({
            "target": id(ITEM), "transition": "enable",
            "change": {"_type": "TASK_EXECUTION", "state": "available"}
        }),
        "ALLOCATION_EVENT" => serde_json::json!({
            "target": id(ITEM), "kind": "released", "cleared": ["owner"]
        }),
        "DISPATCH_EVENT" => serde_json::json!({
            "target": id(ITEM), "correlation_id": "c-1", "kind": "sent",
            "change": {"_type": "TASK_EXECUTION", "correlation_id": "c-1"}
        }),
        "DECISION_EVENT" => serde_json::json!({
            "module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
            "bound_variables": ["risk"]
        }),
        "OCCURRENCE_EVENT" => serde_json::json!({"kind": "timer", "item_id": "screen"}),
        other => panic!("{other} is no event class"),
    };
    for (key, value) in fields.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
fn pending(body: serde_json::Value) -> Result<Pending, EventRefusal> {
    Pending::new(serde_json::from_value::<ExecutionEvent>(body).unwrap())
}

#[test]
fn an_event_of_every_class_is_admitted_and_numbered_by_the_history() {
    for class in history::read::CLASSES {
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
    refused("RECORD_EVENT", serde_json::json!({"actor": actor}));
    refused("RECORD_EVENT", serde_json::json!({"source": "performer"}));
    refused("RECORD_EVENT", serde_json::json!({"change": null}));
    refused("RECORD_EVENT", serde_json::json!({"target": null}));
    refused(
        "RECORD_EVENT",
        serde_json::json!({"change": {"_type": "PARTY_SELF"}}),
    );
    refused(
        "RECORD_EVENT",
        serde_json::json!({"change": {"_type": "CONTEXT_VALUE", "value": 140}}),
    );
    refused(
        "TASK_TRANSITION_EVENT",
        serde_json::json!({"change": {"_type": "TASK_EXECUTION", "owner": null}}),
    );
    refused(
        "TASK_TRANSITION_EVENT",
        serde_json::json!({"change": {"_type": "HOLD", "state": "open"}}),
    );
    refused("ALLOCATION_EVENT", serde_json::json!({"cleared": null}));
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
        "OCCURRENCE_EVENT",
        serde_json::json!({"target": {"_type": "HIER_OBJECT_ID", "value": ITEM}}),
    );
    refused(
        "OCCURRENCE_EVENT",
        serde_json::json!({"kind": "notification"}),
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_replacing_change_clears_every_attribute_the_class_table_declares_and_the_record_lacks() {
    let task = blank_task();
    let (target, change, cleared) = Delta::replacing(&task).unwrap().into_parts();
    assert_eq!(task.uid, target);
    let declared: Vec<&str> = openehr_proc::draft::proc_2_0::model::TABLE
        .classes
        .iter()
        .find(|class| class.name == "TASK_EXECUTION")
        .unwrap()
        .attributes
        .iter()
        .map(|attribute| attribute.name)
        .collect();
    for name in &declared {
        assert!(
            change.contains_key(*name) != cleared.iter().any(|cleared| cleared == name),
            "{name} is either set or cleared"
        );
    }
    let mut record = serde_json::Map::new();
    record.insert("added_by_an_earlier_event".to_owned(), serde_json::json!(1));
    record.insert(
        "owner".to_owned(),
        serde_json::json!({"_type": "PARTY_SELF"}),
    );
    let event = history::event(
        Header::new(&time(), Attribution::system()),
        history::Verb::Record,
        Some(Delta::replacing(&task).unwrap()),
    )
    .unwrap()
    .at(1);
    history::read::apply(&mut record, &event);
    assert_eq!(None, record.get("owner"), "a declared attribute is cleared");
    assert!(record.contains_key("added_by_an_earlier_event"));
}

#[test]
fn a_reader_rebuilds_every_record_at_any_sequence_through_one_path() {
    let planned = task(&TaskState::Planned);
    let mut available = planned.clone();
    available.state = TaskState::Available;
    let mut owned = available.clone();
    owned.owner = Some(Box::new(actor()));
    let header = || Header::new(&time(), Attribution::system());
    let events = [
        history::created(header(), &planned).at(1),
        history::changed(header(), &planned, &available)
            .unwrap()
            .at(2),
        history::changed(header(), &available, &owned)
            .unwrap()
            .at(3),
    ];
    let as_json = |task: &TaskExecution| serde_json::to_value(task).unwrap();
    for (up_to, expected) in [(1, &planned), (2, &available), (3, &owned)] {
        let rebuilt = history::read::Rebuilt::of(events.iter().rev(), Some(up_to));
        assert_eq!(
            Some(&as_json(expected)),
            rebuilt
                .get(ITEM)
                .map(|record| serde_json::Value::Object(record.clone()))
                .as_ref(),
            "at sequence {up_to}, whatever the order the events come in"
        );
    }
    assert_eq!(None, history::read::Rebuilt::of(&events, Some(0)).get(ITEM));
}
