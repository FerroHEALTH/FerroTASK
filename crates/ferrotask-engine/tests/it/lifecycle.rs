// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The closed transition table of the PROC 2.0.0 draft ("Task lifecycle"):
//! one case per cell of the state and verb grid, each row checked against
//! its "caused by" column, the never-list, callbacks, retry and entered in
//! error.

use std::collections::{BTreeSet, VecDeque};

use ferrotask_engine::lifecycle::{
    Cause, Commits, Enclosing, EngineMove, Item, Necessity, NeverRule, Outcome, Refusal,
    RetryRefusal, START, STATES, TABLE, Task, VERBS, WorkedBy, after_entered_in_error, callback,
    never, outcome, retry, sends_cancellation, transition,
};
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

/// A system's task that commits nothing: the never-list refuses only an
/// engine `mark_in_error` on it.
const SYSTEM: Item = Item::Task(Task {
    worked_by: WorkedBy::System,
    commits: Commits::NotToEhr,
});

/// A person's task that commits to an EHR.
const PERSON: Item = Item::Task(Task {
    worked_by: WorkedBy::Person,
    commits: Commits::ToEhr,
});

/// A system's task that commits to an EHR.
const SYSTEM_EHR: Item = Item::Task(Task {
    worked_by: WorkedBy::System,
    commits: Commits::ToEhr,
});

/// The draft's table, row by row, as the draft lists it.
fn draft() -> Vec<(TaskState, TaskTransition, TaskState)> {
    use TaskState::{
        Abandoned, Available, Cancelled, Completed, EnteredInError, Failed, Planned, Suspended,
        Underway,
    };
    use TaskTransition::{
        Abandon, Cancel, Commence, Complete, Enable, Fail, Finish, MarkInError, Release, Resume,
        StartEarly, Suspend,
    };
    vec![
        (Planned, Enable, Available),
        (Planned, StartEarly, Available),
        (Planned, Cancel, Cancelled),
        (Planned, Abandon, Abandoned),
        (Planned, Fail, Failed),
        (Available, Commence, Underway),
        (Available, Complete, Completed),
        (Available, Cancel, Cancelled),
        (Available, Abandon, Abandoned),
        (Available, Fail, Failed),
        (Underway, Finish, Completed),
        (Underway, Suspend, Suspended),
        (Underway, Release, Available),
        (Underway, Cancel, Cancelled),
        (Underway, Abandon, Abandoned),
        (Underway, Fail, Failed),
        (Suspended, Resume, Underway),
        (Suspended, Release, Available),
        (Suspended, Cancel, Cancelled),
        (Suspended, Abandon, Abandoned),
        (Suspended, Fail, Failed),
        (Planned, MarkInError, EnteredInError),
        (Available, MarkInError, EnteredInError),
        (Underway, MarkInError, EnteredInError),
        (Suspended, MarkInError, EnteredInError),
        (Completed, MarkInError, EnteredInError),
        (Cancelled, MarkInError, EnteredInError),
        (Abandoned, MarkInError, EnteredInError),
        (Failed, MarkInError, EnteredInError),
    ]
}

fn callback_outcomes() -> Vec<CallbackOutcome> {
    vec![
        CallbackOutcome::Accepted,
        CallbackOutcome::InProgress,
        CallbackOutcome::Suspended,
        CallbackOutcome::Completed,
        CallbackOutcome::Failed,
        CallbackOutcome::Rejected,
    ]
}

fn engine_moves() -> Vec<EngineMove> {
    let mut moves = vec![
        EngineMove::Availability,
        EngineMove::Exit(ExitOutcome::Completed),
        EngineMove::Exit(ExitOutcome::Cancelled),
        EngineMove::Exit(ExitOutcome::Abandoned),
        EngineMove::JoinCompleted,
        EngineMove::ScopeEnded,
        EngineMove::Timeout(TimeoutOutcome::Abandon),
        EngineMove::Timeout(TimeoutOutcome::Fail),
        EngineMove::Timeout(TimeoutOutcome::Notify),
        EngineMove::BlockingDispatch,
        EngineMove::DecisionStart,
        EngineMove::SubPlanStart,
        EngineMove::NonBlockingDispatch,
        EngineMove::NotMade,
        EngineMove::CallFailed,
        EngineMove::DecisionEnded(EvaluationStatus::Completed),
        EngineMove::DecisionEnded(EvaluationStatus::NotApplicable),
        EngineMove::DecisionEnded(EvaluationStatus::DataRequired),
        EngineMove::DecisionEnded(EvaluationStatus::Failed),
        EngineMove::CallbackWaitEnded,
        EngineMove::FocusUnresolved,
        EngineMove::JoinUnreachable,
    ];
    moves.extend(statuses().into_iter().map(EngineMove::StartedPlanEnded));
    moves.extend(statuses().into_iter().map(EngineMove::ExecutionEnded));
    moves.extend(VERBS.iter().cloned().map(EngineMove::HoldEnded));
    moves
}

