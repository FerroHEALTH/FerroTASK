// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task lifecycle as one closed transition table (`docs/architecture.md`
//! section 7.3).
//!
//! [`TABLE`] holds the sixteen transitions of TP Figure 13, which patched
//! §6.2.3 (#105) lists with "no other transition between lifecycle states
//! exists". Each row names who may cause it: a performer, a callback from a
//! dispatch's target, or one of the engine's own moves of patched §4.6.3
//! (#113). [`transition`] checks every move against the table and the
//! never-list of owner decision 9 and returns a typed [`Refusal`] for any
//! other. [`timeout`] applies the by-state timeout rule of section 7.5,
//! [`callback`] the §6.9.5.1 mapping of a callback status onto the table,
//! and the `check_*` functions are the load-time checks of the next states
//! an artefact names. A task starts in [`START`]; the `Initial` of the
//! §7.3 aggregate algorithms is no lifecycle state (#99), so
//! [`aggregate_state`] and [`or_join_state`] return it as
//! [`Aggregate::Initial`].

use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle;
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::{
    Abandoned, Available, Cancelled, Completed, Planned, Suspended, Underway,
};

/// The state a task enters at materialisation (patched §6.2.3.2, #99).
pub const START: TaskLifecycle = Planned;

/// The seven `TASK_LIFECYCLE` states (§6.2.3.1), in their wire order.
pub const STATES: [TaskLifecycle; 7] = [
    Planned, Available, Cancelled, Abandoned, Underway, Suspended, Completed,
];

/// Returns whether `state` is terminal: completed and cancelled are
/// success, abandoned is failure (§4.6.3).
#[must_use]
pub fn is_terminal(state: TaskLifecycle) -> bool {
    matches!(state, Completed | Cancelled | Abandoned)
}

/// A transition verb: Figure 13's names, which are the API's verbs
/// (section 11.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Verb {
    /// planned to available, when availability holds.
    Enable,
    /// planned to available by a performer over a failed or unknown
    /// precondition or an unexited wait.
    Override,
    /// planned, available or underway to cancelled.
    NotNeeded,
    /// planned to abandoned.
    CantDo,
    /// available to underway.
    Commenced,
    /// available to completed.
    Done,
    /// available, underway or suspended to abandoned.
    CantComplete,
    /// underway to suspended.
    Suspend,
    /// suspended to underway.
    Resume,
    /// underway to completed.
    Finished,
    /// cancelled to available, through a resume.
    Retry,
    /// completed to available, through a resume.
    Redo,
}

impl Verb {
    /// Every verb, in Figure 13's order.
    pub const ALL: [Self; 12] = [
        Self::Enable,
        Self::Override,
        Self::NotNeeded,
        Self::CantDo,
        Self::Commenced,
        Self::Done,
        Self::CantComplete,
        Self::Suspend,
        Self::Resume,
        Self::Finished,
        Self::Retry,
        Self::Redo,
    ];

    /// The verb's name as Figure 13 and the API spell it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Override => "override",
            Self::NotNeeded => "not_needed",
            Self::CantDo => "cant_do",
            Self::Commenced => "commenced",
            Self::Done => "done",
            Self::CantComplete => "cant_complete",
            Self::Suspend => "suspend",
            Self::Resume => "resume",
            Self::Finished => "finished",
            Self::Retry => "retry",
            Self::Redo => "redo",
        }
    }
}

impl std::fmt::Display for Verb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What fired an event-driven handler, in the never-list's terms
/// (section 7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Trigger {
    /// A performer's own action or a `MANUAL_NOTIFICATION` from a performer.
    Human,
    /// A timer, a calendar or a timeline event.
    Time,
    /// A `STATE_TRIGGER` or an `EVENT_VARIABLE` reading a CDR-populated
    /// variable.
    PatientData,
    /// Any other non-human input: a `SYSTEM_NOTIFICATION`, a transition the
    /// engine makes, a state trigger on workflow facts.
    System,
}

impl Trigger {
    /// Every trigger.
    pub const ALL: [Self; 4] = [Self::Human, Self::Time, Self::PatientData, Self::System];
}

