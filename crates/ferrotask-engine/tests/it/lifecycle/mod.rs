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

mod callbacks;
mod engine_ends;
mod refusals;
mod retry;
mod rows;
mod table;
mod timeouts;
