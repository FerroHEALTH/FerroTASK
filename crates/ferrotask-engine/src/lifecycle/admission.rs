// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether a row of the transition table admits a verb from a state for its
//! cause: an actor's, a callback's or the engine's (PROC 2.0.0 draft, "Task
//! lifecycle, Transitions").

use super::{Cause, EngineMove, TABLE};
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

/// Returns whether the "caused by" column of the row `from`, `verb` names
/// `cause`; false for a pair with no row.
pub(super) fn admits(from: &TaskState, verb: &TaskTransition, cause: &Cause) -> bool {
    let row = TABLE
        .iter()
        .any(|row| row.from == *from && row.verb == *verb);
    row && match cause {
        Cause::Performer => !matches!(
            (from, verb),
            (_, TaskTransition::Enable)
                | (
                    TaskState::Planned | TaskState::Available,
                    TaskTransition::Fail
                )
        ),
        Cause::Callback(outcome) => callback_admits(from, verb, outcome),
        Cause::Engine(engine) | Cause::Confirmed(engine) => engine_admits(from, verb, engine),
        Cause::Recovered => matches!(
            (from, verb),
            (TaskState::Available, TaskTransition::Complete)
                | (TaskState::Underway, TaskTransition::Finish)
        ),
    }
}

fn callback_admits(from: &TaskState, verb: &TaskTransition, outcome: &CallbackOutcome) -> bool {
    matches!(
        (from, verb, outcome),
        (
            TaskState::Underway,
            TaskTransition::Finish,
            CallbackOutcome::Completed
        ) | (
            TaskState::Underway,
            TaskTransition::Suspend,
            CallbackOutcome::Suspended
        ) | (
            TaskState::Suspended,
            TaskTransition::Resume,
            CallbackOutcome::InProgress
        ) | (
            TaskState::Underway | TaskState::Suspended,
            TaskTransition::Fail,
            CallbackOutcome::Failed | CallbackOutcome::Rejected
        )
    )
}

fn engine_admits(from: &TaskState, verb: &TaskTransition, engine: &EngineMove) -> bool {
    let unstarted = matches!(from, TaskState::Planned | TaskState::Available);
    let started = matches!(from, TaskState::Underway | TaskState::Suspended);
    match (verb, engine) {
        // NOTE: PROC 2.0.0 draft, "Task lifecycle, Transitions" and TIMEOUT_SPEC: a timeout ends
        // an open task by its outcome, a person's started one only through a hold (the never-list).
        (TaskTransition::Enable, EngineMove::Availability)
        | (TaskTransition::Abandon, EngineMove::Timeout(TimeoutOutcome::Abandon))
        | (TaskTransition::Fail, EngineMove::Timeout(TimeoutOutcome::Fail))
        | (
            TaskTransition::Commence,
            EngineMove::BlockingDispatch | EngineMove::DecisionStart | EngineMove::SubPlanStart,
        )
        | (TaskTransition::Complete, EngineMove::NonBlockingDispatch)
        | (
            TaskTransition::Finish,
            EngineMove::DecisionEnded(
                EvaluationStatus::Completed | EvaluationStatus::NotApplicable,
            )
            | EngineMove::StartedPlanEnded(ExecutionStatus::Completed),
        ) => true,
        // NOTE: PROC 2.0.0 draft, EXIT_SPEC: an exit cancels the work nobody started for outcome
        // cancelled or completed, and abandons it for outcome abandoned.
        (
            TaskTransition::Cancel,
            EngineMove::Exit(ExitOutcome::Cancelled | ExitOutcome::Completed)
            | EngineMove::JoinCompleted
            | EngineMove::ScopeEnded,
        )
        | (TaskTransition::Abandon, EngineMove::Exit(ExitOutcome::Abandoned)) => unstarted,
        (TaskTransition::Fail, EngineMove::NotMade) => *from == TaskState::Available,
        // NOTE: PROC 2.0.0 draft, "Group subjects" and REPEAT_SPEC: an unresolved patient focus
        // or an unreachable join fails the execution it creates, which is still planned.
        (TaskTransition::Fail, EngineMove::FocusUnresolved | EngineMove::JoinUnreachable) => {
            *from == TaskState::Planned
        }
        // NOTE: PROC 2.0.0 draft, "Ending an execution": an ended execution cancels its open tasks
        // under every operation, a person's started one only through a hold (the never-list).
        (
            TaskTransition::Cancel,
            EngineMove::ExecutionEnded(ExecutionStatus::Cancelled | ExecutionStatus::Abandoned),
        ) => unstarted || started,
        // NOTE: PROC 2.0.0 draft, "Plan status and the task state of the sub-plan or hand-off
        // that started it": a started plan's terminal status moves its task by the same name.
        (
            TaskTransition::Cancel,
            EngineMove::StartedPlanEnded(ExecutionStatus::Cancelled)
            | EngineMove::CallbackWaitEnded,
        )
        | (TaskTransition::Abandon, EngineMove::StartedPlanEnded(ExecutionStatus::Abandoned))
        | (
            TaskTransition::Fail,
            EngineMove::StartedPlanEnded(ExecutionStatus::Failed)
            | EngineMove::CallFailed
            | EngineMove::DecisionEnded(EvaluationStatus::Failed | EvaluationStatus::DataRequired),
        ) => started,
        (
            TaskTransition::Cancel | TaskTransition::Abandon | TaskTransition::Fail,
            EngineMove::HoldEnded(outcome),
        ) => started && outcome == verb,
        _ => false,
    }
}