/// The timeout that fires a move (sections 7.3 and 7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum TimeoutSource {
    /// A task's own `TASK_WAIT` timeout (§6.9.4.1).
    TaskWait,
    /// A group's own `TASK_WAIT` timeout, on the first task not yet
    /// terminal of each of its branches.
    GroupWait,
    /// A choice group's own `timeout` (§7.1.3).
    ChoiceGroup,
    /// The timeout of a blocking dispatchable task's `CALLBACK_WAIT`
    /// (§6.9.5.1).
    Callback,
    /// The work plan's global timeout (section 7.5).
    Global,
}

impl TimeoutSource {
    /// Every timeout source.
    pub const ALL: [Self; 5] = [
        Self::TaskWait,
        Self::GroupWait,
        Self::ChoiceGroup,
        Self::Callback,
        Self::Global,
    ];
}

/// A step a resume takes (§7.2.4, section 7.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ResumeStep {
    /// `not_needed` on a task nobody commenced that the resume passes or
    /// departs.
    CancelUncommenced,
    /// `not_needed` on a commenced task the resume passes or departs.
    CancelCommenced,
    /// `retry` at a resume location or on its re-run.
    Retry,
    /// `redo` at a resume location or on its re-run.
    Redo,
}

impl ResumeStep {
    /// Every resume step.
    pub const ALL: [Self; 4] = [
        Self::CancelUncommenced,
        Self::CancelCommenced,
        Self::Retry,
        Self::Redo,
    ];
}

/// Who or what causes a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Cause {
    /// A performer's own transition (§4.6.3).
    Performer,
    /// A callback from a dispatch's target, input from the remote
    /// performer (§6.9.5.1).
    Callback,
    /// The engine's `enable` when §6.2.3.2's availability holds.
    Availability,
    /// A `TASK_WAIT.next_state` taken on exiting the wait (§6.9.4.3).
    TaskWaitNextState(Trigger),
    /// The engine's `done` on a `wait = False` dispatch, recording only the
    /// dispatch (§6.9.5).
    UnwaitedDispatch,
    /// The engine's `commenced` on an automatic `wait = True` dispatch
    /// (§6.9.5).
    AutomaticDispatch,
    /// A timeout (§6.9.4.1, §6.9.5.1, section 7.5).
    Timeout(TimeoutSource),
    /// A `REMINDER` or other `TIMER_WAIT` handler's next state (§6.9.3.2,
    /// §6.9.4.2).
    TimerHandler(Trigger),
    /// The cancellation of the branches a group decision leaves unchosen,
    /// or of every branch of a condition or decision group that matches
    /// none (§6.3.2, §7.1.3, section 7.4).
    XorCancellation,
    /// A resume's move (§7.2.4, section 7.8).
    Resume(ResumeStep, Trigger),
    /// The engine's abandonment of a task whose dispatch is withheld because
    /// its wait would begin at or after the global due instant (section
    /// 7.5).
    WithheldDispatch,
}

impl Cause {
    /// Every cause, each trigger and source spelled out.
    #[must_use]
    pub fn all() -> Vec<Self> {
        let mut all = vec![
            Self::Performer,
            Self::Callback,
            Self::Availability,
            Self::UnwaitedDispatch,
            Self::AutomaticDispatch,
            Self::XorCancellation,
            Self::WithheldDispatch,
        ];
        for trigger in Trigger::ALL {
            all.push(Self::TaskWaitNextState(trigger));
            all.push(Self::TimerHandler(trigger));
            for step in ResumeStep::ALL {
                all.push(Self::Resume(step, trigger));
            }
        }
        all.extend(TimeoutSource::ALL.map(Self::Timeout));
        all
    }

    /// Returns whether the cause is a human action: a performer's own
    /// transition, or a handler or resume a human action fires.
    #[must_use]
    pub fn is_human(self) -> bool {
        match self {
            Self::Performer => true,
            Self::TaskWaitNextState(t) | Self::TimerHandler(t) | Self::Resume(_, t) => {
                t == Trigger::Human
            }
            _ => false,
        }
    }

