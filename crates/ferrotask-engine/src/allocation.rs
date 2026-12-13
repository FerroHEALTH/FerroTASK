// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task allocation of the PROC 2.0.0 draft: `claim`, `release`, `assign`
//! and `reassign` ("Worklist operations").
//!
//! Allocation stays out of the lifecycle table ("Task lifecycle,
//! Transitions"): an operation sets or clears a task execution's `owner`,
//! and only `release` of an `underway` or `suspended` task also moves its
//! state, by the table's `release` row through [`lifecycle::transition`].
//! [`allocate`] checks one operation and returns the [`Allocation`] it
//! makes, which holds the new owner, the move when there is one, and the
//! `ALLOCATION_EVENT` the history records (rule W2). Every refusal of the
//! draft's "Refused when" column is a [`Refusal`].
//!
//! Who matches a task's `PERFORMER_SPEC` and who holds the right to assign
//! or reassign are the deployment's facts, read by the caller before it
//! asks.

use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::arm::events::{self, Poster};

use crate::history::delta::Delta;
use crate::history::{self, Attribution, EventRefusal, Header, Moved, Pending, Verb};
use crate::lifecycle::{self, Cause, Item, Outcome, WorkedBy};

/// Whether a party matches the task's `PERFORMER_SPEC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// The party matches.
    Matches,
    /// The party does not match.
    DoesNotMatch,
}

/// The allocation rights a caller holds in the deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rights {
    /// The right to assign a task (`assign`, `reassign`).
    pub assign: bool,
    /// The right to reassign a task, which lets a caller release a task it
    /// does not own.
    pub reassign: bool,
}

/// The authenticated caller of an operation ("Service model, Overview").
#[derive(Debug, Clone, PartialEq)]
pub enum Caller {
    /// A person; the events carry `source` `performer`.
    Person {
        /// The person, the events' `actor`.
        party: PartyProxy,
        /// The person's rights.
        rights: Rights,
    },
    /// A system calling under its own identity; the events carry `source`
    /// `service`.
    Service {
        /// The system, the events' `actor`.
        party: PartyProxy,
        /// The system's rights.
        rights: Rights,
    },
    /// The engine applying an assignment rule of the deployment; the events
    /// carry `source` `system` and no actor.
    Engine,
}

impl Caller {
    fn party(&self) -> Option<&PartyProxy> {
        match self {
            Self::Person { party, .. } | Self::Service { party, .. } => Some(party),
            Self::Engine => None,
        }
    }

    fn rights(&self) -> Rights {
        match self {
            Self::Person { rights, .. } | Self::Service { rights, .. } => *rights,
            Self::Engine => Rights::default(),
        }
    }

    fn source(&self) -> EventSource {
        match self {
            Self::Person { .. } => EventSource::Performer,
            Self::Service { .. } => EventSource::Service,
            Self::Engine => EventSource::System,
        }
    }
}

/// One allocation operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Operation {
    /// `claim`: the caller takes an `available` task with no owner; whether
    /// the caller matches the task's `PERFORMER_SPEC`.
    Claim(Match),
    /// `release`: the owner, or a caller with the right to reassign, hands
    /// the task back to the worklist.
    Release,
    /// `assign`: sets the owner of a task that has none.
    Assign {
        /// The new owner.
        party: PartyProxy,
        /// Whether it matches the task's `PERFORMER_SPEC`.
        matches: Match,
        /// The roles it was matched by, which the `ALLOCATION_EVENT`
        /// records (rule W6).
        roles: Vec<DvCodedText>,
    },
    /// The lapse of an inactive claim: the engine clears the owner of an
    /// `available` task the deployment's claim time has passed on, which
    /// the history records as `released` with `source` `system`.
    Lapse,
    /// `reassign`: as `assign`, for a task that has an owner.
    Reassign {
        /// The new owner.
        party: PartyProxy,
        /// Whether it matches the task's `PERFORMER_SPEC`.
        matches: Match,
        /// The roles it was matched by, which the `ALLOCATION_EVENT`
        /// records (rule W6).
        roles: Vec<DvCodedText>,
    },
}

impl Operation {
    /// Returns the operation's `ALLOCATION_KIND`.
    #[must_use]
    pub fn kind(&self) -> AllocationKind {
        match self {
            Self::Claim(_) => AllocationKind::Claimed,
            Self::Release | Self::Lapse => AllocationKind::Released,
            Self::Assign { .. } => AllocationKind::Assigned,
            Self::Reassign { .. } => AllocationKind::Reassigned,
        }
    }
}

/// The task execution an operation applies to, as allocation reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target<'a> {
    /// The item and the facts the lifecycle table reads.
    pub item: Item,
    /// The task execution's state.
    pub state: &'a TaskState,
    /// The task execution's owner.
    pub owner: Option<&'a PartyProxy>,
}

