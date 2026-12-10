// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B of `docs/architecture.md` section 7.4: what each action does to
//! each kind of group.
//!
//! [`decide`] reads one action against a group and returns its
//! [`Outcome`]. A decision carries its XOR cancellation, every task of each
//! unchosen branch not yet terminal taken to cancelled through `not_needed`
//! (patched §4.6.3), and the branches whose scopes it leaves (Table A row 4);
//! the executor applies both with the store's compare-and-set on the group's
//! scope row, so of two concurrent decisions exactly one commits (section
//! 8.2). A decision patient data steers is a proposal by the automation
//! policy's move classification, whatever a grant says (never-list item 7).
//! [`completion`] gives the scope exits of an `or_*` group's completion
//! (Table A rows 5 and 6), and [`may_dispatch`] the hold on automatic
//! dispatch before a decision.

use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle;

use crate::automation::load::{Handling, Move as PolicyMove, move_handling};
use crate::automation::trigger::{Firing, Trigger};
use crate::group::state::state;
use crate::group::{Choice, Decision, Group, Kind, Mode, Override, Pending};
use crate::lifecycle::{self, Cause, ResumeStep, TimeoutSource, Verb};

/// The result of evaluating a condition or decision group (§7.1.3, section
/// 7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evaluation {
    /// The first matching branch.
    Match(usize),
    /// Every condition false, or the value in no `value_constraint`, and no
    /// else branch.
    NoMatch,
    /// A condition before the first true one, or the value, unknown on an
    /// absent input; never defaulted (never-list item 6).
    Unknown,
}

/// One action of Table B's columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// An event on a branch: an `EVENT_GROUP` branch's wait exits.
    BranchEvent {
        /// The branch.
        branch: usize,
        /// What the event reads.
        trigger: Trigger,
    },
    /// A performer commences a task of a branch, through `commenced` or
    /// `done`, an overridden task and a performer's dispatch included.
    Commence {
        /// The branch.
        branch: usize,
    },
    /// A performer's `override` of a task of a branch.
    Override {
        /// The branch.
        branch: usize,
        /// Whether the performer gave a reason.
        reason: bool,
    },
    /// A performer cancels a first task of a branch through `not_needed`.
    CancelFirstTask {
        /// The branch.
        branch: usize,
    },
    /// The evaluation of a condition or decision group at its arrival.
    Evaluate {
        /// Its result.
        result: Evaluation,
        /// What its conditions or value read.
        trigger: Trigger,
    },
    /// The performer confirms the pending proposal.
    Confirm,
    /// The performer chooses a branch through the API (section 11.1).
    Choose {
        /// The branch.
        branch: usize,
        /// Whether the performer gave a reason.
        reason: bool,
    },
    /// A resume to a location on a branch (section 7.8).
    ResumeOnto {
        /// The branch.
        branch: usize,
        /// Whether a human action fires the resume.
        firing: Firing,
        /// Whether patient data can steer it.
        steered_by: Trigger,
    },
    /// A resume reaches the group as an intermediate on its way (§7.2.4).
    ResumePasses {
        /// Whether the group's events or evaluation are known, so the resume
        /// may traverse it.
        known: bool,
        /// What fires the resume.
        trigger: lifecycle::Trigger,
    },
    /// The choice group's own `timeout` fires.
    GroupTimeout,
    /// A branch task's own `TASK_WAIT` timeout fires.
    BranchTimeout {
        /// The branch.
        branch: usize,
    },
    /// The work plan's global timeout fires.
    GlobalTimeout,
}

/// A task move the outcome makes: the member of a branch, the verb and its
/// cause, checked against the transition table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskMove {
    /// The branch.
    pub branch: usize,
    /// The member's index in the branch.
    pub member: usize,
    /// The verb.
    pub verb: Verb,
    /// Its cause.
    pub cause: Cause,
}

/// A group decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    /// The chosen branch, or none for a no-match.
    pub branch: Option<usize>,
    /// The XOR cancellation of every unchosen branch.
    pub cancelled: Vec<TaskMove>,
    /// The unchosen branches, whose scopes the decision leaves with the
    /// group's own (Table A row 4).
    pub left: Vec<usize>,
}