    /// Returns whether patient data fires the cause.
    #[must_use]
    pub fn is_patient_data(self) -> bool {
        matches!(
            self,
            Self::TaskWaitNextState(Trigger::PatientData)
                | Self::TimerHandler(Trigger::PatientData)
                | Self::Resume(_, Trigger::PatientData)
        )
    }
}

/// The rule of a row that admits a cause.
#[derive(Debug, Clone, Copy)]
enum Admits {
    Performer,
    Callback,
    Availability,
    TaskWaitNextState(&'static [Trigger]),
    UnwaitedDispatch,
    AutomaticDispatch,
    Timeout(&'static [TimeoutSource]),
    TimerHandler(&'static [Trigger]),
    XorCancellation,
    Resume(ResumeStep, &'static [Trigger]),
    WithheldDispatch,
}

impl Admits {
    fn admits(self, cause: Cause) -> bool {
        match (self, cause) {
            (Self::Performer, Cause::Performer)
            | (Self::Callback, Cause::Callback)
            | (Self::Availability, Cause::Availability)
            | (Self::UnwaitedDispatch, Cause::UnwaitedDispatch)
            | (Self::AutomaticDispatch, Cause::AutomaticDispatch)
            | (Self::XorCancellation, Cause::XorCancellation)
            | (Self::WithheldDispatch, Cause::WithheldDispatch) => true,
            (Self::TaskWaitNextState(ts), Cause::TaskWaitNextState(t))
            | (Self::TimerHandler(ts), Cause::TimerHandler(t)) => ts.contains(&t),
            (Self::Timeout(ss), Cause::Timeout(s)) => ss.contains(&s),
            (Self::Resume(step, ts), Cause::Resume(s, t)) => step == s && ts.contains(&t),
            _ => false,
        }
    }
}

/// One row of the closed table: a Figure 13 transition and who may cause
/// it.
#[derive(Debug, Clone, Copy)]
pub struct Row {
    from: TaskLifecycle,
    verb: Verb,
    to: TaskLifecycle,
    causes: &'static [Admits],
}

impl Row {
    /// The state the transition leaves.
    #[must_use]
    pub fn from(&self) -> TaskLifecycle {
        self.from
    }

    /// The transition's verb.
    #[must_use]
    pub fn verb(&self) -> Verb {
        self.verb
    }

    /// The state the transition enters.
    #[must_use]
    pub fn to(&self) -> TaskLifecycle {
        self.to
    }

    /// Returns whether the row admits `cause`.
    #[must_use]
    pub fn admits(&self, cause: Cause) -> bool {
        self.causes.iter().any(|rule| rule.admits(cause))
    }
}

const ANY: &[Trigger] = &Trigger::ALL;
const HUMAN: &[Trigger] = &[Trigger::Human];
const TIME_OR_HUMAN: &[Trigger] = &[Trigger::Time, Trigger::Human];

/// The closed table: Figure 13's sixteen transitions as patched §6.2.3
/// lists them, with the causes section 7.3 gives each.
pub const TABLE: [Row; 16] = [
    Row {
        from: Planned,
        verb: Verb::Enable,
        to: Available,
        causes: &[Admits::Availability],
    },
    Row {
        from: Planned,
        verb: Verb::Override,
        to: Available,
        causes: &[Admits::Performer],
    },
    Row {
        from: Planned,
        verb: Verb::NotNeeded,
        to: Cancelled,
        causes: &[
            Admits::Performer,
            Admits::TaskWaitNextState(HUMAN),
            Admits::TimerHandler(HUMAN),
            Admits::XorCancellation,
            Admits::Resume(ResumeStep::CancelUncommenced, ANY),
        ],
    },
    Row {
        from: Planned,
        verb: Verb::CantDo,
        to: Abandoned,
        causes: &[
            Admits::Performer,
            Admits::TaskWaitNextState(TIME_OR_HUMAN),
            Admits::Timeout(&[
                TimeoutSource::TaskWait,
                TimeoutSource::GroupWait,
                TimeoutSource::ChoiceGroup,
                TimeoutSource::Global,
            ]),
            Admits::TimerHandler(TIME_OR_HUMAN),
        ],
    },
    Row {
        from: Available,
        verb: Verb::Commenced,
        to: Underway,
        causes: &[Admits::Performer, Admits::AutomaticDispatch],
    },
    Row {
        from: Available,
        verb: Verb::Done,
        to: Completed,
        causes: &[Admits::Performer, Admits::UnwaitedDispatch],
    },
    Row {
        from: Available,
        verb: Verb::NotNeeded,
        to: Cancelled,
        causes: &[
            Admits::Performer,
            Admits::TimerHandler(HUMAN),
            Admits::XorCancellation,
            Admits::Resume(ResumeStep::CancelUncommenced, ANY),
        ],
    },
    Row {
        from: Available,
        verb: Verb::CantComplete,
        to: Abandoned,
        causes: &[
            Admits::Performer,
            Admits::TimerHandler(TIME_OR_HUMAN),
            Admits::Timeout(&[
                TimeoutSource::GroupWait,
                TimeoutSource::ChoiceGroup,
                TimeoutSource::Global,
            ]),
            Admits::WithheldDispatch,
        ],
    },
    Row {
        from: Underway,
        verb: Verb::Suspend,
        to: Suspended,
        causes: &[
            Admits::Performer,
            Admits::Callback,
            Admits::Timeout(&[TimeoutSource::Callback]),
        ],
    },
    Row {
        from: Suspended,
        verb: Verb::Resume,
        to: Underway,
        causes: &[Admits::Performer, Admits::Callback],
    },
    Row {
        from: Suspended,
        verb: Verb::CantComplete,
        to: Abandoned,
        causes: &[
            Admits::Performer,
            Admits::Callback,
            Admits::Timeout(&[TimeoutSource::Callback, TimeoutSource::Global]),
        ],
    },
    Row {
        from: Underway,
        verb: Verb::Finished,
        to: Completed,
        causes: &[Admits::Performer, Admits::Callback],
    },
    Row {
        from: Underway,
        verb: Verb::NotNeeded,
        to: Cancelled,
        causes: &[
            Admits::Performer,
            Admits::Resume(ResumeStep::CancelCommenced, HUMAN),
        ],
    },
    Row {
        from: Underway,
        verb: Verb::CantComplete,
        to: Abandoned,
        causes: &[
            Admits::Performer,
            Admits::Callback,
            Admits::Timeout(&[TimeoutSource::Callback, TimeoutSource::Global]),
        ],
    },
    Row {
        from: Cancelled,
        verb: Verb::Retry,
        to: Available,
        causes: &[Admits::Resume(ResumeStep::Retry, ANY)],
    },
    Row {
        from: Completed,
        verb: Verb::Redo,
        to: Available,
        causes: &[Admits::Resume(ResumeStep::Redo, ANY)],
    },
];

/// Returns the row for `verb` from `from`, if Figure 13 has one.
#[must_use]
pub fn row(from: TaskLifecycle, verb: Verb) -> Option<&'static Row> {
    TABLE.iter().find(|r| r.from == from && r.verb == verb)
}

/// Returns the rows from `from` to `to`: planned to available has two,
/// `enable` and `override`, and every other pair at most one.
pub fn edges(from: TaskLifecycle, to: TaskLifecycle) -> impl Iterator<Item = &'static Row> {
    TABLE.iter().filter(move |r| r.from == from && r.to == to)
}

/// A never-list rule of owner decision 9 at the lifecycle (section 7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NeverRule {
    /// A timeout or timer never completes a task (never-list item 3).
    CompletionByTimeout,
    /// The engine never completes a clinical task by itself: its one
    /// completion is `done` on a `wait = False` dispatch (never-list item
    /// 3).
    EngineCompletion,
    /// Only a human action cancels, apart from the XOR cancellation and a
    /// resume's cancellation of tasks nobody commenced (never-list item 7).
    UnattendedCancellation,
    /// Patient data never abandons a task.
    AbandonOnPatientData,
}

impl std::fmt::Display for NeverRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::CompletionByTimeout => "a timeout never completes a task",
            Self::EngineCompletion => "the engine never completes a clinical task by itself",
            Self::UnattendedCancellation => "only a human action cancels a task",
            Self::AbandonOnPatientData => "patient data never abandons a task",
        })
    }
}

