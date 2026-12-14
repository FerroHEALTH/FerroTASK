// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The aggregate state of a group execution (PROC 2.0.0 draft, "Aggregate
//! state").
//!
//! [`sequential`], [`parallel`] and [`choice`] read a group's members and
//! return its state with the open members its end closes. A member in
//! `entered_in_error` counts as if it did not exist ("Entered in error").
//! A closed member is cancelled by the engine, an underway one of a person
//! through a `HOLD` ("Interruption of underway work"); the executor applies
//! each through `crate::lifecycle`.

use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::join_kind::JoinKind;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;

use crate::lifecycle::{Necessity, Outcome, Refusal, outcome};

/// How far a member has got before its current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Progress {
    /// It has not been enabled.
    NotEnabled,
    /// It has been `available` and has not been started.
    Enabled,
    /// It has been `underway`, or completed in one step.
    Started,
}

/// One member execution as the aggregate rules read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Its lifecycle state, or its aggregate state for a group.
    pub state: TaskState,
    /// Whether its plan item is required.
    pub required: Necessity,
    /// How far it has got.
    pub progress: Progress,
    /// The history sequence of its end, for a terminal member.
    pub ended_at: Option<i64>,
}

/// How a task group reaches its members and when it completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Each member is reached when the previous one has ended.
    Sequential,
    /// Every member is reached when the group starts.
    Parallel(Join),
}

/// When a parallel group completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Every member has ended.
    All,
    /// One member has completed.
    Any,
    /// This many members have completed.
    Count(usize),
}

/// A task group whose shape breaks the draft's invariants.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ShapeError {
    /// `ordering` is outside `GROUP_ORDERING`.
    #[error("{0:?} is not a GROUP_ORDERING")]
    Ordering(String),
    /// `join` is outside `JOIN_KIND`.
    #[error("{0:?} is not a JOIN_KIND")]
    Join(String),
    /// A sequential group's `join` is not `all` (`Inv_sequential_join`).
    #[error("a sequential group joins all its members")]
    SequentialJoin,
    /// `join_count` is absent, present without `join = count`, or outside
    /// one to the member count (`Inv_join_count`).
    #[error("the join count does not fit the group")]
    JoinCount,
}

impl Shape {
    /// Reads the shape of `group`.
    ///
    /// # Errors
    ///
    /// Returns a [`ShapeError`] for an `ordering` or `join` outside its set
    /// and for a group that breaks `Inv_sequential_join` or
    /// `Inv_join_count`.
    pub fn of(group: &TaskGroup) -> Result<Self, ShapeError> {
        let join = match (
            group.join.as_ref().unwrap_or(&JoinKind::All),
            group.join_count,
        ) {
            (JoinKind::All, None) => Join::All,
            (JoinKind::Any, None) => Join::Any,
            (JoinKind::Count, Some(count)) => {
                // NOTE: PROC 2.0.0 draft, TASK_GROUP `Inv_join_count`: a negative count fails as a count
                // outside one to the member count.
                let count = usize::try_from(count)
                    .ok()
                    .filter(|count| (1..=group.members.len()).contains(count))
                    .ok_or(ShapeError::JoinCount)?;
                Join::Count(count)
            }
            (JoinKind::Other(kind), _) => return Err(ShapeError::Join(kind.clone())),
            _ => return Err(ShapeError::JoinCount),
        };
        match group
            .ordering
            .as_ref()
            .unwrap_or(&GroupOrdering::Sequential)
        {
            GroupOrdering::Sequential if join == Join::All => Ok(Self::Sequential),
            GroupOrdering::Sequential => Err(ShapeError::SequentialJoin),
            GroupOrdering::Parallel => Ok(Self::Parallel(join)),
            GroupOrdering::Other(ordering) => Err(ShapeError::Ordering(ordering.clone())),
        }
    }
}

/// A group's state and the open members its end closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aggregate {
    /// The group's state.
    pub state: TaskState,
    /// The indices of the open members the engine now ends, in member
    /// order; empty while the group is open.
    pub close: Vec<usize>,
}

impl Aggregate {
    fn open(state: TaskState) -> Self {
        Self {
            state,
            close: Vec::new(),
        }
    }
}

/// A member set the aggregate rules cannot read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AggregateError {
    /// A member's state is outside `TASK_STATE`.
    #[error(transparent)]
    State(#[from] Refusal),
    /// A terminal member has no end sequence.
    #[error("member {0} is terminal and has no end sequence")]
    NoEnd(usize),
}

/// One member with what the rules read of it.
struct Read<'a> {
    index: usize,
    member: &'a Member,
    outcome: Outcome,
}

impl Read<'_> {
    fn is_open(&self) -> bool {
        self.outcome == Outcome::Open
    }

    fn failed_required(&self) -> bool {
        self.outcome == Outcome::Failure && self.member.required == Necessity::Required
    }
}

/// The members that exist, `entered_in_error` ones left out.
fn read(members: &[Member]) -> Result<Vec<Read<'_>>, AggregateError> {
    let mut live = Vec::new();
    for (index, member) in members.iter().enumerate() {
        let outcome = outcome(&member.state)?;
        if outcome == Outcome::Uncounted {
            continue;
        }
        if outcome.is_terminal() && member.ended_at.is_none() {
            return Err(AggregateError::NoEnd(index));
        }
        live.push(Read {
            index,
            member,
            outcome,
        });
    }
    Ok(live)
}

/// The member among `members` that ended first, by end sequence.
fn first_ended<'a>(members: impl Iterator<Item = &'a Read<'a>>) -> Option<&'a Read<'a>> {
    members.min_by_key(|read| read.member.ended_at)
}

