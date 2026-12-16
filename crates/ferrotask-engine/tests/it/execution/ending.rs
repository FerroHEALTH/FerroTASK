// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::*;

#[test]
fn cancel_ends_the_execution_and_its_open_plans() {
    let ended = end_with(&Ending::Cancel, &[]).unwrap();
    assert_eq!(ExecutionStatus::Cancelled, ended.execution.status);
    assert_eq!(Some(Box::new(at())), ended.execution.termination_time);
    assert_eq!(None, ended.execution.replaced_by);
    assert_eq!(1, ended.plans.len(), "the completed plan stays as it is");
    assert_eq!(uid(801), ended.plans[0].uid);
    assert_eq!(ExecutionStatus::Cancelled, ended.plans[0].status);
    assert_eq!(Some(Box::new(at())), ended.plans[0].end_time);
    let statuses: Vec<_> = ended
        .events
        .iter()
        .map(|event| {
            let event = json(event);
            (event["target"].clone(), event["change"]["status"].clone())
        })
        .collect();
    assert_eq!(
        vec![
            (uid_json(&uid(801)), serde_json::json!("cancelled")),
            (uid_json(&uid(700)), serde_json::json!("cancelled")),
        ],
        statuses,
        "the plans first, the work plan execution last"
    );
}

#[test]
fn abandon_ends_the_execution_abandoned() {
    let ended = end_with(&Ending::Abandon, &[]).unwrap();
    assert_eq!(ExecutionStatus::Abandoned, ended.execution.status);
    assert_eq!(ExecutionStatus::Abandoned, ended.plans[0].status);
}

#[test]
fn a_planned_execution_is_cancelled() {
    let caller = caller(Source::Performer);
    let at = at();
    let ended = end(
        &execution(ExecutionStatus::Planned),
        &[],
        &[],
        &Ending::Cancel,
        &Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        &mut || uid(1),
    )
    .unwrap();
    assert_eq!(ExecutionStatus::Cancelled, ended.execution.status);
}

#[test]
fn tasks_nobody_started_are_cancelled_under_every_ending() {
    let planned = task(1, "a", TaskState::Planned);
    let available = task(2, "b", TaskState::Available);
    for ending in [Ending::Cancel, Ending::Abandon, Ending::Replace(uid(3))] {
        let ended = end_with(
            &ending,
            &[
                open(&planned, Work::Person),
                open(&available, Work::Dispatch),
            ],
        )
        .unwrap();
        assert_eq!(
            vec![
                (uid(1), TaskTransition::Cancel, TaskState::Cancelled),
                (uid(2), TaskTransition::Cancel, TaskState::Cancelled),
            ],
            moves(&ended),
            "{ending:?}"
        );
        assert!(ended.tasks.iter().all(
            |task| task.state == TaskState::Cancelled && task.end_time == Some(Box::new(at()))
        ));
    }
}

#[test]
fn a_persons_started_task_is_held_with_the_endings_outcome() {
    for (ending, outcome) in [
        (Ending::Cancel, TaskTransition::Cancel),
        (Ending::Abandon, TaskTransition::Abandon),
        (Ending::Replace(uid(3)), TaskTransition::Cancel),
    ] {
        for state in [TaskState::Underway, TaskState::Suspended] {
            let started = task(1, "give_fluids", state.clone());
            let ended = end_with(&ending, &[open(&started, Work::Person)]).unwrap();
            assert_eq!(0, moves(&ended).len(), "the task does not move");
            assert_eq!(0, ended.tasks.len());
            assert_eq!(1, ended.holds.len());
            let hold = &ended.holds[0];
            assert_eq!(uid(501), hold.uid);
            assert_eq!(uid(700), hold.work_plan_execution);
            assert_eq!(uid(1), hold.task_execution);
            assert_eq!(HoldCause::ExecutionEnd, hold.cause);
            assert_eq!(outcome, hold.outcome, "{ending:?} {state:?}");
            assert_eq!(HoldState::Open, hold.state);
            assert_eq!(None, hold.hold_until);
            assert_eq!(at(), hold.created_time);
        }
    }
}

#[test]
fn a_hold_is_recorded_as_hold_opened_naming_it() {
    let started = task(1, "give_fluids", TaskState::Underway);
    let ended = end_with(&Ending::Cancel, &[open(&started, Work::Person)]).unwrap();
    let event = json(&ended.events[0]);
    assert_eq!("RECORD_EVENT", event["_type"]);
    assert_eq!(uid_json(&uid(501)), event["target"]);
    assert_eq!("HOLD", event["change"]["_type"]);
    assert_eq!("open", event["change"]["state"]);
    assert_eq!(uid_json(&uid(1)), event["change"]["task_execution"]);
}