/// The eight `EXECUTION_STATUS` values.
fn statuses() -> Vec<ExecutionStatus> {
    vec![
        ExecutionStatus::Planned,
        ExecutionStatus::Active,
        ExecutionStatus::Suspended,
        ExecutionStatus::Completed,
        ExecutionStatus::Cancelled,
        ExecutionStatus::Abandoned,
        ExecutionStatus::Failed,
        ExecutionStatus::EnteredInError,
    ]
}

/// Every cause the table can be asked about.
fn every_cause() -> Vec<Cause> {
    let mut causes = vec![Cause::Performer];
    causes.extend(callback_outcomes().into_iter().map(Cause::Callback));
    causes.extend(engine_moves().into_iter().map(Cause::Engine));
    causes.extend(engine_moves().into_iter().map(Cause::Confirmed));
    causes.push(Cause::Recovered);
    causes
}

/// A completion the CDR holds, recorded after a restore.
fn recovered() -> Vec<Cause> {
    vec![Cause::Recovered]
}

fn performer() -> Vec<Cause> {
    vec![Cause::Performer]
}

fn cb(outcome: CallbackOutcome) -> Vec<Cause> {
    vec![Cause::Callback(outcome)]
}

/// An engine move and the same move confirmed by a person.
fn e(engine: EngineMove) -> Vec<Cause> {
    vec![Cause::Engine(engine.clone()), Cause::Confirmed(engine)]
}

/// One row: it is in the table, and exactly the causes its "caused by"
/// column names move it, on an item the never-list leaves alone.
macro_rules! row {
    ($name:ident: $from:ident, $verb:ident => $to:ident; $($admits:expr),+ $(,)?) => {
        #[test]
        fn $name() {
            let (from, verb, to) = (TaskState::$from, TaskTransition::$verb, TaskState::$to);
            assert!(
                TABLE.iter().any(|r| *r.from() == from && *r.verb() == verb && *r.to() == to),
                "the row is in the table"
            );
            let admitted: Vec<Cause> = [$($admits),+].concat();
            let causes = every_cause();
            for cause in &admitted {
                assert!(causes.contains(cause), "{cause:?} is in the catalogue");
            }
            for cause in causes {
                let got = transition(SYSTEM, &from, &verb, &cause);
                if admitted.contains(&cause) {
                    assert_eq!(Ok(to.clone()), got, "{cause:?}");
                } else if verb == TaskTransition::MarkInError
                    && matches!(cause, Cause::Engine(_))
                {
                    assert!(
                        matches!(got, Err(Refusal::Never { rule: NeverRule::MarksInError, .. })),
                        "{cause:?}: {got:?}"
                    );
                } else {
                    assert!(matches!(got, Err(Refusal::NotAdmitted { .. })), "{cause:?}: {got:?}");
                }
            }
        }
    };
}

/// One pair with no row: every cause is refused with `NoTransition`, on a
/// task and on a group.
macro_rules! refused {
    ($name:ident: $from:ident, $verb:ident) => {
        #[test]
        fn $name() {
            let (from, verb) = (TaskState::$from, TaskTransition::$verb);
            assert!(!TABLE.iter().any(|r| *r.from() == from && *r.verb() == verb));
            for item in [SYSTEM, PERSON, Item::Group] {
                for cause in every_cause() {
                    assert_eq!(
                        Err(Refusal::NoTransition {
                            from: from.clone(),
                            verb: verb.clone()
                        }),
                        transition(item, &from, &verb, &cause),
                        "{item:?} {cause:?}"
                    );
                }
            }
        }
    };
}

mod rows {
    use super::*;