/// The member among `members` that ended last, by end sequence.
fn last_ended<'a>(members: impl Iterator<Item = &'a Read<'a>>) -> Option<&'a Read<'a>> {
    members.max_by_key(|read| read.member.ended_at)
}

fn close(live: &[Read<'_>]) -> Vec<usize> {
    live.iter()
        .filter(|read| read.is_open())
        .map(|read| read.index)
        .collect()
}

/// `suspended` while the members that are offered or started are all
/// `suspended`.
fn all_suspended(live: &[Read<'_>]) -> bool {
    let mut active = live.iter().filter(|read| {
        matches!(
            read.member.state,
            TaskState::Available | TaskState::Underway | TaskState::Suspended
        )
    });
    let first = active.next();
    first.is_some_and(|read| read.member.state == TaskState::Suspended)
        && active.all(|read| read.member.state == TaskState::Suspended)
}

fn started(live: &[Read<'_>]) -> bool {
    live.iter()
        .any(|read| read.member.progress == Progress::Started)
}

fn any_available(live: &[Read<'_>]) -> bool {
    live.iter()
        .any(|read| read.member.state == TaskState::Available)
}

/// Returns the state of a sequential group over its members in order.
///
/// It ends at its first required member that ended in failure, in that
/// member's state, closing the rest, and otherwise when every member has
/// ended, `completed`.
///
/// # Errors
///
/// Returns an [`AggregateError`] for a member state outside `TASK_STATE`
/// or a terminal member with no end sequence.
pub fn sequential(members: &[Member]) -> Result<Aggregate, AggregateError> {
    let live = read(members)?;
    if let Some(failed) = first_ended(live.iter().filter(|read| read.failed_required())) {
        return Ok(Aggregate {
            state: failed.member.state.clone(),
            close: close(&live),
        });
    }
    if live.iter().all(|read| !read.is_open()) {
        return Ok(Aggregate::open(TaskState::Completed));
    }
    if started(&live) {
        if all_suspended(&live) {
            return Ok(Aggregate::open(TaskState::Suspended));
        }
        return Ok(Aggregate::open(TaskState::Underway));
    }
    // NOTE: PROC 2.0.0 draft, "Aggregate state": before any member starts, a sequential group
    // is offered while its current member is, and planned otherwise.
    if any_available(&live) {
        Ok(Aggregate::open(TaskState::Available))
    } else {
        Ok(Aggregate::open(TaskState::Planned))
    }
}

/// Returns the state of a parallel group joined by `join`.
///
/// With `all` it ends when every member has ended, `completed` if every
/// required member succeeded and otherwise the state of the first required
/// member that failed. With `any` or `count` it completes once enough
/// members completed, closing the open ones, and ends in the state of the
/// end that made the join unreachable when too few can still complete.
///
/// # Errors
///
/// Returns an [`AggregateError`] for a member state outside `TASK_STATE`
/// or a terminal member with no end sequence.
pub fn parallel(join: Join, members: &[Member]) -> Result<Aggregate, AggregateError> {
    let live = read(members)?;
    let open = live.iter().filter(|read| read.is_open()).count();
    match join {
        Join::All if open == 0 => {
            let state = first_ended(live.iter().filter(|read| read.failed_required()))
                .map_or(TaskState::Completed, |failed| failed.member.state.clone());
            return Ok(Aggregate::open(state));
        }
        Join::All => {}
        Join::Any | Join::Count(_) => {
            let needed = if let Join::Count(count) = join {
                count
            } else {
                1
            };
            let completed = live
                .iter()
                .filter(|read| read.member.state == TaskState::Completed)
                .count();
            if completed >= needed {
                return Ok(Aggregate {
                    state: TaskState::Completed,
                    close: close(&live),
                });
            }
            if completed.saturating_add(open) < needed {
                // NOTE: PROC 2.0.0 draft, "Aggregate state": the end that made the join
                // unreachable gives the group's state, a cancellation included.
                let state = last_ended(
                    live.iter()
                        .filter(|read| read.outcome.is_terminal())
                        .filter(|read| read.member.state != TaskState::Completed),
                )
                .map_or(TaskState::Cancelled, |last| last.member.state.clone());
                return Ok(Aggregate {
                    state,
                    close: close(&live),
                });
            }
        }
    }
    if live
        .iter()
        .all(|read| read.member.progress == Progress::NotEnabled)
    {
        return Ok(Aggregate::open(TaskState::Planned));
    }
    if !started(&live) && any_available(&live) {
        return Ok(Aggregate::open(TaskState::Available));
    }
    if all_suspended(&live) {
        return Ok(Aggregate::open(TaskState::Suspended));
    }
    Ok(Aggregate::open(TaskState::Underway))
}

/// Where a choice group stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceStatus {
    /// Not reached, or waiting for a condition, a value or an event.
    Waiting,
    /// Waiting for a performer's `choose_branch`.
    AwaitingPerformer,
    /// A branch is chosen and its body is in this state.
    Chosen(TaskState),
    /// The choice ended with no branch chosen.
    NoBranch,
}

/// Returns the state of a choice group.
///
/// # Errors
///
/// Returns [`AggregateError::State`] for a body state outside `TASK_STATE`.
pub fn choice(status: &ChoiceStatus) -> Result<TaskState, AggregateError> {
    match status {
        ChoiceStatus::Waiting => Ok(TaskState::Planned),
        ChoiceStatus::AwaitingPerformer => Ok(TaskState::Available),
        ChoiceStatus::Chosen(body) => {
            outcome(body)?;
            Ok(body.clone())
        }
        ChoiceStatus::NoBranch => Ok(TaskState::Cancelled),
    }
}