/// Returns the never-list rule a move to `to` by `cause` breaks, if any.
#[must_use]
pub fn never(cause: Cause, to: TaskLifecycle) -> Option<NeverRule> {
    match to {
        Completed => match cause {
            Cause::Timeout(_) | Cause::TimerHandler(_) | Cause::TaskWaitNextState(_) => {
                Some(NeverRule::CompletionByTimeout)
            }
            Cause::Performer | Cause::Callback | Cause::UnwaitedDispatch => None,
            _ => Some(NeverRule::EngineCompletion),
        },
        Cancelled => {
            let exempt = matches!(
                cause,
                Cause::XorCancellation | Cause::Resume(ResumeStep::CancelUncommenced, _)
            );
            (!cause.is_human() && !exempt).then_some(NeverRule::UnattendedCancellation)
        }
        Abandoned => cause
            .is_patient_data()
            .then_some(NeverRule::AbandonOnPatientData),
        _ => None,
    }
}

/// A move the table refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The state is outside the `TASK_LIFECYCLE` set.
    #[error("{0} is not a TASK_LIFECYCLE state")]
    NotAState(i32),
    /// Figure 13 has no transition for the verb from the state.
    #[error("no `{verb}` transition from {from:?}")]
    NoTransition {
        /// The state the task is in.
        from: TaskLifecycle,
        /// The verb asked for.
        verb: Verb,
    },
    /// Figure 13 has no edge between the two states.
    #[error("no transition from {from:?} to {to:?}")]
    NoEdge {
        /// The state the task is in.
        from: TaskLifecycle,
        /// The state asked for.
        to: TaskLifecycle,
    },
    /// The move would break the never-list.
    #[error("`{verb}` from {from:?} by {cause:?}: {rule}")]
    Never {
        /// The state the task is in.
        from: TaskLifecycle,
        /// The verb asked for.
        verb: Verb,
        /// What would cause it.
        cause: Cause,
        /// The rule it breaks.
        rule: NeverRule,
    },
    /// The row exists, and the cause is not one it admits.
    #[error("`{verb}` from {from:?} may not be caused by {cause:?}")]
    NotACause {
        /// The state the task is in.
        from: TaskLifecycle,
        /// The verb asked for.
        verb: Verb,
        /// What would cause it.
        cause: Cause,
    },
}