    row!(planned_enable: Planned, Enable => Available; e(EngineMove::Availability));
    row!(planned_start_early: Planned, StartEarly => Available; performer());
    row!(planned_cancel: Planned, Cancel => Cancelled;
        performer(),
        e(EngineMove::Exit(ExitOutcome::Cancelled)),
        e(EngineMove::Exit(ExitOutcome::Completed)),
        e(EngineMove::JoinCompleted),
        e(EngineMove::ScopeEnded),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Cancelled)),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Abandoned)));
    row!(planned_abandon: Planned, Abandon => Abandoned;
        performer(),
        e(EngineMove::Exit(ExitOutcome::Abandoned)),
        e(EngineMove::Timeout(TimeoutOutcome::Abandon)));
    row!(planned_fail: Planned, Fail => Failed;
        e(EngineMove::Timeout(TimeoutOutcome::Fail)),
        e(EngineMove::FocusUnresolved),
        e(EngineMove::JoinUnreachable));
    row!(available_commence: Available, Commence => Underway;
        performer(),
        e(EngineMove::BlockingDispatch),
        e(EngineMove::DecisionStart),
        e(EngineMove::SubPlanStart));
    row!(available_complete: Available, Complete => Completed;
        performer(),
        e(EngineMove::NonBlockingDispatch),
        recovered());
    row!(available_cancel: Available, Cancel => Cancelled;
        performer(),
        e(EngineMove::Exit(ExitOutcome::Cancelled)),
        e(EngineMove::Exit(ExitOutcome::Completed)),
        e(EngineMove::JoinCompleted),
        e(EngineMove::ScopeEnded),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Cancelled)),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Abandoned)));
    row!(available_abandon: Available, Abandon => Abandoned;
        performer(),
        e(EngineMove::Exit(ExitOutcome::Abandoned)),
        e(EngineMove::Timeout(TimeoutOutcome::Abandon)));
    row!(available_fail: Available, Fail => Failed;
        e(EngineMove::NotMade),
        e(EngineMove::Timeout(TimeoutOutcome::Fail)));
    row!(underway_finish: Underway, Finish => Completed;
        performer(),
        cb(CallbackOutcome::Completed),
        e(EngineMove::DecisionEnded(EvaluationStatus::Completed)),
        e(EngineMove::DecisionEnded(EvaluationStatus::NotApplicable)),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Completed)),
        recovered());
    row!(underway_suspend: Underway, Suspend => Suspended;
        performer(),
        cb(CallbackOutcome::Suspended));
    row!(underway_release: Underway, Release => Available; performer());
    row!(underway_cancel: Underway, Cancel => Cancelled;
        performer(),
        e(EngineMove::HoldEnded(TaskTransition::Cancel)),
        e(EngineMove::CallbackWaitEnded),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Cancelled)),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Cancelled)),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Abandoned)));
    row!(underway_abandon: Underway, Abandon => Abandoned;
        performer(),
        e(EngineMove::Timeout(TimeoutOutcome::Abandon)),
        e(EngineMove::HoldEnded(TaskTransition::Abandon)),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Abandoned)));
    row!(underway_fail: Underway, Fail => Failed;
        performer(),
        e(EngineMove::Timeout(TimeoutOutcome::Fail)),
        cb(CallbackOutcome::Failed),
        cb(CallbackOutcome::Rejected),
        e(EngineMove::CallFailed),
        e(EngineMove::DecisionEnded(EvaluationStatus::Failed)),
        e(EngineMove::DecisionEnded(EvaluationStatus::DataRequired)),
        e(EngineMove::HoldEnded(TaskTransition::Fail)),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Failed)));
    row!(suspended_resume: Suspended, Resume => Underway;
        performer(),
        cb(CallbackOutcome::InProgress));
    row!(suspended_release: Suspended, Release => Available; performer());
    row!(suspended_cancel: Suspended, Cancel => Cancelled;
        performer(),
        e(EngineMove::HoldEnded(TaskTransition::Cancel)),
        e(EngineMove::CallbackWaitEnded),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Cancelled)),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Cancelled)),
        e(EngineMove::ExecutionEnded(ExecutionStatus::Abandoned)));
    row!(suspended_abandon: Suspended, Abandon => Abandoned;
        performer(),
        e(EngineMove::Timeout(TimeoutOutcome::Abandon)),
        e(EngineMove::HoldEnded(TaskTransition::Abandon)),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Abandoned)));
    row!(suspended_fail: Suspended, Fail => Failed;
        performer(),
        e(EngineMove::Timeout(TimeoutOutcome::Fail)),
        cb(CallbackOutcome::Failed),
        cb(CallbackOutcome::Rejected),
        e(EngineMove::CallFailed),
        e(EngineMove::DecisionEnded(EvaluationStatus::Failed)),
        e(EngineMove::DecisionEnded(EvaluationStatus::DataRequired)),
        e(EngineMove::HoldEnded(TaskTransition::Fail)),
        e(EngineMove::StartedPlanEnded(ExecutionStatus::Failed)));
    row!(planned_mark_in_error: Planned, MarkInError => EnteredInError; performer());
    row!(available_mark_in_error: Available, MarkInError => EnteredInError; performer());
    row!(underway_mark_in_error: Underway, MarkInError => EnteredInError; performer());
    row!(suspended_mark_in_error: Suspended, MarkInError => EnteredInError; performer());
    row!(completed_mark_in_error: Completed, MarkInError => EnteredInError; performer());
    row!(cancelled_mark_in_error: Cancelled, MarkInError => EnteredInError; performer());
    row!(abandoned_mark_in_error: Abandoned, MarkInError => EnteredInError; performer());
    row!(failed_mark_in_error: Failed, MarkInError => EnteredInError; performer());
}

mod refusals {
    use super::*;

