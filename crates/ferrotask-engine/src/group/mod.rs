// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task groups and their aggregate state (`docs/architecture.md` section
//! 7.4).
//!
//! A [`Group`] is one group of a running task plan: its [`Kind`], the
//! `override_type` of a choice group, its branches with their members'
//! lifecycle states, and where its decision stands. [`state::state`] gives the
//! group's lifecycle state by §7.3.1 and §7.3.2, never `Initial`, and
//! [`decide::decide`] gives the outcome of each action Table B names: a decision with
//! its XOR cancellation and the scopes it leaves, a proposal, a hold for a
//! performer's choice, a refusal, the first tasks a timeout abandons, or
//! nothing. [`load`] reads a `TASK_GROUP` definition into a [`Kind`] and
//! refuses what section 7.4 refuses at load. The module is pure: the
//! executor applies an outcome through the store's scope rows (section 8.2).

pub mod decide;
pub mod load;
pub mod state;

use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle;

/// The `concurrency_mode` of a parallel group (§6.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `and_all_paths`: every branch is followed.
    AndAllPaths,
    /// `xor_one_path`: one branch, chosen by the performer.
    XorOnePath,
    /// `or_first_completed`: the first branch to finish finishes the group.
    OrFirstCompleted,
    /// `or_all_started`: the group completes when every commenced branch has.
    OrAllStarted,
}

/// The kind of a `CHOICE_GROUP` (§6.7.1, §7.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// `EVENT_GROUP`: decided by the first branch event.
    Event,
    /// `ADHOC_GROUP`: decided by the performer.
    Adhoc,
    /// `CONDITION_GROUP`: if, else-if, else, first match.
    Condition,
    /// `DECISION_GROUP`: a case over `value`.
    Decision,
}

/// How a group runs its members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A sequential group (§7.3.1): one branch, its members in order.
    Sequential,
    /// A parallel group by its `concurrency_mode` (§7.3.2).
    Parallel(Mode),
    /// A choice group, which behaves as `xor_one_path` (§7.3.2), with its
    /// `override_type`.
    Choice(Choice, Override),
}

impl Kind {
    /// Returns whether the group has XOR logic: `xor_one_path` or a choice
    /// group, decided once (section 7.4).
    #[must_use]
    pub const fn is_xor(self) -> bool {
        matches!(self, Self::Parallel(Mode::XorOnePath) | Self::Choice(..))
    }
}

/// A choice group's `override_type` as section 7.4 reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Override {
    /// `allowed`: the decision is the performer's.
    Allowed,
    /// `allowed_with_reason`: the performer's, with a reason.
    AllowedWithReason,
    /// `prohibited`, or no value: an override of the branch choice is
    /// refused.
    Prohibited,
}

impl Override {
    /// Returns whether a performer may override the group's processing.
    #[must_use]
    pub const fn allows(self) -> bool {
        matches!(self, Self::Allowed | Self::AllowedWithReason)
    }
}

/// One branch of a group: its members' lifecycle states in order, and
/// whether a task of it has been commenced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    members: Vec<TaskLifecycle>,
    commenced: bool,
}

impl Branch {
    /// A branch whose members are in `members`, commenced when `commenced`.
    #[must_use]
    pub const fn new(members: Vec<TaskLifecycle>, commenced: bool) -> Self {
        Self { members, commenced }
    }

    /// The members' states, in order.
    #[must_use]
    pub fn members(&self) -> &[TaskLifecycle] {
        &self.members
    }

    /// Whether a performer or an automatic dispatch commenced a task of it.
    #[must_use]
    pub const fn commenced(&self) -> bool {
        self.commenced
    }

    /// The first member not yet terminal, with its index.
    #[must_use]
    pub fn first_open(&self) -> Option<(usize, TaskLifecycle)> {
        self.members
            .iter()
            .copied()
            .enumerate()
            .find(|(_, s)| !crate::lifecycle::is_terminal(*s))
    }
}

/// What a group with XOR logic waits for while it is undecided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// A proposal posted to the principal performer: a branch, or none for
    /// a no-match.
    Proposal(Option<usize>),
    /// A condition or decision group held after an unknown evaluation, with
    /// a worklist item asking the performer to choose a branch.
    Unknown,
}

/// Where a group's decision stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Undecided, waiting for an event, an evaluation or a performer.
    Undecided,
    /// Undecided, with a decision pending on a performer.
    Pending(Pending),
    /// Decided for a branch.
    Chosen(usize),
    /// Decided with no branch chosen: an evaluation that matched none.
    NoBranch,
    /// Left by a resume that passed it, never decided.
    Passed,
}

/// One group of a running task plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    kind: Kind,
    branches: Vec<Branch>,
    decision: Decision,
}

/// Why a group cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Malformed {
    /// The group has no branch, or a branch has no member.
    #[error("a group holds a branch with no member, or no branch")]
    Empty,
    /// A sequential group has more than one branch.
    #[error("a sequential group has one branch")]
    SequentialBranches,
    /// The decision names a branch the group does not have.
    #[error("the decision names branch {0}, which the group does not have")]
    NoSuchBranch(usize),
    /// A group with no XOR logic carries a decision.
    #[error("only a group with XOR logic is decided")]
    NotDecided,
}

impl Group {
    /// The group of `kind` over `branches`, its decision at `decision`.
    ///
    /// # Errors
    ///
    /// [`Malformed`] for a group or branch with no member, a sequential group
    /// with more than one branch, a decision naming no branch of the group,
    /// or a decision on a group with no XOR logic.
    pub fn new(kind: Kind, branches: Vec<Branch>, decision: Decision) -> Result<Self, Malformed> {
        if branches.is_empty() || branches.iter().any(|b| b.members.is_empty()) {
            return Err(Malformed::Empty);
        }
        if kind == Kind::Sequential && branches.len() > 1 {
            return Err(Malformed::SequentialBranches);
        }
        let named = match decision {
            Decision::Chosen(b) | Decision::Pending(Pending::Proposal(Some(b))) => Some(b),
            _ => None,
        };
        if let Some(b) = named.filter(|b| *b >= branches.len()) {
            return Err(Malformed::NoSuchBranch(b));
        }
        if !kind.is_xor() && !matches!(decision, Decision::Undecided | Decision::Passed) {
            return Err(Malformed::NotDecided);
        }
        Ok(Self {
            kind,
            branches,
            decision,
        })
    }

    /// The group's kind.
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }

    /// The group's branches.
    #[must_use]
    pub fn branches(&self) -> &[Branch] {
        &self.branches
    }

    /// Where the group's decision stands.
    #[must_use]
    pub const fn decision(&self) -> Decision {
        self.decision
    }

    /// Whether the group with XOR logic is decided.
    #[must_use]
    pub const fn decided(&self) -> bool {
        matches!(self.decision, Decision::Chosen(_) | Decision::NoBranch)
    }

    /// Every member's state, branch by branch.
    pub(crate) fn all_members(&self) -> impl Iterator<Item = TaskLifecycle> + '_ {
        self.branches.iter().flat_map(|b| b.members.iter().copied())
    }
}
