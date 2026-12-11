// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Exits (PROC 2.0.0 draft, `EXIT_SPEC`) and the interruption of underway
//! work ("Interruption of underway work"): a non-interrupting and an
//! interrupting exit with their outcomes and history, a person's started
//! task ended only through a `HOLD`, an exit armed on a task plan ending
//! the whole plan, and the refusals.

use ferrotask_engine::execution::{OpenTask, Work};
use ferrotask_engine::exit::{self, Exit, ExitError, Exited, SettledItem};
use ferrotask_engine::history::{Attribution, Pending};
use ferrotask_engine::lifecycle::{Commits, Task, WorkedBy};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::hold::{self, Answerer};
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::json;

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn at(text: &str) -> ZonedDateTime {
    text.parse::<Timestamp>().unwrap().in_tz("UTC").unwrap()
}

fn person() -> PartyProxy {
    serde_json::from_value(json!({"_type": "PARTY_SELF"})).unwrap()
}

fn spec(interrupting: bool, outcome: &str, hold: Option<&str>) -> ExitSpec {
    let mut spec = json!({
        "_type": "EXIT_SPEC",
        "events": [{"_type": "NOTIFICATION_EVENT", "kind": {
            "_type": "DV_CODED_TEXT",
            "value": "stop",
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                "code_string": "at1"
            }
        }}],
        "interrupting": interrupting,
        "outcome": outcome,
        "confirmation": "none",
    });
    if let Some(hold) = hold {
        spec["hold"] = json!({"_type": "Iso8601_duration", "value": hold});
    }
    serde_json::from_value(spec).unwrap()
}

fn task(n: u32, state: TaskState) -> TaskExecution {
    TaskExecution {
        uid: uid(n),
        plan_execution: uid(800),
        item_id: format!("t{n}"),
        execution_number: 1,
        iteration: None,
        parent: Some(uid(900)),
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
        owner: None,
        business_status: None,
        priority: None,
        correlation_id: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    }
}