    refused!(planned_by_commence: Planned, Commence);
    refused!(planned_by_complete: Planned, Complete);
    refused!(planned_by_finish: Planned, Finish);
    refused!(planned_by_suspend: Planned, Suspend);
    refused!(planned_by_resume: Planned, Resume);
    refused!(planned_by_release: Planned, Release);
    refused!(available_by_enable: Available, Enable);
    refused!(available_by_start_early: Available, StartEarly);
    refused!(available_by_finish: Available, Finish);
    refused!(available_by_suspend: Available, Suspend);
    refused!(available_by_resume: Available, Resume);
    refused!(available_by_release: Available, Release);
    refused!(underway_by_enable: Underway, Enable);
    refused!(underway_by_start_early: Underway, StartEarly);
    refused!(underway_by_commence: Underway, Commence);
    refused!(underway_by_complete: Underway, Complete);
    refused!(underway_by_resume: Underway, Resume);
    refused!(suspended_by_enable: Suspended, Enable);
    refused!(suspended_by_start_early: Suspended, StartEarly);
    refused!(suspended_by_commence: Suspended, Commence);
    refused!(suspended_by_complete: Suspended, Complete);
    refused!(suspended_by_finish: Suspended, Finish);
    refused!(suspended_by_suspend: Suspended, Suspend);
    refused!(completed_by_enable: Completed, Enable);
    refused!(completed_by_start_early: Completed, StartEarly);
    refused!(completed_by_commence: Completed, Commence);
    refused!(completed_by_complete: Completed, Complete);
    refused!(completed_by_finish: Completed, Finish);
    refused!(completed_by_suspend: Completed, Suspend);
    refused!(completed_by_resume: Completed, Resume);
    refused!(completed_by_release: Completed, Release);
    refused!(completed_by_cancel: Completed, Cancel);
    refused!(completed_by_abandon: Completed, Abandon);
    refused!(completed_by_fail: Completed, Fail);
    refused!(cancelled_by_enable: Cancelled, Enable);
    refused!(cancelled_by_start_early: Cancelled, StartEarly);
    refused!(cancelled_by_commence: Cancelled, Commence);
    refused!(cancelled_by_complete: Cancelled, Complete);
    refused!(cancelled_by_finish: Cancelled, Finish);
    refused!(cancelled_by_suspend: Cancelled, Suspend);
    refused!(cancelled_by_resume: Cancelled, Resume);
    refused!(cancelled_by_release: Cancelled, Release);
    refused!(cancelled_by_cancel: Cancelled, Cancel);
    refused!(cancelled_by_abandon: Cancelled, Abandon);
    refused!(cancelled_by_fail: Cancelled, Fail);
    refused!(abandoned_by_enable: Abandoned, Enable);
    refused!(abandoned_by_start_early: Abandoned, StartEarly);
    refused!(abandoned_by_commence: Abandoned, Commence);
    refused!(abandoned_by_complete: Abandoned, Complete);
    refused!(abandoned_by_finish: Abandoned, Finish);
    refused!(abandoned_by_suspend: Abandoned, Suspend);
    refused!(abandoned_by_resume: Abandoned, Resume);
    refused!(abandoned_by_release: Abandoned, Release);
    refused!(abandoned_by_cancel: Abandoned, Cancel);
    refused!(abandoned_by_abandon: Abandoned, Abandon);
    refused!(abandoned_by_fail: Abandoned, Fail);
    refused!(failed_by_enable: Failed, Enable);
    refused!(failed_by_start_early: Failed, StartEarly);
    refused!(failed_by_commence: Failed, Commence);
    refused!(failed_by_complete: Failed, Complete);
    refused!(failed_by_finish: Failed, Finish);
    refused!(failed_by_suspend: Failed, Suspend);
    refused!(failed_by_resume: Failed, Resume);
    refused!(failed_by_release: Failed, Release);
    refused!(failed_by_cancel: Failed, Cancel);
    refused!(failed_by_abandon: Failed, Abandon);
    refused!(failed_by_fail: Failed, Fail);
    refused!(entered_in_error_by_enable: EnteredInError, Enable);
    refused!(entered_in_error_by_start_early: EnteredInError, StartEarly);
    refused!(entered_in_error_by_commence: EnteredInError, Commence);
    refused!(entered_in_error_by_complete: EnteredInError, Complete);
    refused!(entered_in_error_by_finish: EnteredInError, Finish);
    refused!(entered_in_error_by_suspend: EnteredInError, Suspend);
    refused!(entered_in_error_by_resume: EnteredInError, Resume);
    refused!(entered_in_error_by_release: EnteredInError, Release);
    refused!(entered_in_error_by_cancel: EnteredInError, Cancel);
    refused!(entered_in_error_by_abandon: EnteredInError, Abandon);
    refused!(entered_in_error_by_fail: EnteredInError, Fail);
    refused!(entered_in_error_by_mark_in_error: EnteredInError, MarkInError);
}

#[test]
fn the_table_is_the_drafts_row_for_row() {
    let table: Vec<_> = TABLE
        .iter()
        .map(|r| (r.from().clone(), r.verb().clone(), r.to().clone()))
        .collect();
    assert_eq!(draft(), table);
    let pairs: BTreeSet<_> = TABLE
        .iter()
        .map(|r| (r.from().as_str(), r.verb().as_str()))
        .collect();
    assert_eq!(TABLE.len(), pairs.len(), "one row per state and verb");
    assert_eq!(
        9 * 12,
        STATES.len() * VERBS.len(),
        "the grid the cases cover"
    );
}

