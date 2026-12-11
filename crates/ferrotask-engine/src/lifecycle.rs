// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task lifecycle of the PROC 2.0.0 draft as one closed transition table.
//!
//! [`TABLE`] holds every row of the draft's "Task lifecycle, Transitions"
//! table, with `mark_in_error` written out once per state it leaves. The
//! table is closed: [`transition`] admits a move only as a row of it, only
//! for a [`Cause`] the row's "caused by" column names, and only when the
//! never-list of "Engine moves, confirmation and the never-list" allows it.
//! Every other move returns a typed [`Refusal`].
//!
//! Beside the table: [`callback`] reads a `CALLBACK_OUTCOME` onto it,
//! [`sends_cancellation`] says when a move ends a dispatch at once,
//! [`retry`] is the rule of "Retry", [`after_entered_in_error`] the rule of
//! "Entered in error", and [`outcome`] classifies a state for the enclosing
//! group. Claiming and assigning are allocation and stay out of the table.
//!
//! The states and verbs are the generated `TASK_STATE` and
//! `TASK_TRANSITION` of `openehr_proc::draft::proc_2_0`.

use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

/// The state a new task execution is created in, a retry's included.
pub const START: TaskState = TaskState::Planned;

/// The nine `TASK_STATE` values, in the draft's order.
pub static STATES: [TaskState; 9] = [
    TaskState::Planned,
    TaskState::Available,
    TaskState::Underway,
    TaskState::Suspended,
    TaskState::Completed,
    TaskState::Cancelled,
    TaskState::Abandoned,
    TaskState::Failed,
    TaskState::EnteredInError,
];

/// The twelve `TASK_TRANSITION` verbs, in the draft's order.
pub static VERBS: [TaskTransition; 12] = [
    TaskTransition::Enable,
    TaskTransition::StartEarly,
    TaskTransition::Commence,
    TaskTransition::Complete,
    TaskTransition::Finish,
    TaskTransition::Suspend,
    TaskTransition::Resume,
    TaskTransition::Release,
    TaskTransition::Cancel,
    TaskTransition::Abandon,
    TaskTransition::Fail,
    TaskTransition::MarkInError,
];

/// One row of the transition table: a verb that moves one state to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    from: TaskState,
    verb: TaskTransition,
    to: TaskState,
}

impl Row {
    const fn new(from: TaskState, verb: TaskTransition, to: TaskState) -> Self {
        Self { from, verb, to }
    }

    /// Returns the state the row leaves.
    #[must_use]
    pub fn from(&self) -> &TaskState {
        &self.from
    }

    /// Returns the row's verb.
    #[must_use]
    pub fn verb(&self) -> &TaskTransition {
        &self.verb
    }

    /// Returns the state the row enters.
    #[must_use]
    pub fn to(&self) -> &TaskState {
        &self.to
    }

    /// Returns whether the row's "caused by" column names `cause`.
    #[must_use]
    pub fn admits(&self, cause: &Cause) -> bool {
        admits(&self.from, &self.verb, cause)
    }
}