/// Checks one move and returns the state it enters.
///
/// # Errors
///
/// [`Refusal::NotAState`] for a state outside the set,
/// [`Refusal::NoTransition`] when Figure 13 has no such transition,
/// [`Refusal::Never`] when the move would break the never-list, and
/// [`Refusal::NotACause`] when the row does not admit the cause.
pub fn transition(from: TaskLifecycle, verb: Verb, cause: Cause) -> Result<TaskLifecycle, Refusal> {
    if let TaskLifecycle::Other(value) = from {
        return Err(Refusal::NotAState(value));
    }
    let row = row(from, verb).ok_or(Refusal::NoTransition { from, verb })?;
    if let Some(rule) = never(cause, row.to) {
        return Err(Refusal::Never {
            from,
            verb,
            cause,
            rule,
        });
    }
    if !row.admits(cause) {
        return Err(Refusal::NotACause { from, verb, cause });
    }
    Ok(row.to)
}

/// The verb a timeout takes from `from` (section 7.5, "a timeout moves a
/// task by its state").
///
/// A timeout abandons by default: `cant_do` from planned, `cant_complete`
/// from available, underway and suspended. A handler may name another state
/// Figure 13 reaches from `from`, never completed. The global timeout
/// always abandons, whatever a handler names.
///
/// # Errors
///
/// [`Refusal::NotAState`] for a state outside the set, [`Refusal::NoEdge`]
/// when Figure 13 has no edge to the target from `from` (a terminal state
/// among them), [`Refusal::Never`] when the handler names completed or
/// cancelled, and [`Refusal::NotACause`] when the timeout source cannot move
/// a task in that state.
pub fn timeout(
    from: TaskLifecycle,
    source: TimeoutSource,
    handler: Option<TaskLifecycle>,
) -> Result<Verb, Refusal> {
    if let TaskLifecycle::Other(value) = from {
        return Err(Refusal::NotAState(value));
    }
    let to = match (source, handler) {
        (TimeoutSource::Global, _) | (_, None) => Abandoned,
        (_, Some(state)) => state,
    };
    let cause = Cause::Timeout(source);
    let row = edges(from, to)
        .find(|r| r.admits(cause))
        .or_else(|| edges(from, to).next())
        .ok_or(Refusal::NoEdge { from, to })?;
    transition(from, row.verb, cause).map(|_| row.verb)
}