#[test]
fn every_row_admits_a_cause() {
    for row in &TABLE {
        assert!(every_cause().iter().any(|c| row.admits(c)), "{row:?}");
    }
}

/// Whatever the item, state, verb and cause, a move succeeds only as a row
/// that admits the cause and breaks no never-list rule, and the walk from
/// the start state takes exactly the table's edges.
#[test]
fn no_move_outside_the_table_can_happen() {
    let causes = every_cause();
    for item in [SYSTEM, PERSON, SYSTEM_EHR, Item::Group] {
        for from in &STATES {
            for verb in &VERBS {
                for cause in &causes {
                    if let Ok(to) = transition(item, from, verb, cause) {
                        let row = TABLE
                            .iter()
                            .find(|r| r.from() == from && r.verb() == verb)
                            .expect("a move succeeds only on a row");
                        assert_eq!(row.to(), &to);
                        assert!(row.admits(cause), "{from:?} {verb:?} {cause:?}");
                        assert_eq!(None, never(item, from, verb, cause));
                    }
                }
            }
        }
    }

    let mut seen = BTreeSet::from([START.as_str().to_owned()]);
    let mut walked = BTreeSet::new();
    let mut queue = VecDeque::from([START]);
    while let Some(from) = queue.pop_front() {
        for verb in &VERBS {
            for cause in &causes {
                if let Ok(to) = transition(SYSTEM, &from, verb, cause) {
                    walked.insert((
                        from.as_str().to_owned(),
                        verb.as_str().to_owned(),
                        to.as_str().to_owned(),
                    ));
                    if seen.insert(to.as_str().to_owned()) {
                        queue.push_back(to);
                    }
                }
            }
        }
    }
    let table: BTreeSet<_> = draft()
        .iter()
        .map(|(f, v, t)| {
            (
                f.as_str().to_owned(),
                v.as_str().to_owned(),
                t.as_str().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        table, walked,
        "the walk from planned takes exactly the table"
    );
    assert_eq!(
        STATES.len(),
        seen.len(),
        "every state is reachable from planned"
    );
}

#[test]
fn a_state_outside_the_set_is_refused() {
    let from = TaskState::Other("on-hold".to_owned());
    assert_eq!(
        Err(Refusal::NotAState("on-hold".to_owned())),
        transition(SYSTEM, &from, &TaskTransition::Resume, &Cause::Performer)
    );
    assert_eq!(
        Err(Refusal::NotAState("on-hold".to_owned())),
        outcome(&from)
    );
}

#[test]
fn a_verb_outside_the_set_is_refused() {
    assert_eq!(
        Err(Refusal::NotATransition("claim".to_owned())),
        transition(
            SYSTEM,
            &TaskState::Available,
            &TaskTransition::Other("claim".to_owned()),
            &Cause::Performer
        )
    );
}

#[test]
fn a_group_moves_only_by_mark_in_error() {
    for row in &TABLE {
        let got = transition(Item::Group, row.from(), row.verb(), &Cause::Performer);
        if *row.verb() == TaskTransition::MarkInError {
            assert_eq!(Ok(TaskState::EnteredInError), got);
        } else {
            assert_eq!(
                Err(Refusal::GroupMove {
                    verb: row.verb().clone()
                }),
                got
            );
        }
    }
}

#[test]
fn the_engine_never_marks_a_record_in_error() {
    for item in [SYSTEM, PERSON, Item::Group] {
        for row in TABLE
            .iter()
            .filter(|r| *r.verb() == TaskTransition::MarkInError)
        {
            for engine in engine_moves() {
                let cause = Cause::Engine(engine);
                assert_eq!(
                    Err(Refusal::Never {
                        from: row.from().clone(),
                        verb: TaskTransition::MarkInError,
                        cause: cause.clone(),
                        rule: NeverRule::MarksInError,
                    }),
                    transition(item, row.from(), row.verb(), &cause)
                );
            }
        }
    }
}

#[test]
fn the_engine_never_completes_a_task_that_commits_to_an_ehr() {
    let completions = [
        (
            TaskState::Available,
            TaskTransition::Complete,
            EngineMove::NonBlockingDispatch,
        ),
        (
            TaskState::Underway,
            TaskTransition::Finish,
            EngineMove::DecisionEnded(EvaluationStatus::Completed),
        ),
        (
            TaskState::Underway,
            TaskTransition::Finish,
            EngineMove::StartedPlanEnded(ExecutionStatus::Completed),
        ),
    ];
    for (from, verb, engine) in completions {
        assert_eq!(
            Ok(TaskState::Completed),
            transition(SYSTEM, &from, &verb, &Cause::Engine(engine.clone()))
        );
        let got = transition(SYSTEM_EHR, &from, &verb, &Cause::Engine(engine));
        assert!(
            matches!(
                got,
                Err(Refusal::Never {
                    rule: NeverRule::CompletesEhrTask,
                    ..
                })
            ),
            "{got:?}"
        );
    }
}

#[test]
fn a_completion_the_cdr_holds_completes_an_ehr_task_after_a_restore() {
    for (from, verb) in [
        (TaskState::Available, TaskTransition::Complete),
        (TaskState::Underway, TaskTransition::Finish),
    ] {
        assert_eq!(
            Ok(TaskState::Completed),
            transition(SYSTEM_EHR, &from, &verb, &Cause::Recovered)
        );
        assert_eq!(
            Ok(TaskState::Completed),
            transition(PERSON, &from, &verb, &Cause::Recovered)
        );
    }
    assert!(
        transition(
            PERSON,
            &TaskState::Available,
            &TaskTransition::Cancel,
            &Cause::Recovered
        )
        .is_err(),
        "a recovered completion only completes"
    );
}

#[test]
fn a_callback_from_the_party_that_did_the_work_completes_an_ehr_task() {
    assert_eq!(
        Ok(TaskState::Completed),
        transition(
            SYSTEM_EHR,
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Callback(CallbackOutcome::Completed)
        )
    );
}

#[test]
fn a_person_completes_their_own_ehr_task() {
    assert_eq!(
        Ok(TaskState::Completed),
        transition(
            PERSON,
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Performer
        )
    );
}

#[test]
fn the_engine_ends_a_persons_started_task_only_through_a_hold() {
    for from in [TaskState::Underway, TaskState::Suspended] {
        for verb in [
            TaskTransition::Cancel,
            TaskTransition::Abandon,
            TaskTransition::Fail,
        ] {
            assert_eq!(
                Ok(transition(SYSTEM, &from, &verb, &Cause::Performer).expect("a row")),
                transition(
                    PERSON,
                    &from,
                    &verb,
                    &Cause::Engine(EngineMove::HoldEnded(verb.clone()))
                ),
                "{from:?} {verb:?}"
            );
        }
        for (verb, engine) in [
            (TaskTransition::Cancel, EngineMove::CallbackWaitEnded),
            (
                TaskTransition::Cancel,
                EngineMove::ExecutionEnded(ExecutionStatus::Abandoned),
            ),
            (TaskTransition::Fail, EngineMove::CallFailed),
            (
                TaskTransition::Fail,
                EngineMove::DecisionEnded(EvaluationStatus::Failed),
            ),
        ] {
            let got = transition(PERSON, &from, &verb, &Cause::Engine(engine));
            assert!(
                matches!(
                    got,
                    Err(Refusal::Never {
                        rule: NeverRule::MovesStartedWork,
                        ..
                    })
                ),
                "{from:?} {got:?}"
            );
        }
    }
}

#[test]
fn an_ended_execution_cancels_its_open_tasks_and_abandons_none() {
    for status in [ExecutionStatus::Cancelled, ExecutionStatus::Abandoned] {
        let ended = Cause::Engine(EngineMove::ExecutionEnded(status));
        for from in [TaskState::Planned, TaskState::Available] {
            for item in [PERSON, SYSTEM] {
                assert_eq!(
                    Ok(TaskState::Cancelled),
                    transition(item, &from, &TaskTransition::Cancel, &ended),
                    "{from:?}"
                );
            }
        }
        for from in [TaskState::Underway, TaskState::Suspended] {
            assert_eq!(
                Ok(TaskState::Cancelled),
                transition(SYSTEM, &from, &TaskTransition::Cancel, &ended),
                "a started decision task, {from:?}"
            );
        }
        for from in &STATES {
            assert!(
                transition(SYSTEM, from, &TaskTransition::Abandon, &ended).is_err(),
                "{from:?}"
            );
        }
        assert!(!sends_cancellation(&TaskState::Underway, &ended));
    }
}

#[test]
fn only_a_cancel_or_abandon_ends_an_execution() {
    for status in statuses() {
        let admitted = transition(
            SYSTEM,
            &TaskState::Planned,
            &TaskTransition::Cancel,
            &Cause::Engine(EngineMove::ExecutionEnded(status.clone())),
        )
        .is_ok();
        assert_eq!(
            matches!(
                status,
                ExecutionStatus::Cancelled | ExecutionStatus::Abandoned
            ),
            admitted,
            "{status:?}"
        );
    }
}

#[test]
fn a_hold_ends_only_by_its_own_outcome() {
    let got = transition(
        PERSON,
        &TaskState::Underway,
        &TaskTransition::Cancel,
        &Cause::Engine(EngineMove::HoldEnded(TaskTransition::Abandon)),
    );
    assert!(matches!(got, Err(Refusal::NotAdmitted { .. })), "{got:?}");
}

#[test]
fn the_engine_ends_a_persons_unstarted_task_directly() {
    assert_eq!(
        Ok(TaskState::Abandoned),
        transition(
            PERSON,
            &TaskState::Available,
            &TaskTransition::Abandon,
            &Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon))
        )
    );
}