/// An operation the draft refuses ("Worklist operations", "Refused when").
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// Only a task execution has an owner.
    #[error("only a task execution is allocated")]
    NotATask,
    /// The state is outside the `TASK_STATE` set.
    #[error("{0:?} is not a TASK_STATE")]
    NotAState(String),
    /// The engine claims, releases or reassigns only through `assign`
    /// (never-list rule 4).
    #[error("the engine allocates a task only by an assignment rule through assign")]
    EngineAllocates,
    /// A lapse made by anyone but the engine.
    #[error("only the engine lapses a claim")]
    LapseByEngine,
    /// `claim` of a task that is not `available`.
    #[error("a task in {} is not claimed", .0.as_str())]
    NotAvailable(TaskState),
    /// `release` of a task that is not `available`, `underway` or
    /// `suspended`.
    #[error("a task in {} is not released", .0.as_str())]
    NotReleasable(TaskState),
    /// `assign` or `reassign` of a terminal task.
    #[error("a task in {} is terminal", .0.as_str())]
    Terminal(TaskState),
    /// `claim` or `assign` of a task that has an owner.
    #[error("the task has an owner")]
    Owned,
    /// `release` of an `available` task, or `reassign` of a task, that has
    /// no owner.
    #[error("the task has no owner")]
    Unowned,
    /// `reassign` to the task's owner.
    #[error("the party already owns the task")]
    SameOwner,
    /// The party does not match the task's `PERFORMER_SPEC`.
    #[error("the party does not match the task's PERFORMER_SPEC")]
    NoMatch,
    /// The caller is neither the owner nor holds the right the operation
    /// asks for.
    #[error("the caller is not entitled to {}", .0.as_str())]
    NotEntitled(AllocationKind),
    /// `release` of a dispatch, decision or sub-plan task the engine
    /// commenced.
    #[error("a started task of a system is not released")]
    EngineCommenced,
    /// The lifecycle table refuses the `release` move.
    #[error("the release transition is refused")]
    Lifecycle(#[source] lifecycle::Refusal),
}

/// What an allocation changes: the owner, and the state for `release` of
/// an `underway` or `suspended` task, and nothing else (rule W2).
#[derive(Debug, Clone, PartialEq)]
pub struct Allocation {
    kind: AllocationKind,
    owner: Option<PartyProxy>,
    previous: Option<PartyProxy>,
    moved: Option<TaskState>,
    owner_roles: Vec<DvCodedText>,
    source: EventSource,
    actor: Option<PartyProxy>,
}

impl Allocation {
    /// Returns the allocation's kind.
    #[must_use]
    pub fn kind(&self) -> &AllocationKind {
        &self.kind
    }

    /// Returns the task's owner after the allocation; `None` once released.
    #[must_use]
    pub fn owner(&self) -> Option<&PartyProxy> {
        self.owner.as_ref()
    }

    /// Returns the owner before the allocation.
    #[must_use]
    pub fn previous(&self) -> Option<&PartyProxy> {
        self.previous.as_ref()
    }

    /// Returns the `release` transition's new state, for `release` of an
    /// `underway` or `suspended` task; `None` when the state stays.
    #[must_use]
    pub fn moved(&self) -> Option<&TaskState> {
        self.moved.as_ref()
    }

    /// Applies the allocation to `task` at the engine time `time` and
    /// returns the task as it becomes with its events: the
    /// `ALLOCATION_EVENT` of the owner, then for a started task's
    /// `release` the `TASK_TRANSITION_EVENT` of its state.
    ///
    /// # Errors
    ///
    /// Returns the [`EventRefusal`] of an event the history model refuses.
    pub fn record(
        &self,
        task: &TaskExecution,
        time: &Iso8601DateTime,
    ) -> Result<(TaskExecution, Vec<Pending>), EventRefusal> {
        let header = Header::at(
            time.clone(),
            Attribution::new(self.source.clone(), self.actor.clone())?,
        );
        let mut owned = task.clone();
        owned.owner = self.owner.clone().map(Box::new);
        let mut events = vec![history::event(
            header.clone(),
            Verb::Allocation {
                kind: self.kind.clone(),
                owner_roles: self.owner_roles.clone(),
            },
            Delta::of(Some(task), &owned)?,
        )?];
        let Some(to) = &self.moved else {
            return Ok((owned, events));
        };
        let mut moved = owned.clone();
        moved.state = to.clone();
        events.push(
            Moved::checked(TaskTransition::Release, to.clone()).event(header, &owned, &moved)?,
        );
        Ok((moved, events))
    }
}