/// What a resume that passes a group does to it (Table B, column 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passed {
    /// The moves of the tasks it cancels.
    pub cancelled: Vec<TaskMove>,
    /// The commenced tasks that hold the resume, as `(branch, member)`.
    pub holding: Vec<(usize, usize)>,
}

/// The outcome of one action on one group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The group is decided.
    Decided(Decided),
    /// A branch, or none for a no-match, is posted to the principal
    /// performer; nothing moves until a performer confirms it.
    Proposed(Option<usize>),
    /// An unknown evaluation: the group holds undecided with nothing
    /// enabled, and a worklist item asks the performer to choose a branch,
    /// none preselected.
    Held,
    /// The action is accepted and decides nothing by itself.
    Accepted,
    /// The first task not yet terminal of each branch is abandoned by its
    /// state, and the group decides nothing.
    Abandoned(Vec<TaskMove>),
    /// A resume passes the group, never deciding it.
    Passed(Passed),
    /// A resume stops at the group until its event arrives or the stop ends.
    Stopped,
    /// A resume enters the decided group again as a new group scope.
    Reentered(usize),
    /// The action is recorded and changes nothing.
    Recorded,
    /// The action decides nothing.
    Nothing,
    /// The action is refused.
    Refused(Refusal),
}

/// Why a group refuses an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// An override of the branch choice where `override_type` is
    /// `prohibited` or unset (PROC `OVERRIDE_TYPE`, #112).
    #[error("override of the branch choice by user is prohibited")]
    OverrideProhibited,
    /// `allowed_with_reason` and no reason.
    #[error("the override needs a reason")]
    ReasonMissing,
    /// The group is already decided: the losing side of a race.
    #[error("the group is already decided")]
    Decided,
    /// A confirmation with no proposal pending.
    #[error("no proposal is pending")]
    NothingPending,
    /// The action has no meaning for the group's kind (Table B, "none").
    #[error("the action does not apply to this kind of group")]
    NotApplicable,
    /// The branch does not exist.
    #[error("the group has no branch {0}")]
    NoSuchBranch(usize),
    /// A task of an unchosen branch is not planned or available, which a
    /// decision cannot cancel.
    #[error("the task at branch {branch}, member {member} cannot be cancelled by the decision")]
    UnchosenOpen {
        /// The branch.
        branch: usize,
        /// The member.
        member: usize,
    },
    /// The transition table refuses a timeout's move.
    #[error(transparent)]
    Lifecycle(#[from] lifecycle::Refusal),
}

/// The outcome of `action` on `group` (Table B).
#[must_use]
pub fn decide(group: &Group, action: Action) -> Outcome {
    if let Some(branch) = branch_of(action).filter(|b| *b >= group.branches().len()) {
        return Outcome::Refused(Refusal::NoSuchBranch(branch));
    }
    match group.kind() {
        Kind::Sequential
        | Kind::Parallel(Mode::AndAllPaths | Mode::OrAllStarted | Mode::OrFirstCompleted) => {
            unchosen(group, action)
        }
        Kind::Parallel(Mode::XorOnePath) => xor(group, action, None),
        Kind::Choice(choice, policy) => xor(group, action, Some((choice, policy))),
    }
}

fn branch_of(action: Action) -> Option<usize> {
    match action {
        Action::BranchEvent { branch, .. }
        | Action::Commence { branch }
        | Action::Override { branch, .. }
        | Action::CancelFirstTask { branch }
        | Action::Choose { branch, .. }
        | Action::ResumeOnto { branch, .. }
        | Action::BranchTimeout { branch }
        | Action::Evaluate {
            result: Evaluation::Match(branch),
            ..
        } => Some(branch),
        _ => None,
    }
}