#[test]
fn a_confirmed_proposal_is_the_persons_act() {
    let engine = EngineMove::DecisionEnded(EvaluationStatus::Completed);
    assert_eq!(
        None,
        never(
            SYSTEM_EHR,
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Confirmed(engine)
        )
    );
}

#[test]
fn callbacks_move_a_dispatch_task_by_their_verb() {
    let cases = [
        (TaskState::Underway, CallbackOutcome::Accepted, None),
        (TaskState::Suspended, CallbackOutcome::Accepted, None),
        (TaskState::Underway, CallbackOutcome::InProgress, None),
        (
            TaskState::Suspended,
            CallbackOutcome::InProgress,
            Some((TaskTransition::Resume, TaskState::Underway)),
        ),
        (
            TaskState::Underway,
            CallbackOutcome::Suspended,
            Some((TaskTransition::Suspend, TaskState::Suspended)),
        ),
        (
            TaskState::Underway,
            CallbackOutcome::Completed,
            Some((TaskTransition::Finish, TaskState::Completed)),
        ),
        (
            TaskState::Underway,
            CallbackOutcome::Failed,
            Some((TaskTransition::Fail, TaskState::Failed)),
        ),
        (
            TaskState::Suspended,
            CallbackOutcome::Rejected,
            Some((TaskTransition::Fail, TaskState::Failed)),
        ),
    ];
    for (from, outcome, expected) in cases {
        assert_eq!(
            Ok(expected),
            callback(SYSTEM, &from, &outcome),
            "{from:?} {outcome:?}"
        );
    }
}