#[test]
fn a_callback_wait_is_cancelled_at_once_and_its_target_told() {
    let waiting = TaskExecution {
        correlation_id: Some("corr-1".to_owned()),
        ..task(1, "lab_order", TaskState::Underway)
    };
    for ending in [Ending::Cancel, Ending::Abandon] {
        let ended = end_with(&ending, &[open(&waiting, Work::Dispatch)]).unwrap();
        let ExecutionEvent::DispatchEvent(sent) = ended.events[0].event() else {
            panic!("{:?}", ended.events[0]);
        };
        assert_eq!(DispatchKind::CancelSent, sent.kind);
        assert_eq!("corr-1", sent.correlation_id);
        assert_eq!(
            vec![(uid(1), TaskTransition::Cancel, TaskState::Cancelled)],
            moves(&ended),
            "{ending:?}"
        );
        assert_eq!(0, ended.holds.len());
    }
}

#[test]
fn a_callback_wait_with_no_correlation_id_is_refused() {
    let waiting = task(1, "lab_order", TaskState::Underway);
    assert_eq!(
        Err(EndError::NoCorrelation(uid(1))),
        end_with(&Ending::Cancel, &[open(&waiting, Work::Dispatch)])
    );
}

#[test]
fn a_sub_plan_task_takes_its_plans_status() {
    let sub_plan = task(1, "escalate", TaskState::Underway);
    for (ending, verb, to) in [
        (Ending::Cancel, TaskTransition::Cancel, TaskState::Cancelled),
        (
            Ending::Abandon,
            TaskTransition::Abandon,
            TaskState::Abandoned,
        ),
        (
            Ending::Replace(uid(3)),
            TaskTransition::Abandon,
            TaskState::Abandoned,
        ),
    ] {
        let ended = end_with(&ending, &[open(&sub_plan, Work::SubPlan)]).unwrap();
        assert_eq!(vec![(uid(1), verb, to)], moves(&ended), "{ending:?}");
    }
}

#[test]
fn a_started_decision_task_is_cancelled_under_every_ending() {
    let deciding = task(1, "score", TaskState::Underway);
    for ending in [Ending::Cancel, Ending::Abandon, Ending::Replace(uid(3))] {
        let ended = end_with(&ending, &[open(&deciding, Work::Decision)]).unwrap();
        assert_eq!(
            vec![(uid(1), TaskTransition::Cancel, TaskState::Cancelled)],
            moves(&ended),
            "{ending:?}"
        );
    }
}

#[test]
fn every_event_names_the_caller() {
    let planned = task(1, "a", TaskState::Planned);
    let started = task(2, "b", TaskState::Underway);
    let ended = end_with(
        &Ending::Cancel,
        &[open(&planned, Work::Person), open(&started, Work::Person)],
    )
    .unwrap();
    assert_eq!(
        4,
        ended.events.len(),
        "a move, a hold, a plan and the execution"
    );
    let actor = serde_json::to_value(caller(Source::Performer).actor).unwrap();
    for event in &ended.events {
        let event = json(event);
        assert_eq!(
            (
                &serde_json::json!("performer"),
                &actor,
                &serde_json::json!(at().value)
            ),
            (&event["source"], &event["actor"], &event["time"]["value"])
        );
    }
}

#[test]
fn an_ended_execution_is_not_ended_again() {
    let caller = caller(Source::Performer);
    let at = at();
    for status in [
        ExecutionStatus::Completed,
        ExecutionStatus::Cancelled,
        ExecutionStatus::Abandoned,
        ExecutionStatus::Failed,
        ExecutionStatus::EnteredInError,
    ] {
        let got = end(
            &execution(status.clone()),
            &[],
            &[],
            &Ending::Abandon,
            &Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
            &mut || uid(1),
        );
        assert_eq!(Err(EndError::Ended(status)), got);
    }
}

#[test]
fn a_status_outside_the_set_is_refused() {
    let caller = caller(Source::Performer);
    let at = at();
    let got = end(
        &execution(ExecutionStatus::Other("paused".to_owned())),
        &[],
        &[],
        &Ending::Cancel,
        &Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        &mut || uid(1),
    );
    assert_eq!(Err(EndError::NotAStatus("paused".to_owned())), got);
}

#[test]
fn a_terminal_task_given_as_open_is_refused() {
    let done = task(1, "a", TaskState::Completed);
    assert_eq!(
        Err(EndError::NotOpen(uid(1))),
        end_with(&Ending::Cancel, &[open(&done, Work::Person)])
    );
}