/// Every transition of the draft's table, in its order, and no other.
pub static TABLE: [Row; 29] = [
    Row::new(
        TaskState::Planned,
        TaskTransition::Enable,
        TaskState::Available,
    ),
    Row::new(
        TaskState::Planned,
        TaskTransition::StartEarly,
        TaskState::Available,
    ),
    Row::new(
        TaskState::Planned,
        TaskTransition::Cancel,
        TaskState::Cancelled,
    ),
    Row::new(
        TaskState::Planned,
        TaskTransition::Abandon,
        TaskState::Abandoned,
    ),
    Row::new(TaskState::Planned, TaskTransition::Fail, TaskState::Failed),
    Row::new(
        TaskState::Available,
        TaskTransition::Commence,
        TaskState::Underway,
    ),
    Row::new(
        TaskState::Available,
        TaskTransition::Complete,
        TaskState::Completed,
    ),
    Row::new(
        TaskState::Available,
        TaskTransition::Cancel,
        TaskState::Cancelled,
    ),
    Row::new(
        TaskState::Available,
        TaskTransition::Abandon,
        TaskState::Abandoned,
    ),
    Row::new(
        TaskState::Available,
        TaskTransition::Fail,
        TaskState::Failed,
    ),
    Row::new(
        TaskState::Underway,
        TaskTransition::Finish,
        TaskState::Completed,
    ),
    Row::new(
        TaskState::Underway,
        TaskTransition::Suspend,
        TaskState::Suspended,
    ),
    Row::new(
        TaskState::Underway,
        TaskTransition::Release,
        TaskState::Available,
    ),
    Row::new(
        TaskState::Underway,
        TaskTransition::Cancel,
        TaskState::Cancelled,
    ),
    Row::new(
        TaskState::Underway,
        TaskTransition::Abandon,
        TaskState::Abandoned,
    ),
    Row::new(TaskState::Underway, TaskTransition::Fail, TaskState::Failed),
    Row::new(
        TaskState::Suspended,
        TaskTransition::Resume,
        TaskState::Underway,
    ),
    Row::new(
        TaskState::Suspended,
        TaskTransition::Release,
        TaskState::Available,
    ),
    Row::new(
        TaskState::Suspended,
        TaskTransition::Cancel,
        TaskState::Cancelled,
    ),
    Row::new(
        TaskState::Suspended,
        TaskTransition::Abandon,
        TaskState::Abandoned,
    ),
    Row::new(
        TaskState::Suspended,
        TaskTransition::Fail,
        TaskState::Failed,
    ),
    Row::new(
        TaskState::Planned,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Available,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Underway,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Suspended,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Completed,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Cancelled,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Abandoned,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
    Row::new(
        TaskState::Failed,
        TaskTransition::MarkInError,
        TaskState::EnteredInError,
    ),
];

/// Who or what causes a move, as the table's "caused by" column names it.
///
/// Whether a performer holds the right a row asks for (to reassign, to
/// correct records) and whether a definition's `start.override` allows a
/// `start_early` are checked by the caller before it asks the table.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cause {
    /// A person's own operation on the task, `suspend_execution` and
    /// `resume_execution` included, and the settlement of a `data_absent`
    /// proposal.
    Performer,
    /// A callback from the target of a dispatch task.
    Callback(CallbackOutcome),
    /// A move the engine makes by itself.
    Engine(EngineMove),
    /// An engine move a person confirmed through a `PROPOSAL`: that person's
    /// act, admitted where the engine move is, outside the never-list.
    Confirmed(EngineMove),
    /// A completion the CDR holds and a restore lost: a composition whose
    /// `workflow_id` names the task was committed in the lost window, so the
    /// task is recorded as done with that version and offered to no one
    /// (`docs/architecture.md` section 25.1, step 4). It records the act of
    /// the party who committed it, never an engine move, so the never-list
    /// does not apply; FerroTASK's own design.
    Recovered,
}

/// The engine's own reasons for a move, one per case the table names.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EngineMove {
    /// The item's start conditions hold ("Availability").
    Availability,
    /// An exit with this outcome.
    Exit(ExitOutcome),
    /// A join that completed without the task.
    JoinCompleted,
    /// The end of the task's enclosing scope.
    ScopeEnded,
    /// A timeout with this outcome; on a started task, only a dispatch task
    /// that waits for a callback, which it ends at once.
    Timeout(TimeoutOutcome),
    /// The dispatch of a blocking dispatch task.
    BlockingDispatch,
    /// The start of a decision task.
    DecisionStart,
    /// The start of a sub-plan task.
    SubPlanStart,
    /// The dispatch of a non-blocking dispatch task, which records only that
    /// the work was sent.
    NonBlockingDispatch,
    /// A dispatch or call that cannot be made.
    NotMade,
    /// A call that failed.
    CallFailed,
    /// The end of a decision task's evaluation with this status.
    DecisionEnded(EvaluationStatus),
    /// The end of the plan execution a sub-plan or hand-off task started,
    /// with this status.
    StartedPlanEnded(ExecutionStatus),
    /// The end of a `HOLD` whose `outcome` is this verb, by acknowledgement
    /// or expiry ("Interruption of underway work").
    HoldEnded(TaskTransition),
    /// The end, at once, of a dispatch task that waits for a callback.
    CallbackWaitEnded,
    /// A patient focus whose EHR the CDR does not resolve, which fails the
    /// execution it creates ("Group subjects").
    FocusUnresolved,
    /// A parallel repeat reached with fewer instances than its `join_count`,
    /// which fails the repeat's own execution (`REPEAT_SPEC`).
    JoinUnreachable,
    /// The end of the task's execution by `cancel_execution`,
    /// `abandon_execution` or `replace_execution`, with the status it took
    /// ("Ending an execution"): it cancels a task nobody started and a
    /// started decision task. A started sub-plan task ends through
    /// [`EngineMove::StartedPlanEnded`] and a callback wait through
    /// [`EngineMove::CallbackWaitEnded`], which alone sends the target a
    /// cancellation.
    ExecutionEnded(ExecutionStatus),
}

