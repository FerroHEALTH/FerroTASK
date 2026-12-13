// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One case per row of the draft's transition table, each against its "caused by" column.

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