fn group() -> GroupExecution {
    GroupExecution {
        uid: uid(900),
        plan_execution: uid(800),
        item_id: "ward_round".to_owned(),
        execution_number: 1,
        iteration: None,
        parent: None,
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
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

fn plan() -> TaskPlanExecution {
    serde_json::from_value(json!({
        "_type": "TASK_PLAN_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid(800).value()},
        "work_plan_execution": {"_type": "HIER_OBJECT_ID", "value": uid(700).value()},
        "plan_id": "p1",
        "execution_number": 1,
        "status": "active"
    }))
    .unwrap()
}

fn open(execution: &TaskExecution, work: Work) -> OpenTask<'_> {
    OpenTask {
        execution,
        work,
        commits: Commits::NotToEhr,
    }
}

fn holds() -> impl FnMut() -> HierObjectId {
    let mut next = 500;
    move || {
        next += 1;
        uid(next)
    }
}

/// Each event as `(class, item, detail)`: a transition's verb and state, a
/// structure event's kind, a dispatch event's kind, a status change.
fn events(events: &[Pending]) -> Vec<(String, String)> {
    events
        .iter()
        .map(|pending| match pending.event() {
            ExecutionEvent::TaskTransitionEvent(event) => match event.as_ref() {
                TaskTransitionEvent::TaskTransitionEvent(data) => (
                    data.item_id.clone(),
                    format!(
                        "{} {}",
                        data.transition
                            .as_ref()
                            .map_or("aggregate", TaskTransition::as_str),
                        data.to_state.as_str()
                    ),
                ),
                TaskTransitionEvent::ItemExecutionCreatedEvent(_) => {
                    panic!("an exit creates nothing")
                }
            },
            ExecutionEvent::StructureEvent(event) => (
                event.item_id.clone().unwrap_or_default(),
                event.kind.as_str().to_owned(),
            ),
            ExecutionEvent::DispatchEvent(event) => (String::new(), event.kind.as_str().to_owned()),
            ExecutionEvent::ExecutionStatusEvent(event) => match event.as_ref() {
                ExecutionStatusEvent::ExecutionStatusEvent(data) => {
                    (String::new(), data.to_status.as_str().to_owned())
                }
                _ => panic!("a status change"),
            },
            other => panic!("an exit records no {other:?}"),
        })
        .collect()
}

fn pair(item: &str, detail: &str) -> (String, String) {
    (item.to_owned(), detail.to_owned())
}

#[test]
fn a_non_interrupting_exit_ends_unstarted_work_and_completes_when_started_work_ends() {
    let planned = task(1, TaskState::Planned);
    let available = task(2, TaskState::Available);
    let underway = task(3, TaskState::Underway);
    let scope = [
        open(&planned, Work::Person),
        open(&available, Work::Person),
        open(&underway, Work::Person),
    ];
    let group = group();
    let now = at("2027-01-04T12:00:00Z");
    let spec = spec(false, "cancelled", None);
    let exiting = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::new(EventSource::Notification, Some(person())).unwrap(),
            proposal: None,
            now: &now,
        },
        &mut holds(),
    )
    .unwrap();
    assert_eq!(
        vec![TaskState::Cancelled, TaskState::Cancelled],
        exiting
            .tasks
            .iter()
            .map(|task| task.state.clone())
            .collect::<Vec<_>>()
    );
    assert!(exiting.holds.is_empty(), "no hold without interrupting");
    assert_eq!(
        vec![uid(3)],
        exiting.open,
        "the underway task is left to finish"
    );
    assert_eq!(None, exiting.settled, "the exit completes when it ends");
    assert_eq!(
        vec![
            pair("t1", "cancel cancelled"),
            pair("t2", "cancel cancelled")
        ],
        events(&exiting.events)
    );
    let settled = exit::settle(Exited::Group(&group), &spec.outcome, &now).unwrap();
    let SettledItem::Group(exited) = &settled.item else {
        panic!("a group settles as a group");
    };
    assert_eq!(TaskState::Cancelled, exited.state);
    assert_eq!(
        vec![
            pair("ward_round", "aggregate cancelled"),
            pair("ward_round", "exited")
        ],
        events(&settled.events)
    );
}

/// An interrupting exit with outcome `abandoned` and a hold of PT5M over
/// a planned task, a person's underway and suspended tasks, a callback
/// wait and a started decision task.
fn interrupted() -> exit::Exiting {
    let planned = task(1, TaskState::Planned);
    let underway = task(2, TaskState::Underway);
    let suspended = task(3, TaskState::Suspended);
    let mut waiting = task(4, TaskState::Underway);
    waiting.correlation_id = Some("c-4".to_owned());
    let deciding = task(5, TaskState::Underway);
    let scope = [
        open(&planned, Work::Person),
        open(&underway, Work::Person),
        open(&suspended, Work::Person),
        open(&waiting, Work::Dispatch),
        open(&deciding, Work::Decision),
    ];
    let group = group();
    let now = at("2027-01-04T12:00:00Z");
    let spec = spec(true, "abandoned", Some("PT5M"));
    exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::system(),
            proposal: None,
            now: &now,
        },
        &mut holds(),
    )
    .unwrap()
}

