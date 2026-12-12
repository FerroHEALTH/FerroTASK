// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers a reached item arms (PROC 2.0.0 draft, "Timing and events"):
//! each timer event kind and the timeout at its instant in the execution's
//! zone, a timeout's outcome on the open tasks of its item, the gate of a
//! waiting task and its enable, and the relative timing of a waiting task
//! read again after its target moved.

#![expect(
    clippy::disallowed_types,
    reason = "the definition members are built as canonical JSON, the wire seam of the generated model"
)]

use std::collections::BTreeSet;

use ferrotask_engine::arm::related::Window;
use ferrotask_engine::arm::retime::{self, Target, Waiting};
use ferrotask_engine::arm::timeout::{self, Notified, Timeout};
use ferrotask_engine::arm::{self, ArmError, Gate, NoAppointments, Slot, Specs, Timeline, Timer};
use ferrotask_engine::execution::{OpenTask, Work};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::{Commits, Task, WorkedBy};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use serde_json::{Value, json};

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn zoned(text: &str) -> ZonedDateTime {
    at(text).in_tz("Europe/Amsterdam").unwrap()
}

fn timeline(origin: &str) -> Timeline {
    Timeline::new(TimeZone::get("Europe/Amsterdam").unwrap(), at(origin))
}

fn duration(value: &str) -> Value {
    json!({"_type": "Iso8601_duration", "value": value})
}

fn item(start: Option<Value>, timeout: Option<Value>) -> PlanItem {
    let mut item = json!({
        "_type": "PERFORMABLE_TASK",
        "id": "dose",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "dose"},
        "required": true
    });
    if let Some(start) = start {
        item["start"] = start;
    }
    if let Some(timeout) = timeout {
        item["timeout"] = timeout;
    }
    serde_json::from_value(item).unwrap()
}

fn start(events: &Value) -> Value {
    json!({
        "_type": "START_SPEC",
        "events": events,
        "override": "prohibited",
        "confirmation": "none"
    })
}

fn timeout_spec(outcome: &str, after: &str) -> Value {
    json!({"_type": "TIMEOUT_SPEC", "after": duration(after), "outcome": outcome})
}

fn task(n: u32, state: &TaskState) -> TaskExecution {
    serde_json::from_value(json!({
        "_type": "TASK_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid(n).value()},
        "plan_execution": {"_type": "HIER_OBJECT_ID", "value": uid(800).value()},
        "item_id": format!("t{n}"),
        "execution_number": 1,
        "discretionary": false,
        "state": state.as_str()
    }))
    .unwrap()
}

const PERSON: Task = Task {
    worked_by: WorkedBy::Person,
    commits: Commits::NotToEhr,
};

#[test]
fn each_timer_event_kind_is_due_at_its_instant_in_the_executions_zone() {
    let line = timeline("2027-03-27T11:00:00Z");
    let reached = at("2027-03-27T11:00:00Z");
    let events = json!([
        {"_type": "DURATION_EVENT", "duration": duration("P1D")},
        {"_type": "TIMELINE_EVENT", "offset": duration("PT2H")},
        {"_type": "CLOCK_EVENT", "schedule": {
            "_type": "DV_PERIODIC_TIME_SPECIFICATION",
            "value": {"_type": "DV_PARSABLE", "value": "[20000101T0800]/(1d)", "formalism": "HL7:PIVL"}
        }}
    ]);
    let plan_item = item(Some(start(&events)), Some(timeout_spec("fail", "PT24H")));
    let armed = arm::arm(&Specs::of(&plan_item), reached, &line, &NoAppointments).unwrap();
    assert_eq!(
        vec![
            Timer {
                slot: Slot::Start(0),
                due: at("2027-03-28T10:00:00Z")
            },
            Timer {
                slot: Slot::Start(1),
                due: at("2027-03-27T13:00:00Z")
            },
            Timer {
                slot: Slot::Start(2),
                due: at("2027-03-28T06:00:00Z")
            },
            Timer {
                slot: Slot::Timeout,
                due: at("2027-03-28T11:00:00Z")
            },
        ],
        armed.timers,
        "P1D is 23 hours across the change, PT24H is 24, and the round is at 08:00 CEST"
    );
    assert_eq!(Some(at("2027-03-28T11:00:00Z")), armed.due_time);
}

#[test]
fn an_item_with_no_timer_event_arms_nothing() {
    let notification = json!([{"_type": "NOTIFICATION_EVENT", "kind": {
        "_type": "DV_CODED_TEXT",
        "value": "arrived",
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at1"
        }
    }}]);
    let plan_item = item(Some(start(&notification)), None);
    let armed = arm::arm(
        &Specs::of(&plan_item),
        at("2027-01-04T12:00:00Z"),
        &timeline("2027-01-04T12:00:00Z"),
        &NoAppointments,
    )
    .unwrap();
    assert_eq!(Vec::<Timer>::new(), armed.timers);
    assert_eq!(None, armed.due_time);
}