/// The item execution a move applies to, with the facts the never-list reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// A task execution.
    Task(Task),
    /// A group execution, which takes its state from the aggregate rules and
    /// moves by `mark_in_error` only.
    Group,
}

/// The facts of a task execution the never-list reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Task {
    /// Who does the work.
    pub worked_by: WorkedBy,
    /// Whether the task commits to an EHR (`TASK.commits_to_ehr ()`).
    pub commits: Commits,
}

/// Who does a task's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkedBy {
    /// A person.
    Person,
    /// A system: a dispatch target, a decision, a started plan.
    System,
}

/// Whether a task commits to an EHR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commits {
    /// `commits_to_ehr ()` is true.
    ToEhr,
    /// `commits_to_ehr ()` is false.
    NotToEhr,
}

/// A rule of the never-list that refuses an engine move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NeverRule {
    /// Rule 1: the engine moves a task that commits to an EHR to `completed`.
    CompletesEhrTask,
    /// Rule 3: the engine moves a record to `entered_in_error`.
    MarksInError,
    /// Rule 5: the engine moves a person's `underway` or `suspended` task
    /// other than by the end of a `HOLD`.
    MovesStartedWork,
}

impl std::fmt::Display for NeverRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::CompletesEhrTask => "the engine never completes a task that commits to an EHR",
            Self::MarksInError => "the engine never moves a record to entered_in_error",
            Self::MovesStartedWork => {
                "the engine moves a person's started task only through a hold"
            }
        })
    }
}

/// A move the table refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The state is outside the `TASK_STATE` set.
    #[error("{0:?} is not a TASK_STATE")]
    NotAState(String),
    /// The verb is outside the `TASK_TRANSITION` set.
    #[error("{0:?} is not a TASK_TRANSITION")]
    NotATransition(String),
    /// No row of the table leaves `from` by `verb`.
    #[error("no transition {} from {}", .verb.as_str(), .from.as_str())]
    NoTransition {
        /// The state.
        from: TaskState,
        /// The verb.
        verb: TaskTransition,
    },
    /// A group execution moves by `mark_in_error` only.
    #[error("a group execution does not move by {}", .verb.as_str())]
    GroupMove {
        /// The verb.
        verb: TaskTransition,
    },
    /// The never-list forbids the engine move.
    #[error("{} from {} by {cause:?}: {rule}", .verb.as_str(), .from.as_str())]
    Never {
        /// The state.
        from: TaskState,
        /// The verb.
        verb: TaskTransition,
        /// The engine's cause.
        cause: Cause,
        /// The rule.
        rule: NeverRule,
    },
    /// The row exists and its "caused by" column does not name the cause.
    #[error("{cause:?} does not cause {} from {}", .verb.as_str(), .from.as_str())]
    NotAdmitted {
        /// The state.
        from: TaskState,
        /// The verb.
        verb: TaskTransition,
        /// The cause.
        cause: Cause,
    },
    /// A callback reporting this outcome does not apply to a task in `from`.
    #[error("a callback reporting {} does not apply in {}", .outcome.as_str(), .from.as_str())]
    CallbackNotApplicable {
        /// The state.
        from: TaskState,
        /// The callback's outcome.
        outcome: CallbackOutcome,
    },
}