/// A group with no XOR logic: nothing decides it (Table B, the last two
/// rows).
fn unchosen(group: &Group, action: Action) -> Outcome {
    match action {
        Action::ResumeOnto {
            branch,
            firing,
            steered_by,
        } => {
            if move_handling(PolicyMove::Resume { firing, steered_by }) == Handling::Proposal {
                Outcome::Proposed(Some(branch))
            } else {
                Outcome::Nothing
            }
        }
        Action::ResumePasses { known, trigger } => pass(group, known, trigger),
        Action::Override { .. } | Action::Commence { .. } => Outcome::Accepted,
        Action::Evaluate { .. }
        | Action::Confirm
        | Action::Choose { .. }
        | Action::GroupTimeout => Outcome::Refused(Refusal::NotApplicable),
        Action::BranchEvent { .. }
        | Action::CancelFirstTask { .. }
        | Action::BranchTimeout { .. }
        | Action::GlobalTimeout => Outcome::Nothing,
    }
}

/// A group with XOR logic, a choice group with its kind and `override_type`.
fn xor(group: &Group, action: Action, choice: Option<(Choice, Override)>) -> Outcome {
    let kind = choice.map(|(c, _)| c);
    let policy = choice.map(|(_, p)| p);
    let conditional = matches!(kind, Some(Choice::Condition | Choice::Decision));
    if group.decided() {
        return after_decision(group, action, conditional);
    }
    if group.decision() == Decision::Passed {
        return Outcome::Recorded;
    }
    let pending = match group.decision() {
        Decision::Pending(p) => Some(p),
        _ => None,
    };
    match action {
        Action::BranchEvent { branch, trigger } => match kind {
            Some(Choice::Event) => {
                let proposes = policy.is_some_and(Override::allows)
                    || pending.is_some()
                    || handling(Firing::NonHuman, trigger) == Handling::Proposal;
                if proposes {
                    Outcome::Proposed(Some(branch))
                } else {
                    decision(group, Some(branch))
                }
            }
            _ => Outcome::Nothing,
        },
        Action::Commence { branch } => {
            if conditional && pending.is_none() {
                Outcome::Refused(Refusal::NotApplicable)
            } else {
                decision(group, Some(branch))
            }
        }
        Action::Override { branch, reason } => override_(kind, policy, pending, branch, reason),
        Action::CancelFirstTask { .. } => Outcome::Nothing,
        Action::Evaluate { result, trigger } => {
            if !conditional {
                return Outcome::Refused(Refusal::NotApplicable);
            }
            let chosen = match result {
                Evaluation::Unknown => return Outcome::Held,
                Evaluation::Match(b) => Some(b),
                Evaluation::NoMatch => None,
            };
            if policy.is_some_and(Override::allows)
                || handling(Firing::NonHuman, trigger) == Handling::Proposal
            {
                Outcome::Proposed(chosen)
            } else {
                decision(group, chosen)
            }
        }
        Action::Confirm => match pending {
            Some(Pending::Proposal(branch)) => decision(group, branch),
            _ => Outcome::Refused(Refusal::NothingPending),
        },
        Action::Choose { branch, reason } => choose(group, kind, policy, pending, branch, reason),
        Action::ResumeOnto {
            branch,
            firing,
            steered_by,
        } => {
            let unattended_wait = kind != Some(Choice::Adhoc)
                && policy.is_some_and(Override::allows)
                && firing == Firing::NonHuman;
            if unattended_wait
                || move_handling(PolicyMove::Resume { firing, steered_by }) == Handling::Proposal
            {
                Outcome::Proposed(Some(branch))
            } else {
                decision(group, Some(branch))
            }
        }
        Action::ResumePasses { known, trigger } => pass(group, known, trigger),
        Action::GroupTimeout => match kind {
            Some(_) => abandon(group, TimeoutSource::ChoiceGroup),
            None => Outcome::Refused(Refusal::NotApplicable),
        },
        Action::BranchTimeout { .. } => {
            if conditional {
                Outcome::Refused(Refusal::NotApplicable)
            } else {
                Outcome::Nothing
            }
        }
        Action::GlobalTimeout => match kind {
            Some(_) => abandon(group, TimeoutSource::Global),
            None => Outcome::Nothing,
        },
    }
}