/// What a callback status does to a task (§6.9.5.1, section 7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallbackOutcome {
    /// The task takes the edge.
    Move(Verb),
    /// The status maps to the state the task is in: recorded, nothing
    /// changes, nothing is proposed.
    Same,
    /// The status maps to cancelled: recorded, and a worklist item asks the
    /// principal performer to cancel the task.
    ProposeCancel,
    /// Figure 13 has no edge to the mapped state: recorded, and a worklist
    /// item asks the principal performer to decide. No edges are chained.
    NoEdge,
    /// The task is terminal: recorded, nothing changes.
    Terminal,
    /// The task was not dispatched yet: recorded as unexpected, nothing
    /// changes.
    NotDispatched,
}

/// Maps a callback whose status maps to `mapped` onto the table, for a task
/// in `from`.
#[must_use]
pub fn callback(from: TaskLifecycle, mapped: TaskLifecycle) -> CallbackOutcome {
    if is_terminal(from) {
        return CallbackOutcome::Terminal;
    }
    if matches!(from, Planned | Available | TaskLifecycle::Other(_)) {
        return CallbackOutcome::NotDispatched;
    }
    if mapped == from {
        return CallbackOutcome::Same;
    }
    if mapped == Cancelled {
        return CallbackOutcome::ProposeCancel;
    }
    edges(from, mapped)
        .find(|row| row.admits(Cause::Callback))
        .map_or(CallbackOutcome::NoEdge, |row| {
            CallbackOutcome::Move(row.verb)
        })
}

/// A next state an artefact names that the load refuses (section 7.3, "Next
/// states are checked at load").
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NextStateRefusal {
    /// The state is outside the `TASK_LIFECYCLE` set.
    #[error("{0} is not a TASK_LIFECYCLE state")]
    NotAState(i32),
    /// From a state the task can be in when the handler fires, Figure 13 has
    /// no edge to the state named, or none the handler may cause.
    #[error("{state:?} is not reachable from {from:?} by this handler")]
    Unreachable {
        /// A state the task can be in when the handler fires.
        from: TaskLifecycle,
        /// The state named.
        state: TaskLifecycle,
    },
    /// The state would break the never-list for what fires the handler.
    #[error("{state:?}: {rule}")]
    Never {
        /// The state named.
        state: TaskLifecycle,
        /// The rule it breaks.
        rule: NeverRule,
    },
    /// A `REMINDER` a `STATE_TRIGGER` fires names a next state.
    #[error("a REMINDER a STATE_TRIGGER fires names no next state")]
    StateTriggerReminder,
}

/// The handler whose next state is checked, with what fires it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Handler {
    /// A `TASK_WAIT.next_state` (§6.9.4.3), taken while the task is planned.
    TaskWaitNextState(Trigger),
    /// The action of a task's own `TASK_WAIT` timeout, which meets only a
    /// planned task.
    TaskWaitTimeout,
    /// The action of a `REMINDER` or another `TIMER_WAIT` fired by time or
    /// by a human action, while the task is planned or available
    /// (§6.9.4.2).
    Reminder(Trigger),
    /// The action of a `REMINDER` a `STATE_TRIGGER` fires.
    StateTriggerReminder,
    /// The `success_action` of a `CHOICE_GROUP.timeout`, while the group's
    /// first tasks are planned or available.
    ChoiceGroupTimeout,
    /// A handler on a blocking dispatchable task's callback, while the task
    /// is underway or suspended (§6.9.5.1).
    BlockingCallback,
    /// The handler of a blocking dispatchable task's callback timeout.
    BlockingCallbackTimeout,
    /// A handler on a non-blocking task's callback or timeout, taken against
    /// the enclosing group, which abandons the task plan (§6.9.5.2).
    NonBlocking,
}