/// Checks one move against the table and returns the state it enters.
///
/// The checks run in this order: the state and verb are in their sets, a
/// row leaves `from` by `verb`, a group moves only by `mark_in_error`, an
/// engine move keeps the never-list, and the row admits `cause`.
///
/// # Errors
///
/// Returns the [`Refusal`] of the first check that fails.
pub fn transition(
    item: Item,
    from: &TaskState,
    verb: &TaskTransition,
    cause: &Cause,
) -> Result<TaskState, Refusal> {
    if let TaskState::Other(state) = from {
        return Err(Refusal::NotAState(state.clone()));
    }
    if let TaskTransition::Other(verb) = verb {
        return Err(Refusal::NotATransition(verb.clone()));
    }
    let row = TABLE
        .iter()
        .find(|row| row.from == *from && row.verb == *verb)
        .ok_or_else(|| Refusal::NoTransition {
            from: from.clone(),
            verb: verb.clone(),
        })?;
    if item == Item::Group && *verb != TaskTransition::MarkInError {
        return Err(Refusal::GroupMove { verb: verb.clone() });
    }
    if let Some(rule) = never(item, from, verb, cause) {
        return Err(Refusal::Never {
            from: from.clone(),
            verb: verb.clone(),
            cause: cause.clone(),
            rule,
        });
    }
    if !row.admits(cause) {
        return Err(Refusal::NotAdmitted {
            from: from.clone(),
            verb: verb.clone(),
            cause: cause.clone(),
        });
    }
    Ok(row.to.clone())
}

/// Returns the never-list rule an engine move breaks, if any.
///
/// Only [`Cause::Engine`] is held to the list; a person's act, a confirmed
/// proposal included, and a callback from the party that did the work are
/// not engine moves.
#[must_use]
pub fn never(
    item: Item,
    from: &TaskState,
    verb: &TaskTransition,
    cause: &Cause,
) -> Option<NeverRule> {
    let Cause::Engine(engine) = cause else {
        return None;
    };
    if *verb == TaskTransition::MarkInError {
        return Some(NeverRule::MarksInError);
    }
    let Item::Task(task) = item else {
        return None;
    };
    let completes = matches!(verb, TaskTransition::Complete | TaskTransition::Finish);
    if completes && task.commits == Commits::ToEhr {
        return Some(NeverRule::CompletesEhrTask);
    }
    let started = matches!(from, TaskState::Underway | TaskState::Suspended);
    let held = matches!(engine, EngineMove::HoldEnded(_));
    if started && task.worked_by == WorkedBy::Person && !held {
        return Some(NeverRule::MovesStartedWork);
    }
    None
}

/// Returns whether the "caused by" column of the row `from`, `verb` names
/// `cause`; false for a pair with no row.
fn admits(from: &TaskState, verb: &TaskTransition, cause: &Cause) -> bool {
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

/// Applies a dispatch target's callback to a task in `from`.
///
/// Returns `None` for the outcomes that change no state: `accepted` on a
/// started task and `in_progress` on an `underway` one. Every other outcome
/// is its verb, checked by [`transition`] with [`Cause::Callback`].
///
/// # Errors
///
/// Returns [`Refusal::CallbackNotApplicable`] for an outcome with no verb in
/// `from`, and the refusal of [`transition`] for the verb it names.
pub fn callback(
    item: Item,
    from: &TaskState,
    outcome: &CallbackOutcome,
) -> Result<Option<(TaskTransition, TaskState)>, Refusal> {
    let started = matches!(from, TaskState::Underway | TaskState::Suspended);
    let verb = match outcome {
        CallbackOutcome::Accepted if started => return Ok(None),
        CallbackOutcome::InProgress if *from == TaskState::Underway => return Ok(None),
        CallbackOutcome::InProgress => TaskTransition::Resume,
        CallbackOutcome::Suspended => TaskTransition::Suspend,
        CallbackOutcome::Completed => TaskTransition::Finish,
        CallbackOutcome::Failed | CallbackOutcome::Rejected => TaskTransition::Fail,
        CallbackOutcome::Accepted | CallbackOutcome::Other(_) => {
            return Err(Refusal::CallbackNotApplicable {
                from: from.clone(),
                outcome: outcome.clone(),
            });
        }
    };
    let to = transition(item, from, &verb, &Cause::Callback(outcome.clone()))?;
    Ok(Some((verb, to)))
}

/// Returns whether a move from `from` by `cause` ends a dispatch at once,
/// so the engine sends its target a cancellation through the dispatch
/// channel ("Interruption of underway work", `TIMEOUT_SPEC`).
///
/// True for an engine move that ends a started task without a hold: the
/// end of a callback wait and a timeout.
#[must_use]
pub fn sends_cancellation(from: &TaskState, cause: &Cause) -> bool {
    let started = matches!(from, TaskState::Underway | TaskState::Suspended);
    started
        && matches!(
            cause,
            Cause::Engine(EngineMove::CallbackWaitEnded | EngineMove::Timeout(_))
        )
}

/// What a state counts as for the enclosing group ("Task lifecycle, States").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Not terminal: `planned`, `available`, `underway`, `suspended`.
    Open,
    /// `completed` or `cancelled`.
    Success,
    /// `abandoned` or `failed`.
    Failure,
    /// `entered_in_error`: the execution counts as if it did not exist.
    Uncounted,
}