/// An action on a decided group with XOR logic: its scope has ended, and the
/// chosen branch runs on in the enclosing scope (section 7.4).
fn after_decision(group: &Group, action: Action, conditional: bool) -> Outcome {
    let chosen = match group.decision() {
        Decision::Chosen(b) => Some(b),
        _ => None,
    };
    match action {
        Action::Commence { branch } | Action::Override { branch, .. } if Some(branch) == chosen => {
            Outcome::Accepted
        }
        Action::Evaluate { .. } if !conditional => Outcome::Refused(Refusal::NotApplicable),
        Action::Commence { .. }
        | Action::Override { .. }
        | Action::Confirm
        | Action::Choose { .. }
        | Action::Evaluate { .. } => Outcome::Refused(Refusal::Decided),
        Action::BranchEvent { .. } => Outcome::Recorded,
        Action::ResumeOnto { branch, .. } => Outcome::Reentered(branch),
        Action::ResumePasses { known, trigger } => pass(group, known, trigger),
        Action::CancelFirstTask { .. }
        | Action::GroupTimeout
        | Action::BranchTimeout { .. }
        | Action::GlobalTimeout => Outcome::Nothing,
    }
}

fn handling(firing: Firing, trigger: Trigger) -> Handling {
    move_handling(PolicyMove::Decide { firing, trigger })
}

/// A performer's `override` of a task on `branch` (Table B, column 3).
fn override_(
    kind: Option<Choice>,
    policy: Option<Override>,
    pending: Option<Pending>,
    branch: usize,
    reason: bool,
) -> Outcome {
    match (kind, pending) {
        (None | Some(Choice::Adhoc), _) | (_, Some(Pending::Unknown)) => Outcome::Accepted,
        (_, Some(Pending::Proposal(Some(proposed)))) if proposed == branch => Outcome::Accepted,
        (Some(Choice::Condition | Choice::Decision), None) => {
            Outcome::Refused(Refusal::NotApplicable)
        }
        _ => overriding(policy, reason).map_or_else(Outcome::Refused, |()| Outcome::Accepted),
    }
}

/// A performer's choice of a branch (Table B, column 6).
fn choose(
    group: &Group,
    kind: Option<Choice>,
    policy: Option<Override>,
    pending: Option<Pending>,
    branch: usize,
    reason: bool,
) -> Outcome {
    match (kind, pending) {
        (None, _) => Outcome::Refused(Refusal::NotApplicable),
        (Some(Choice::Adhoc), _) => Outcome::Nothing,
        (_, Some(Pending::Unknown)) => decision(group, Some(branch)),
        (_, Some(Pending::Proposal(Some(proposed)))) if proposed == branch => {
            decision(group, Some(branch))
        }
        _ => match overriding(policy, reason) {
            Ok(()) => decision(group, Some(branch)),
            Err(refusal) => Outcome::Refused(refusal),
        },
    }
}

/// Whether `override_type` admits overriding the group's processing.
fn overriding(policy: Option<Override>, reason: bool) -> Result<(), Refusal> {
    match policy {
        Some(Override::Allowed) => Ok(()),
        Some(Override::AllowedWithReason) if reason => Ok(()),
        Some(Override::AllowedWithReason) => Err(Refusal::ReasonMissing),
        Some(Override::Prohibited) | None => Err(Refusal::OverrideProhibited),
    }
}

/// The decision for `chosen`, with the XOR cancellation of every other
/// branch: every task not yet terminal through `not_needed` (patched §4.6.3).
fn decision(group: &Group, chosen: Option<usize>) -> Outcome {
    let mut cancelled = Vec::new();
    let mut left = Vec::new();
    for (b, branch) in group.branches().iter().enumerate() {
        if Some(b) == chosen {
            continue;
        }
        left.push(b);
        for (m, s) in branch.members().iter().copied().enumerate() {
            if lifecycle::is_terminal(s) {
                continue;
            }
            if lifecycle::transition(s, Verb::NotNeeded, Cause::XorCancellation).is_err()
                || !matches!(s, TaskLifecycle::Planned | TaskLifecycle::Available)
            {
                return Outcome::Refused(Refusal::UnchosenOpen {
                    branch: b,
                    member: m,
                });
            }
            cancelled.push(TaskMove {
                branch: b,
                member: m,
                verb: Verb::NotNeeded,
                cause: Cause::XorCancellation,
            });
        }
    }
    Outcome::Decided(Decided {
        branch: chosen,
        cancelled,
        left,
    })
}