#[test]
fn a_timeout_with_both_bounds_is_refused() {
    let mut both = timeout_spec("fail", "PT1H");
    both["at"] = json!({"_type": "DURATION_EVENT", "duration": duration("PT1H")});
    let plan_item = item(None, Some(both));
    assert_eq!(
        Err(ArmError::Bound),
        arm::arm(
            &Specs::of(&plan_item),
            at("2027-01-04T12:00:00Z"),
            &timeline("2027-01-04T12:00:00Z"),
            &NoAppointments,
        )
    );
}

#[test]
fn a_slot_reads_back_from_its_kind() {
    for slot in [
        Slot::Start(2),
        Slot::Exit(0),
        Slot::Timeout,
        Slot::EarliestStart,
    ] {
        assert_eq!(Ok(slot), slot.to_string().parse());
    }
    assert!("start/x".parse::<Slot>().is_err());
    let timer = Timer {
        slot: Slot::Timeout,
        due: at("2027-01-04T12:00:00Z"),
    };
    assert_eq!(
        "6f1d2a3b-0000-4000-8000-000000000001/timeout",
        timer.key(&uid(1))
    );
}

fn spec(outcome: &str) -> TimeoutSpec {
    serde_json::from_value(timeout_spec(outcome, "PT1H")).unwrap()
}

#[test]
fn a_timeout_fails_unstarted_tasks_holds_a_persons_started_one_and_ends_a_callback_wait() {
    let planned = task(1, &TaskState::Planned);
    let underway = task(2, &TaskState::Underway);
    let mut waiting = task(3, &TaskState::Underway);
    waiting.correlation_id = Some("c-1".to_owned());
    let scope = [
        OpenTask {
            execution: &planned,
            work: Work::Person,
            commits: Commits::NotToEhr,
        },
        OpenTask {
            execution: &underway,
            work: Work::Person,
            commits: Commits::NotToEhr,
        },
        OpenTask {
            execution: &waiting,
            work: Work::Dispatch,
            commits: Commits::NotToEhr,
        },
    ];
    let now = zoned("2027-01-04T13:00:00Z");
    let spec = spec("fail");
    let done = timeout::apply(
        &Timeout {
            spec: &spec,
            scope: &scope,
            work_plan_execution: &uid(700),
            now: &now,
        },
        &mut || uid(600),
    )
    .unwrap();
    let states: Vec<_> = done
        .tasks
        .iter()
        .map(|task| (task.item_id.clone(), task.state.clone()))
        .collect();
    assert_eq!(
        vec![
            ("t1".to_owned(), TaskState::Failed),
            ("t3".to_owned(), TaskState::Failed)
        ],
        states
    );
    assert_eq!(1, done.holds.len());
    assert_eq!(HoldCause::Timeout, done.holds[0].cause);
    assert_eq!(None, done.holds[0].hold_until);
    assert_eq!(None, done.notify);
    assert!(done.events.iter().any(|event| matches!(
        event.event(),
        ExecutionEvent::DispatchEvent(dispatch) if dispatch.kind.as_str() == "cancel_sent"
    )));
}

#[test]
fn a_notify_timeout_leaves_the_tasks_open_and_names_who_to_notify() {
    let planned = task(1, &TaskState::Planned);
    let scope = [OpenTask {
        execution: &planned,
        work: Work::Person,
        commits: Commits::NotToEhr,
    }];
    let now = zoned("2027-01-04T13:00:00Z");
    let spec = spec("notify");
    let done = timeout::apply(
        &Timeout {
            spec: &spec,
            scope: &scope,
            work_plan_execution: &uid(700),
            now: &now,
        },
        &mut || uid(600),
    )
    .unwrap();
    assert!(done.tasks.is_empty() && done.events.is_empty());
    assert_eq!(Some(Notified::Owners), done.notify);
}