impl Outcome {
    /// Returns whether the state is terminal.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        self != Self::Open
    }
}

/// Returns what `state` counts as for the enclosing group.
///
/// # Errors
///
/// Returns [`Refusal::NotAState`] for a state outside the `TASK_STATE` set.
pub fn outcome(state: &TaskState) -> Result<Outcome, Refusal> {
    match state {
        TaskState::Planned | TaskState::Available | TaskState::Underway | TaskState::Suspended => {
            Ok(Outcome::Open)
        }
        TaskState::Completed | TaskState::Cancelled => Ok(Outcome::Success),
        TaskState::Abandoned | TaskState::Failed => Ok(Outcome::Failure),
        TaskState::EnteredInError => Ok(Outcome::Uncounted),
        TaskState::Other(state) => Err(Refusal::NotAState(state.clone())),
    }
}

/// Whether the group execution that encloses an item is still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enclosing {
    /// The enclosing group execution is not terminal.
    Open,
    /// The enclosing group execution has ended.
    Ended,
}

/// Whether a plan item is required (`PLAN_ITEM.required`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Necessity {
    /// The item is required.
    Required,
    /// The item is not required.
    Optional,
}

/// A retry the "Retry" rule refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RetryRefusal {
    /// Only a task execution is retried.
    #[error("only a task execution is retried")]
    NotATask,
    /// Only a `cancelled`, `abandoned` or `failed` task execution is retried.
    #[error("a task execution in {} is not retried", .0.as_str())]
    NotRetriable(TaskState),
    /// The enclosing group execution has ended.
    #[error("the enclosing group execution has ended")]
    EnclosingEnded,
}

/// Returns the state of the new task execution a retry creates.
///
/// The old execution keeps its terminal state; the caller creates the new
/// one with the next execution number and `retry_of` naming the old one,
/// in the same group execution.
///
/// # Errors
///
/// Returns a [`RetryRefusal`] for a group, a state other than `cancelled`,
/// `abandoned` or `failed`, or an enclosing group execution that has ended.
pub fn retry(
    item: Item,
    state: &TaskState,
    enclosing: Enclosing,
) -> Result<TaskState, RetryRefusal> {
    if item == Item::Group {
        return Err(RetryRefusal::NotATask);
    }
    if !matches!(
        state,
        TaskState::Cancelled | TaskState::Abandoned | TaskState::Failed
    ) {
        return Err(RetryRefusal::NotRetriable(state.clone()));
    }
    if enclosing == Enclosing::Ended {
        return Err(RetryRefusal::EnclosingEnded);
    }
    Ok(START)
}

/// Returns the state of the new execution the engine creates for an item
/// execution marked `entered_in_error`, or `None` when it creates none.
///
/// The marked record keeps its state and history; a new execution exists
/// only for a required item whose enclosing group execution is open.
#[must_use]
pub fn after_entered_in_error(required: Necessity, enclosing: Enclosing) -> Option<TaskState> {
    (required == Necessity::Required && enclosing == Enclosing::Open).then_some(START)
}