#[test]
fn a_callback_with_no_verb_in_the_state_is_refused() {
    for (from, outcome) in [
        (TaskState::Available, CallbackOutcome::Accepted),
        (TaskState::Completed, CallbackOutcome::Accepted),
        (
            TaskState::Underway,
            CallbackOutcome::Other("received".to_owned()),
        ),
    ] {
        assert_eq!(
            Err(Refusal::CallbackNotApplicable {
                from: from.clone(),
                outcome: outcome.clone()
            }),
            callback(SYSTEM, &from, &outcome)
        );
    }
}

#[test]
fn a_callback_on_a_terminal_task_is_refused_by_the_table() {
    assert_eq!(
        Err(Refusal::NoTransition {
            from: TaskState::Completed,
            verb: TaskTransition::Finish
        }),
        callback(SYSTEM, &TaskState::Completed, &CallbackOutcome::Completed)
    );
    assert_eq!(
        Err(Refusal::NoTransition {
            from: TaskState::Suspended,
            verb: TaskTransition::Finish
        }),
        callback(SYSTEM, &TaskState::Suspended, &CallbackOutcome::Completed)
    );
}

#[test]
fn a_terminal_state_never_moves_but_to_entered_in_error() {
    for state in [
        TaskState::Completed,
        TaskState::Cancelled,
        TaskState::Abandoned,
        TaskState::Failed,
        TaskState::EnteredInError,
    ] {
        assert!(outcome(&state).expect("a state").is_terminal());
        for verb in VERBS.iter().filter(|v| **v != TaskTransition::MarkInError) {
            for cause in every_cause() {
                assert!(transition(SYSTEM, &state, verb, &cause).is_err());
            }
        }
    }
}

#[test]
fn retry_creates_a_new_planned_execution_of_a_failed_task() {
    for state in [
        TaskState::Cancelled,
        TaskState::Abandoned,
        TaskState::Failed,
    ] {
        assert_eq!(
            Ok(TaskState::Planned),
            retry(SYSTEM, &state, Enclosing::Open)
        );
        assert_eq!(
            Ok(TaskState::Planned),
            retry(PERSON, &state, Enclosing::Open)
        );
    }
}

#[test]
fn retry_leaves_the_old_execution_in_its_state() {
    for state in [
        TaskState::Cancelled,
        TaskState::Abandoned,
        TaskState::Failed,
    ] {
        retry(SYSTEM, &state, Enclosing::Open).expect("a retry");
        for verb in VERBS.iter().filter(|v| **v != TaskTransition::MarkInError) {
            assert!(matches!(
                transition(SYSTEM, &state, verb, &Cause::Performer),
                Err(Refusal::NoTransition { .. })
            ));
        }
    }
}

#[test]
fn retry_of_an_open_completed_or_erroneous_execution_is_refused() {
    for state in [
        TaskState::Planned,
        TaskState::Available,
        TaskState::Underway,
        TaskState::Suspended,
        TaskState::Completed,
        TaskState::EnteredInError,
        TaskState::Other("x".to_owned()),
    ] {
        assert_eq!(
            Err(RetryRefusal::NotRetriable(state.clone())),
            retry(SYSTEM, &state, Enclosing::Open)
        );
    }
}

#[test]
fn retry_in_an_ended_group_is_refused() {
    assert_eq!(
        Err(RetryRefusal::EnclosingEnded),
        retry(SYSTEM, &TaskState::Failed, Enclosing::Ended)
    );
}

#[test]
fn retry_of_a_group_execution_is_refused() {
    assert_eq!(
        Err(RetryRefusal::NotATask),
        retry(Item::Group, &TaskState::Failed, Enclosing::Open)
    );
}