fn start_spec(value: &Value) -> StartSpec {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn the_gate_opens_only_when_every_event_occurred_and_the_earliest_start_passed() {
    let spec = start_spec(&start(&json!([
        {"_type": "DURATION_EVENT", "duration": duration("PT1H")},
        {"_type": "DURATION_EVENT", "duration": duration("PT2H")}
    ])));
    let one: BTreeSet<usize> = [0].into();
    let both: BTreeSet<usize> = [0, 1].into();
    let now = at("2027-01-04T14:00:00Z");
    let gate = |occurred, window| Gate {
        start: Some(&spec),
        occurred,
        preconditions: true,
        window,
    };
    assert!(!gate(&one, Window::Checked).open(now));
    assert!(gate(&both, Window::Checked).open(now));
    assert!(!gate(&both, Window::Waits).open(now));
    let later = Window::Bounds {
        earliest_start: Some(at("2027-01-04T15:00:00Z")),
        due_time: None,
    };
    assert!(!gate(&both, later).open(now));
    assert!(gate(&both, later).open(at("2027-01-04T15:00:00Z")));
    assert!(
        !Gate {
            preconditions: false,
            ..gate(&both, Window::Checked)
        }
        .open(now),
        "a precondition that is not true keeps the task waiting"
    );
}

#[test]
fn a_timer_enables_a_planned_task_and_records_its_source() {
    let planned = task(1, &TaskState::Planned);
    let (enabled, event) = arm::enable(
        &planned,
        PERSON,
        Attribution::timer(),
        &zoned("2027-01-04T13:00:00Z"),
    )
    .unwrap();
    assert_eq!(TaskState::Available, enabled.state);
    assert!(enabled.available_time.is_some());
    assert!(matches!(
        event.event(),
        ExecutionEvent::TaskTransitionEvent(transition)
            if serde_json::to_value(transition).unwrap()["source"] == "timer"
    ));
}

#[test]
fn a_waiting_task_is_retimed_from_its_targets_end_with_its_events_and_wake_timer() {
    let spec = start_spec(&json!({
        "_type": "START_SPEC",
        "related": [{
            "_type": "RELATED_TIMING",
            "target_id": "culture",
            "relationship": "after_end",
            "offset_min": duration("PT30M"),
            "offset_max": duration("PT60M")
        }],
        "override": "prohibited",
        "confirmation": "none"
    }));
    let waiting = task(1, &TaskState::Planned);
    let ended = Target {
        started: Some(at("2027-01-04T12:00:00Z")),
        ended: Some(at("2027-01-04T12:10:00Z")),
        planned_start: None,
    };
    let mut checked = BTreeSet::new();
    let retimed = retime::retime(
        Waiting {
            task: &waiting,
            start: &spec,
            timeout_due: Some(at("2027-01-04T13:00:00Z")),
        },
        &|id| (id == "culture").then_some(ended),
        &mut checked,
        &timeline("2027-01-04T12:00:00Z"),
        &zoned("2027-01-04T12:10:00Z"),
    )
    .unwrap();
    let instant = |value: Option<
        &openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime,
    >| { value.map(|value| value.value.parse::<Timestamp>().unwrap()) };
    assert_eq!(
        Some(at("2027-01-04T12:40:00Z")),
        instant(retimed.task.earliest_start.as_deref())
    );
    assert_eq!(
        Some(at("2027-01-04T13:00:00Z")),
        instant(retimed.task.due_time.as_deref()),
        "the timeout's due time is earlier than the relation's"
    );
    let kinds: Vec<_> = retimed
        .events
        .iter()
        .filter_map(|event| match event.event() {
            ExecutionEvent::StructureEvent(event) => Some(event.kind.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        vec![
            StructureEventKind::EarliestStartSet,
            StructureEventKind::DueTimeSet
        ],
        kinds
    );
    assert_eq!(
        Some(Timer {
            slot: Slot::EarliestStart,
            due: at("2027-01-04T12:40:00Z")
        }),
        retimed.wake
    );
}

/// A work plan of plan `p1` with a four-hour timeout, whose parallel body
/// holds `dose`, due 30 minutes after it is reached, and `review`, which
/// times out two hours after it is reached.
fn timed_plan() -> openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan {
    let task = |id: &str| {
        json!({
            "_type": "PERFORMABLE_TASK",
            "id": id,
            "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": id},
            "required": true
        })
    };
    let mut dose = task("dose");
    dose["start"] = start(&json!([{"_type": "DURATION_EVENT", "duration": duration("PT30M")}]));
    let mut review = task("review");
    review["timeout"] = timeout_spec("fail", "PT2H");
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "timeout": timeout_spec("fail", "PT4H"),
            "body": {
                "_type": "TASK_GROUP",
                "id": "body",
                "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"},
                "required": true,
                "ordering": "parallel",
                "join": "all",
                "members": [dose, review]
            }
        }]
    }))
    .unwrap()
}