#[test]
fn an_interrupting_exit_holds_a_person_s_started_task_and_cancels_a_callback_wait_at_once() {
    let exiting = interrupted();
    assert_eq!(
        vec![
            (uid(1), TaskState::Abandoned),
            (uid(4), TaskState::Cancelled)
        ],
        exiting
            .tasks
            .iter()
            .map(|task| (task.uid.clone(), task.state.clone()))
            .collect::<Vec<_>>(),
        "a person's started task is never moved by the exit itself"
    );
    assert_eq!(vec![uid(2), uid(3), uid(5)], exiting.open);
    assert_eq!(None, exiting.settled);
    assert_eq!(2, exiting.holds.len());
    for (hold, held) in exiting.holds.iter().zip([uid(2), uid(3)]) {
        assert_eq!(held, hold.task_execution);
        assert_eq!(HoldCause::Exit, hold.cause);
        assert_eq!(TaskTransition::Abandon, hold.outcome);
        assert_eq!(HoldState::Open, hold.state);
        assert_eq!(
            "2027-01-04T12:05:00Z",
            hold.hold_until.as_deref().unwrap().value
        );
    }
    assert_eq!(
        vec![
            pair("t1", "abandon abandoned"),
            pair("", "hold_opened"),
            pair("", "hold_opened"),
            pair("", "cancel_sent"),
            pair("t4", "cancel cancelled"),
        ],
        events(&exiting.events)
    );
}

#[test]
fn a_hold_ends_by_acknowledgement_or_once_its_hold_until_passes_with_the_exit_s_outcome() {
    let exiting = interrupted();
    let person_task = Task {
        worked_by: WorkedBy::Person,
        commits: Commits::NotToEhr,
    };
    let later = at("2027-01-04T12:02:00Z");
    let acknowledged = hold::acknowledge(
        &exiting.holds[0],
        Answerer::Owner,
        person(),
        person_task,
        &TaskState::Underway,
        Stamp {
            sequence: 0,
            now: &later,
        },
    )
    .unwrap();
    assert_eq!(TaskState::Abandoned, acknowledged.applied.unwrap().to);
    assert!(matches!(
        hold::expire(
            &exiting.holds[1],
            person_task,
            &TaskState::Suspended,
            Stamp {
                sequence: 0,
                now: &later
            }
        ),
        Err(hold::HoldRefusal::NotDue)
    ));
    let due = at("2027-01-04T12:05:00Z");
    let expired = hold::expire(
        &exiting.holds[1],
        person_task,
        &TaskState::Suspended,
        Stamp {
            sequence: 0,
            now: &due,
        },
    )
    .unwrap();
    assert_eq!(TaskState::Abandoned, expired.applied.unwrap().to);
}

#[test]
fn an_exit_armed_on_a_task_plan_ends_the_whole_plan() {
    let planned = task(1, TaskState::Planned);
    let available = task(2, TaskState::Available);
    let scope = [
        open(&planned, Work::Person),
        open(&available, Work::Dispatch),
    ];
    let plan = plan();
    let now = at("2027-01-04T12:00:00Z");
    let spec = spec(true, "completed", None);
    let exiting = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Plan(&plan),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::system(),
            proposal: None,
            now: &now,
        },
        &mut holds(),
    )
    .unwrap();
    assert_eq!(Vec::<HierObjectId>::new(), exiting.open);
    let settled = exiting.settled.expect("nothing is left open");
    let SettledItem::Plan(ended) = &settled.item else {
        panic!("a plan settles as a plan");
    };
    assert_eq!(ExecutionStatus::Completed, ended.status);
    assert!(ended.end_time.is_some());
    assert_eq!(
        vec![
            pair("t1", "cancel cancelled"),
            pair("t2", "cancel cancelled"),
        ],
        events(&exiting.events)
    );
    assert_eq!(
        vec![pair("", "completed"), pair("p1", "exited")],
        events(&settled.events)
    );
}

#[test]
fn an_exit_armed_on_a_task_ends_it_and_records_its_exit() {
    let available = task(1, TaskState::Available);
    let scope = [open(&available, Work::Person)];
    let now = at("2027-01-04T12:00:00Z");
    let spec = spec(false, "cancelled", None);
    let exiting = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Task(&available),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::new(EventSource::StateTrigger, None).unwrap(),
            proposal: None,
            now: &now,
        },
        &mut holds(),
    )
    .unwrap();
    assert_eq!(TaskState::Cancelled, exiting.tasks[0].state);
    let settled = exiting.settled.unwrap();
    assert_eq!(SettledItem::Task, settled.item);
    assert_eq!(vec![pair("t1", "exited")], events(&settled.events));
}