#[test]
fn entered_in_error_keeps_the_record_and_counts_as_no_outcome() {
    assert_eq!(Ok(Outcome::Uncounted), outcome(&TaskState::EnteredInError));
    for verb in &VERBS {
        for cause in every_cause() {
            assert!(matches!(
                transition(SYSTEM, &TaskState::EnteredInError, verb, &cause),
                Err(Refusal::NoTransition { .. })
            ));
        }
    }
}

#[test]
fn entered_in_error_replaces_a_required_item_in_an_open_group() {
    assert_eq!(
        Some(TaskState::Planned),
        after_entered_in_error(Necessity::Required, Enclosing::Open)
    );
    assert_eq!(
        None,
        after_entered_in_error(Necessity::Optional, Enclosing::Open)
    );
    assert_eq!(
        None,
        after_entered_in_error(Necessity::Required, Enclosing::Ended)
    );
    assert_eq!(
        None,
        after_entered_in_error(Necessity::Optional, Enclosing::Ended)
    );
}

#[test]
fn each_state_counts_for_the_group_as_the_draft_says() {
    let expected = [
        Outcome::Open,
        Outcome::Open,
        Outcome::Open,
        Outcome::Open,
        Outcome::Success,
        Outcome::Success,
        Outcome::Failure,
        Outcome::Failure,
        Outcome::Uncounted,
    ];
    for (state, want) in STATES.iter().zip(expected) {
        assert_eq!(Ok(want), outcome(state), "{state:?}");
    }
}

#[test]
fn a_timeout_ends_a_dispatch_waiting_for_its_callback_at_once_by_its_outcome() {
    for from in [TaskState::Underway, TaskState::Suspended] {
        for (verb, timeout, to) in [
            (
                TaskTransition::Abandon,
                TimeoutOutcome::Abandon,
                TaskState::Abandoned,
            ),
            (
                TaskTransition::Fail,
                TimeoutOutcome::Fail,
                TaskState::Failed,
            ),
        ] {
            let cause = Cause::Engine(EngineMove::Timeout(timeout));
            assert_eq!(Ok(to), transition(SYSTEM, &from, &verb, &cause), "{from:?}");
            assert!(sends_cancellation(&from, &cause), "{from:?}");
        }
    }
}

#[test]
fn a_timeout_ends_only_by_its_own_outcome() {
    let got = transition(
        SYSTEM,
        &TaskState::Underway,
        &TaskTransition::Fail,
        &Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon)),
    );
    assert!(matches!(got, Err(Refusal::NotAdmitted { .. })), "{got:?}");
    let notify = Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Notify));
    for verb in &VERBS {
        assert!(
            transition(SYSTEM, &TaskState::Underway, verb, &notify).is_err(),
            "{verb:?}"
        );
    }
}

#[test]
fn a_timeout_ends_a_persons_started_task_only_through_a_hold() {
    for from in [TaskState::Underway, TaskState::Suspended] {
        let got = transition(
            PERSON,
            &from,
            &TaskTransition::Abandon,
            &Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon)),
        );
        assert!(
            matches!(
                got,
                Err(Refusal::Never {
                    rule: NeverRule::MovesStartedWork,
                    ..
                })
            ),
            "{from:?} {got:?}"
        );
    }
}

#[test]
fn only_an_engine_end_of_a_started_dispatch_sends_a_cancellation() {
    let wait = Cause::Engine(EngineMove::CallbackWaitEnded);
    assert!(sends_cancellation(&TaskState::Underway, &wait));
    assert!(sends_cancellation(&TaskState::Suspended, &wait));
    let timeout = Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon));
    assert!(!sends_cancellation(&TaskState::Available, &timeout));
    assert!(!sends_cancellation(&TaskState::Planned, &timeout));
    for cause in [
        Cause::Performer,
        Cause::Callback(CallbackOutcome::Failed),
        Cause::Engine(EngineMove::HoldEnded(TaskTransition::Cancel)),
        Cause::Engine(EngineMove::CallFailed),
        Cause::Confirmed(EngineMove::CallbackWaitEnded),
    ] {
        assert!(
            !sends_cancellation(&TaskState::Underway, &cause),
            "{cause:?}"
        );
    }
}

#[test]
fn a_started_plan_moves_its_task_by_its_terminal_status() {
    for (status, verb, to) in [
        (
            ExecutionStatus::Completed,
            TaskTransition::Finish,
            TaskState::Completed,
        ),
        (
            ExecutionStatus::Cancelled,
            TaskTransition::Cancel,
            TaskState::Cancelled,
        ),
        (
            ExecutionStatus::Abandoned,
            TaskTransition::Abandon,
            TaskState::Abandoned,
        ),
        (
            ExecutionStatus::Failed,
            TaskTransition::Fail,
            TaskState::Failed,
        ),
    ] {
        let cause = Cause::Engine(EngineMove::StartedPlanEnded(status));
        assert_eq!(
            Ok(to),
            transition(SYSTEM, &TaskState::Underway, &verb, &cause)
        );
    }
}