#[test]
fn a_restore_derives_each_live_records_timers_from_the_instant_it_was_reached() {
    use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
    use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;

    let plan: TaskPlanExecution = serde_json::from_value(json!({
        "_type": "TASK_PLAN_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid(800).value()},
        "work_plan_execution": {"_type": "HIER_OBJECT_ID", "value": uid(900).value()},
        "plan_id": "p1",
        "execution_number": 1,
        "status": "active",
        "start_time": {"_type": "Iso8601_date_time", "value": "2027-01-04T12:00:00Z"}
    }))
    .unwrap();
    let mut dose = task(1, &TaskState::Planned);
    dose.item_id = "dose".to_owned();
    dose.earliest_start = Some(Box::new(
        openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime {
            value: "2027-01-04T13:00:00Z".to_owned(),
        },
    ));
    let mut review = task(2, &TaskState::Available);
    review.item_id = "review".to_owned();
    let unknown = task(3, &TaskState::Available);
    let (dose, review, unknown) = (
        ItemExecution::TaskExecution(Box::new(dose)),
        ItemExecution::TaskExecution(Box::new(review)),
        ItemExecution::TaskExecution(Box::new(unknown)),
    );
    let items = [
        arm::LiveItem {
            record: &dose,
            reached: at("2027-01-04T12:00:00Z"),
        },
        arm::LiveItem {
            record: &review,
            reached: at("2027-01-04T12:10:00Z"),
        },
        arm::LiveItem {
            record: &unknown,
            reached: at("2027-01-04T12:10:00Z"),
        },
    ];

    let armed = arm::rederive(
        &timed_plan(),
        &[plan],
        &items,
        &timeline("2027-01-04T12:00:00Z"),
        &NoAppointments,
    )
    .unwrap();
    let flat: Vec<(HierObjectId, Slot, Timestamp)> = armed
        .into_iter()
        .flat_map(|record| {
            record
                .timers
                .into_iter()
                .map(move |timer| (record.record.clone(), timer.slot, timer.due))
        })
        .collect();
    assert_eq!(
        vec![
            (uid(800), Slot::Timeout, at("2027-01-04T16:00:00Z")),
            (uid(1), Slot::Start(0), at("2027-01-04T12:30:00Z")),
            (uid(1), Slot::EarliestStart, at("2027-01-04T13:00:00Z")),
            (uid(2), Slot::Timeout, at("2027-01-04T14:10:00Z")),
        ],
        flat,
        "the plan at its start, each item from its reach, a planned task's window, and an item the definition does not hold arms nothing"
    );
}

/// A choice group of `kind` whose two branches wait for `PT30M` and for a
/// notification.
fn event_choice(kind: &str) -> PlanItem {
    let body = |id: &str| {
        json!({
            "_type": "PERFORMABLE_TASK",
            "id": id,
            "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": id},
            "required": true
        })
    };
    let notified = json!({
        "_type": "NOTIFICATION_EVENT",
        "kind": {"_type": "DV_CODED_TEXT", "value": "called", "defining_code": {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at1"}}
    });
    serde_json::from_value(json!({
        "_type": "CHOICE_GROUP",
        "id": "pick",
        "archetype_node_id": "id5",
        "name": {"_type": "DV_TEXT", "value": "pick"},
        "required": true,
        "choice_kind": kind,
        "branches": [
            {"_type": "CHOICE_BRANCH", "id": "soon", "is_default": false, "event": {"_type": "DURATION_EVENT", "duration": duration("PT30M")}, "body": body("soon_task")},
            {"_type": "CHOICE_BRANCH", "id": "called", "is_default": false, "event": notified, "body": body("called_task")}
        ],
        "override": "prohibited",
        "confirmation": "none"
    }))
    .unwrap()
}

// NOTE: PROC 2.0.0 draft, CHOICE_GROUP: an event choice waits for each branch's event, a timer event as a timer.
#[test]
fn an_event_choice_arms_each_branch_timer_event_in_its_branch_slot() {
    let item = event_choice("event");
    let armed = arm::arm(
        &Specs::of(&item),
        at("2027-01-04T12:00:00Z"),
        &timeline("2027-01-04T12:00:00Z"),
        &NoAppointments,
    )
    .unwrap();
    assert_eq!(
        vec![Timer {
            slot: Slot::Branch(0),
            due: at("2027-01-04T12:30:00Z")
        }],
        armed.timers,
        "the notification branch arms no timer"
    );
    assert_eq!("branch/0", Slot::Branch(0).to_string());
    assert_eq!(Ok(Slot::Branch(1)), "branch/1".parse());
}

#[test]
fn a_choice_of_another_kind_waits_for_no_branch_event() {
    let item = event_choice("performer");
    let armed = arm::arm(
        &Specs::of(&item),
        at("2027-01-04T12:00:00Z"),
        &timeline("2027-01-04T12:00:00Z"),
        &NoAppointments,
    )
    .unwrap();
    assert_eq!(Vec::<Timer>::new(), armed.timers);
}