#[test]
fn a_confirmed_exit_is_the_confirming_person_s_act() {
    let planned = task(1, TaskState::Planned);
    let scope = [open(&planned, Work::Person)];
    let group = group();
    let now = at("2027-01-04T12:00:00Z");
    let spec = spec(false, "cancelled", None);
    let exiting = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::new(EventSource::Performer, Some(person())).unwrap(),
            proposal: Some(uid(600)),
            now: &now,
        },
        &mut holds(),
    )
    .unwrap();
    let ExecutionEvent::TaskTransitionEvent(event) = exiting.events[0].event() else {
        panic!("a transition");
    };
    let TaskTransitionEvent::TaskTransitionEvent(data) = event.as_ref() else {
        panic!("a move");
    };
    assert_eq!(EventSource::Performer, data.source);
    assert_eq!(Some(uid(600)), data.proposal);
    let unconfirmed = exit::exit(
        &Exit {
            spec: &spec,
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::new(EventSource::Performer, Some(person())).unwrap(),
            proposal: None,
            now: &now,
        },
        &mut holds(),
    );
    assert!(
        matches!(unconfirmed, Err(ExitError::Event(_))),
        "an exit a person caused names its proposal: {unconfirmed:?}"
    );
}

#[test]
fn the_draft_s_refusals_hold() {
    let available = task(1, TaskState::Available);
    let completed = task(2, TaskState::Completed);
    let group = group();
    let now = at("2027-01-04T12:00:00Z");
    let make = |spec: &ExitSpec, item: Exited<'_>, scope: &[OpenTask<'_>]| {
        exit::exit(
            &Exit {
                spec,
                item,
                scope,
                work_plan_execution: &uid(700),
                attribution: Attribution::system(),
                proposal: None,
                now: &now,
            },
            &mut holds(),
        )
        .map(|_| ())
    };
    assert!(matches!(
        make(
            &spec(false, "completed", None),
            Exited::Task(&available),
            &[open(&available, Work::Person)]
        ),
        Err(ExitError::CompletedTask)
    ));
    assert!(matches!(
        make(
            &spec(false, "cancelled", None),
            Exited::Group(&group),
            &[open(&completed, Work::Person)]
        ),
        Err(ExitError::NotOpen(_))
    ));
    let mut ended = group.clone();
    ended.state = TaskState::Completed;
    assert!(matches!(
        make(&spec(false, "cancelled", None), Exited::Group(&ended), &[]),
        Err(ExitError::Ended)
    ));
    let waiting = task(3, TaskState::Underway);
    assert!(matches!(
        make(
            &spec(true, "cancelled", None),
            Exited::Group(&group),
            &[open(&waiting, Work::Dispatch)]
        ),
        Err(ExitError::NoCorrelation(_))
    ));
    assert!(matches!(
        make(&spec(true, "stopped", None), Exited::Group(&group), &[]),
        Err(ExitError::NotAnOutcome(_))
    ));
}

#[test]
fn a_hold_released_by_the_performer_s_own_end_applies_nothing() {
    let underway = task(1, TaskState::Underway);
    let scope = [open(&underway, Work::Person)];
    let group = group();
    let now = at("2027-01-04T12:00:00Z");
    let exiting = exit::exit(
        &Exit {
            spec: &spec(true, "cancelled", Some("PT5M")),
            item: Exited::Group(&group),
            scope: &scope,
            work_plan_execution: &uid(700),
            attribution: Attribution::system(),
            proposal: None,
            now: &now,
        },
        &mut holds(),
    )
    .unwrap();
    let released = hold::release(
        &exiting.holds[0],
        Stamp {
            sequence: 0,
            now: &now,
        },
    )
    .unwrap();
    assert_eq!(HoldState::Released, released.hold.state);
    assert_eq!(None, released.applied);
}