/// The first task not yet terminal of each branch, abandoned by its state
/// (section 7.5); the group decides nothing.
fn abandon(group: &Group, source: TimeoutSource) -> Outcome {
    let mut moves = Vec::new();
    for (b, branch) in group.branches().iter().enumerate() {
        if let Some((m, s)) = branch.first_open() {
            match lifecycle::timeout(s, source, None) {
                Ok(verb) => moves.push(TaskMove {
                    branch: b,
                    member: m,
                    verb,
                    cause: Cause::Timeout(source),
                }),
                Err(refusal) => return Outcome::Refused(refusal.into()),
            }
        }
    }
    Outcome::Abandoned(moves)
}

/// A resume that reaches the group as an intermediate (Table B, column 8):
/// it stops while the group's events or evaluation are unknown; once known
/// it cancels each task nobody commenced, cancels an underway one on a
/// human-fired resume, and is held by every other commenced task.
fn pass(group: &Group, known: bool, trigger: lifecycle::Trigger) -> Outcome {
    if !known {
        return Outcome::Stopped;
    }
    let mut passed = Passed {
        cancelled: Vec::new(),
        holding: Vec::new(),
    };
    for (b, branch) in group.branches().iter().enumerate() {
        for (m, s) in branch.members().iter().copied().enumerate() {
            if lifecycle::is_terminal(s) {
                continue;
            }
            let step = match s {
                TaskLifecycle::Planned | TaskLifecycle::Available => ResumeStep::CancelUncommenced,
                _ => ResumeStep::CancelCommenced,
            };
            let cause = Cause::Resume(step, trigger);
            if lifecycle::transition(s, Verb::NotNeeded, cause).is_ok() {
                passed.cancelled.push(TaskMove {
                    branch: b,
                    member: m,
                    verb: Verb::NotNeeded,
                    cause,
                });
            } else {
                passed.holding.push((b, m));
            }
        }
    }
    Outcome::Passed(passed)
}

/// The branches an `or_*` group's completion leaves (Table A rows 5 and 6).
///
/// Every branch but the completed one of an `or_first_completed` group once
/// a branch has completed, and every branch nobody commenced of an
/// `or_all_started` group once every commenced branch has completed. `None`
/// while the group runs on, and for every other kind.
#[must_use]
pub fn completion(group: &Group) -> Option<Vec<usize>> {
    let finished = |b: &crate::group::Branch| {
        matches!(
            lifecycle::aggregate_state(b.members()),
            lifecycle::Aggregate::State(TaskLifecycle::Completed)
        )
    };
    if state(group) != TaskLifecycle::Completed {
        return None;
    }
    let branches = group.branches().iter().enumerate();
    match group.kind() {
        Kind::Parallel(Mode::OrFirstCompleted) => Some(
            branches
                .filter(|(_, b)| !(b.commenced() && finished(b)))
                .map(|(i, _)| i)
                .collect(),
        ),
        Kind::Parallel(Mode::OrAllStarted) => Some(
            branches
                .filter(|(_, b)| !b.commenced())
                .map(|(i, _)| i)
                .collect(),
        ),
        _ => None,
    }
}

/// Whether the engine may make an automatic dispatch of a task on `branch`.
///
/// Never on a branch of an undecided group with XOR logic, where the task is
/// only made available until the performer's choice decides the group for
/// its branch (section 7.4).
#[must_use]
pub fn may_dispatch(group: &Group, branch: usize) -> bool {
    if !group.kind().is_xor() {
        return true;
    }
    group.decision() == Decision::Chosen(branch)
}