/// Checks the next state `state` that `handler` names.
///
/// # Errors
///
/// [`NextStateRefusal::NotAState`] for a state outside the set,
/// [`NextStateRefusal::StateTriggerReminder`] for any next state on a
/// `REMINDER` a `STATE_TRIGGER` fires, [`NextStateRefusal::Never`] when the
/// state breaks the never-list, and [`NextStateRefusal::Unreachable`] when
/// the table gives the handler no edge to it from a state the task can be in
/// (from either state, for a blocking callback).
pub fn check_next_state(handler: Handler, state: TaskLifecycle) -> Result<(), NextStateRefusal> {
    if let TaskLifecycle::Other(value) = state {
        return Err(NextStateRefusal::NotAState(value));
    }
    let (cause, from, any): (Cause, &[TaskLifecycle], bool) = match handler {
        Handler::StateTriggerReminder => return Err(NextStateRefusal::StateTriggerReminder),
        Handler::TaskWaitNextState(t) => (Cause::TaskWaitNextState(t), &[Planned], false),
        Handler::TaskWaitTimeout => (Cause::Timeout(TimeoutSource::TaskWait), &[Planned], false),
        Handler::Reminder(t) => (Cause::TimerHandler(t), &[Planned, Available], false),
        Handler::ChoiceGroupTimeout => (
            Cause::Timeout(TimeoutSource::ChoiceGroup),
            &[Planned, Available],
            false,
        ),
        Handler::BlockingCallback => (Cause::Callback, &[Underway, Suspended], true),
        Handler::BlockingCallbackTimeout => (
            Cause::Timeout(TimeoutSource::Callback),
            &[Underway, Suspended],
            true,
        ),
        // NOTE: TP §6.9.5.2 and docs/architecture.md section 7.3: neither a callback nor a timer is a human action, so only abandoned loads.
        Handler::NonBlocking => {
            return match never(Cause::Callback, state) {
                Some(rule) => Err(NextStateRefusal::Never { state, rule }),
                None if state == Abandoned => Ok(()),
                None => Err(NextStateRefusal::Unreachable {
                    from: Underway,
                    state,
                }),
            };
        }
    };
    if let Some(rule) = never(cause, state) {
        return Err(NextStateRefusal::Never { state, rule });
    }
    let admits = |f: &TaskLifecycle| edges(*f, state).any(|row| row.admits(cause));
    let unreachable = if any {
        (!from.iter().any(admits)).then(|| from.first()).flatten()
    } else {
        from.iter().find(|f| !admits(f))
    };
    match unreachable {
        Some(f) => Err(NextStateRefusal::Unreachable { from: *f, state }),
        None => Ok(()),
    }
}

/// The result of the §7.3 aggregate algorithms.
///
/// `Initial` is the result patched §7.3 gives an empty input set, which
/// "denotes the state before `planned`, in which the members of the Task
/// Group are not yet materialised" (#99).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aggregate {
    /// The members are not yet materialised.
    Initial,
    /// The aggregate lifecycle state.
    State(TaskLifecycle),
}

/// The aggregate state of a sequential group from its members' states
/// (§7.3.1); the order of the checks decides the result.
#[must_use]
pub fn aggregate_state(states: &[TaskLifecycle]) -> Aggregate {
    first_of(
        states,
        &[
            Abandoned, Available, Planned, Suspended, Underway, Completed, Cancelled,
        ],
    )
}

/// The OR-join of the branch results of an `or_first_completed` group
/// (§7.3.2).
#[must_use]
pub fn or_join_state(states: &[TaskLifecycle]) -> Aggregate {
    first_of(
        states,
        &[
            Abandoned, Completed, Underway, Suspended, Available, Planned, Cancelled,
        ],
    )
}

fn first_of(states: &[TaskLifecycle], order: &[TaskLifecycle]) -> Aggregate {
    order
        .iter()
        .find(|s| states.contains(s))
        .map_or(Aggregate::Initial, |s| Aggregate::State(*s))
}