/// Checks one allocation operation by `caller` on `target` and returns the
/// allocation it makes.
///
/// # Errors
///
/// Returns the [`Refusal`] of the first check that fails: the item is a
/// task in a `TASK_STATE`, the never-list allows the engine the operation,
/// then the operation's own refusals in the order of the draft's "Refused
/// when" column.
pub fn allocate(
    caller: &Caller,
    target: Target<'_>,
    operation: Operation,
) -> Result<Allocation, Refusal> {
    let Item::Task(task) = target.item else {
        return Err(Refusal::NotATask);
    };
    if let TaskState::Other(state) = target.state {
        return Err(Refusal::NotAState(state.clone()));
    }
    let outcome = lifecycle::outcome(target.state).map_err(Refusal::Lifecycle)?;
    // NOTE: PROC 2.0.0 draft, "The never-list" rule 4: the engine allocates only by a
    // deployment's assignment rule applied through `assign`.
    if *caller == Caller::Engine
        && !matches!(operation, Operation::Assign { .. } | Operation::Lapse)
    {
        return Err(Refusal::EngineAllocates);
    }
    if *caller != Caller::Engine && operation == Operation::Lapse {
        return Err(Refusal::LapseByEngine);
    }
    let kind = operation.kind();
    let previous = target.owner.cloned();
    let owner_roles = match &operation {
        Operation::Assign { roles, .. } | Operation::Reassign { roles, .. } => roles.clone(),
        _ => Vec::new(),
    };
    let (owner, moved) = match operation {
        Operation::Claim(matches) => {
            if *target.state != TaskState::Available {
                return Err(Refusal::NotAvailable(target.state.clone()));
            }
            if target.owner.is_some() {
                return Err(Refusal::Owned);
            }
            if matches == Match::DoesNotMatch {
                return Err(Refusal::NoMatch);
            }
            (caller.party().cloned(), None)
        }
        Operation::Release => {
            let started = matches!(target.state, TaskState::Underway | TaskState::Suspended);
            if !started && *target.state != TaskState::Available {
                return Err(Refusal::NotReleasable(target.state.clone()));
            }
            if started && task.worked_by == WorkedBy::System {
                return Err(Refusal::EngineCommenced);
            }
            let owns = target.owner.is_some() && target.owner == caller.party();
            if !owns && !caller.rights().reassign {
                return Err(Refusal::NotEntitled(kind));
            }
            // NOTE: PROC 2.0.0 draft, "Task lifecycle, Transitions": releasing an available
            // task clears its owner, so an available task with none has nothing to release.
            if !started && target.owner.is_none() {
                return Err(Refusal::Unowned);
            }
            let moved = started
                .then(|| {
                    lifecycle::transition(
                        target.item,
                        target.state,
                        &TaskTransition::Release,
                        &Cause::Performer,
                    )
                })
                .transpose()
                .map_err(Refusal::Lifecycle)?;
            (None, moved)
        }
        // NOTE: docs/architecture.md section 7.7: the never-list forbids the engine a claim or an
        // assignment and moving a started task, and a lapse does neither.
        Operation::Lapse => {
            if *target.state != TaskState::Available {
                return Err(Refusal::NotReleasable(target.state.clone()));
            }
            if target.owner.is_none() {
                return Err(Refusal::Unowned);
            }
            (None, None)
        }
        Operation::Assign { party, matches, .. } => {
            assignable(caller, target, outcome, matches, &kind)?;
            if target.owner.is_some() {
                return Err(Refusal::Owned);
            }
            (Some(party), None)
        }
        Operation::Reassign { party, matches, .. } => {
            assignable(caller, target, outcome, matches, &kind)?;
            match target.owner {
                None => return Err(Refusal::Unowned),
                Some(owner) if *owner == party => return Err(Refusal::SameOwner),
                Some(_) => {}
            }
            (Some(party), None)
        }
    };
    Ok(Allocation {
        kind,
        owner,
        previous,
        moved,
        owner_roles,
        source: caller.source(),
        actor: caller.party().cloned(),
    })
}

/// The checks `assign` and `reassign` share: the task is not terminal, the
/// caller may assign, and the party matches the task's `PERFORMER_SPEC`.
fn assignable(
    caller: &Caller,
    target: Target<'_>,
    outcome: Outcome,
    matches: Match,
    kind: &AllocationKind,
) -> Result<(), Refusal> {
    if outcome.is_terminal() {
        return Err(Refusal::Terminal(target.state.clone()));
    }
    if *caller != Caller::Engine && !caller.rights().assign {
        return Err(Refusal::NotEntitled(kind.clone()));
    }
    if matches == Match::DoesNotMatch {
        return Err(Refusal::NoMatch);
    }
    Ok(())
}

/// Whether a party holding `roles` matches `spec`: any party when the task
/// names none. A spec naming a `party` expression matches no one, since
/// FerroTASK evaluates none.
#[must_use]
pub fn matches(spec: Option<&PerformerSpec>, roles: &[DvCodedText]) -> Match {
    let poster = Poster {
        roles,
        function: None,
        location: None,
        organisation: None,
        party: None,
    };
    if spec.is_none_or(|spec| events::admits(spec, &poster, None)) {
        Match::Matches
    } else {
        Match::DoesNotMatch
    }
}
