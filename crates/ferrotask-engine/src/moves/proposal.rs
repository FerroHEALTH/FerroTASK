// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `PROPOSAL` of the PROC 2.0.0 draft (`PROPOSAL` class, and the
//! operations `confirm_move` and `reject_move`).
//!
//! [`propose`] makes a pending proposal for an engine move derived from
//! patient data, refusing a second one while one is pending and a rejected
//! one again until a variable of its basis changes. [`confirm`] applies the
//! move as the deciding person's act: the task move it gives is checked
//! against the lifecycle table with [`Cause::Confirmed`], and the
//! [`Attribution`] names the person and the proposal for the move's own
//! `TASK_TRANSITION_EVENT`. [`reject`] leaves the target as it is, except
//! that a `data_absent` proposal settles its task by `cancel`, or `abandon`
//! for a required task ("Availability"). [`withdraw`] is the engine's end
//! of a proposal whose basis no longer gives the move or whose target ended.

use std::fmt;

use serde::Deserialize as _;

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::decision_call::DecisionCall;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::proposal_state::ProposalState;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::history::{self, EventRefusal, Header, Pending};
use crate::lifecycle::{self, Cause, EngineMove, Item, Necessity, Refusal};
use crate::moves::{Move, Stamp};

/// The target of a proposal as it stands when a step is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A task execution.
    Task {
        /// The facts of the task the never-list reads.
        item: Item,
        /// Its current state.
        state: TaskState,
        /// The engine move the proposal stands for; absent for `data_absent`.
        engine: Option<EngineMove>,
        /// Whether the task is required, which a `data_absent` rejection reads.
        necessity: Necessity,
    },
    /// A group, choice group or task plan execution, whose move the
    /// executor applies.
    Scope,
}

/// What the engine asks to propose.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The new proposal's identifier.
    pub uid: HierObjectId,
    /// The work plan execution.
    pub work_plan_execution: HierObjectId,
    /// The item execution or task plan execution the move applies to.
    pub target: HierObjectId,
    /// The kind of move.
    pub kind: ProposalKind,
    /// What raised the move: the holder's `id`, `/` and the attribute path
    /// within it, such as `assess/exit/events/0`.
    pub source: String,
    /// For a move of a task, the verb it would apply.
    pub transition: Option<TaskTransition>,
    /// For a choice, the branch it would choose.
    pub branch_id: Option<String>,
    /// For `priority`, the priority it would set.
    pub priority: Option<TerminologyCode>,
    /// For `dispatch`, the call's inputs as evaluated now, which a
    /// confirmation sends unchanged.
    pub arguments: Option<Vec<ParameterValue>>,
    /// The names of the patient-derived variables the move rests on.
    pub basis: Vec<String>,
    /// The `uid` of each `EVALUATION_RESULT` a variable of the basis was set
    /// from ([`results`]).
    pub results: Vec<HierObjectId>,
}

/// The latest earlier proposal for the same move of the same target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prior {
    /// There is none, or it was confirmed or withdrawn.
    None,
    /// It is pending.
    Pending,
    /// It was rejected, and a variable of its basis has changed since.
    RejectedBasisChanged,
    /// It was rejected, and no variable of its basis has changed since.
    RejectedBasisUnchanged,
}

/// Who asks to decide a proposal ("Who may decide a proposal").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decider {
    /// A party that matches the `PERFORMER_SPEC` of the target task, or of
    /// the task plan of a group, choice or plan.
    Performer,
    /// A party that holds the deployment's role for confirming automated
    /// moves.
    ConfirmingRole,
    /// Any other party.
    Unentitled,
}

/// Why the engine withdraws a pending proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withdrawal {
    /// The basis no longer gives the move: the condition no longer holds,
    /// or for `data_absent` the data was recorded and the condition became
    /// true.
    BasisGone,
    /// The target ended.
    TargetEnded,
}

impl Withdrawal {
    /// Returns the fixed, non-clinical comment the withdrawal event carries.
    #[must_use]
    pub const fn comment(self) -> &'static str {
        match self {
            Self::BasisGone => "the basis no longer gives the move",
            Self::TargetEnded => "the target ended",
        }
    }
}

/// What the person's decision applies.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// A move of the target task.
    Task(Move),
    /// The choice of a branch of the target choice group.
    Choose(String),
    /// The priority the target task takes.
    Priority(TerminologyCode),
    /// The dispatch of the target task with the proposal's `arguments`,
    /// which the dispatch lane sends as the person's act.
    Dispatch(Move),
    /// The move of a group, choice or plan the executor applies.
    Scope,
}

/// The attribution of the move a confirmation applies, for its own event:
/// `source` `performer`, the person as `actor` and the proposal's `uid`.
/// Its `Debug` rendering names no person.
#[derive(Clone, PartialEq)]
pub struct Attribution {
    /// The confirming person.
    pub actor: PartyProxy,
    /// The proposal whose confirmation the move is.
    pub proposal: HierObjectId,
}

impl fmt::Debug for Attribution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attribution")
            .field("proposal", &self.proposal)
            .finish_non_exhaustive()
    }
}

impl Attribution {
    /// The source a confirmed move is recorded with.
    pub const SOURCE: EventSource = EventSource::Performer;
}

/// A proposal made, with its `proposal_made` event.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// The pending proposal.
    pub proposal: Proposal,
    /// The event that creates it.
    pub event: Pending,
}

/// A proposal decided or withdrawn. Its `Debug` rendering names no person
/// and no argument's value.
#[derive(Clone, PartialEq)]
pub struct Decided {
    /// The proposal in its new state.
    pub proposal: Proposal,
    /// The event that decides or withdraws it.
    pub event: Pending,
    /// What the step applies; `None` when it leaves the target unchanged.
    pub act: Option<Act>,
    /// For a confirmation, the attribution of the move.
    pub attribution: Option<Attribution>,
}

impl fmt::Debug for Decided {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decided")
            .field("proposal", &self.proposal.uid)
            .field("kind", &self.proposal.kind)
            .field("state", &self.proposal.state)
            .field("act", &self.act)
            .field("attribution", &self.attribution)
            .finish_non_exhaustive()
    }
}

/// A step on a proposal that is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProposalRefusal {
    /// The kind is outside the `PROPOSAL_KIND` set.
    #[error("{0:?} is not a PROPOSAL_KIND")]
    NotAKind(String),
    /// The state is outside the `PROPOSAL_STATE` set.
    #[error("{0:?} is not a PROPOSAL_STATE")]
    NotAState(String),
    /// `branch_id` is present on a kind other than `choice`, or absent on a
    /// `choice` (`Inv_choice_branch`).
    #[error("a branch_id is given if and only if the kind is choice")]
    BranchMismatch,
    /// `arguments` is present on a kind other than `dispatch`, or absent on
    /// a `dispatch` (`Inv_dispatch_arguments`).
    #[error("arguments are given if and only if the kind is dispatch")]
    ArgumentsMismatch,
    /// `priority` is present on a kind other than `priority`, or absent on
    /// a `priority` (`Inv_priority_value`).
    #[error("a priority is given if and only if the kind is priority")]
    PriorityMismatch,
    /// The verb does not fit the kind: `enable` asks for `enable`,
    /// `data_absent` and `choice` for none.
    #[error("the transition does not fit the proposal's kind")]
    TransitionMismatch,
    /// A task move needs a task target and the engine move it stands for.
    #[error("the proposal's target does not fit its move")]
    TargetMismatch,
    /// A proposal for the same move of the target is pending.
    #[error("a proposal for the same move is pending")]
    AlreadyPending,
    /// The same move was rejected and no variable of its basis changed.
    #[error("the same move was rejected and its basis has not changed")]
    RejectedUnchanged,
    /// The proposal is no longer `pending`.
    #[error("the proposal is {}, not pending", .0.as_str())]
    NotPending(ProposalState),
    /// The caller may not decide the proposal.
    #[error("the caller may not decide the proposal")]
    NotEntitled,
    /// The lifecycle table refuses the move in the target's state.
    #[error("the move is not allowed in the target's state")]
    Lifecycle(#[source] Refusal),
    /// The history model refuses the proposal's event.
    #[error(transparent)]
    Event(#[from] EventRefusal),
}

/// Makes a pending proposal for `candidate` on `target`, given the latest
/// earlier proposal for the same move.
///
/// # Errors
///
/// Returns a [`ProposalRefusal`] for a kind outside its set, a branch or
/// verb that does not fit the kind, a target that does not fit the move, a
/// move the lifecycle table would refuse once confirmed, a pending proposal
/// for the same move, or a rejected one whose basis has not changed.
pub fn propose(
    candidate: Candidate,
    target: &Target,
    prior: Prior,
    stamp: Stamp<'_>,
) -> Result<Made, ProposalRefusal> {
    if let ProposalKind::Other(kind) = &candidate.kind {
        return Err(ProposalRefusal::NotAKind(kind.clone()));
    }
    if (candidate.kind == ProposalKind::Choice) != candidate.branch_id.is_some() {
        return Err(ProposalRefusal::BranchMismatch);
    }
    if (candidate.kind == ProposalKind::Dispatch) != candidate.arguments.is_some() {
        return Err(ProposalRefusal::ArgumentsMismatch);
    }
    act(
        &candidate.kind,
        (
            candidate.transition.as_ref(),
            candidate.branch_id.as_deref(),
            candidate.priority.as_ref(),
        ),
        target,
    )?;
    match prior {
        Prior::Pending => return Err(ProposalRefusal::AlreadyPending),
        Prior::RejectedBasisUnchanged => return Err(ProposalRefusal::RejectedUnchanged),
        Prior::None | Prior::RejectedBasisChanged => {}
    }
    let source = if candidate.kind == ProposalKind::Trigger {
        EventSource::StateTrigger
    } else {
        EventSource::System
    };
    let proposal = Proposal {
        uid: candidate.uid,
        work_plan_execution: candidate.work_plan_execution,
        target: candidate.target,
        kind: candidate.kind,
        source: candidate.source,
        transition: candidate.transition,
        branch_id: candidate.branch_id,
        priority: candidate.priority.map(Box::new),
        arguments: candidate.arguments,
        basis: (!candidate.basis.is_empty()).then_some(candidate.basis),
        results: (!candidate.results.is_empty()).then_some(candidate.results),
        state: ProposalState::Pending,
        created_time: stamp.time(),
        decided_time: None,
        decided_by: None,
    };
    let event = event(None, &proposal, source, None, None, stamp)?;
    Ok(Made { proposal, event })
}

/// The `uid` of each `EVALUATION_RESULT` a variable of `basis` was set
/// from, as `values` hold it.
///
/// A decision call of `plan` or of one of `definitions` sets a variable from
/// a result through its `output_map`, or populates an `EXTERNAL_VARIABLE`,
/// and keeps the result's `uid` in its `result_variable` when it names one.
#[must_use]
pub fn results(
    plan: &WorkPlan,
    definitions: &[TaskDefinition],
    basis: &[String],
    values: &[ContextValue],
) -> Vec<HierObjectId> {
    let tasks = crate::items::of(plan)
        .into_iter()
        .filter_map(|item| match item {
            PlanItem::DecisionTask(task) => task.call.as_deref(),
            _ => None,
        })
        .chain(
            definitions
                .iter()
                .filter_map(|definition| match definition.call.as_deref() {
                    Some(Call::DecisionCall(call)) => Some(call),
                    _ => None,
                }),
        )
        .map(|call| (call, outputs(call)));
    let populating = plan
        .context
        .iter()
        .flatten()
        .filter_map(|variable| match variable {
            ContextVariable::ExternalVariable(external) => match &external.populating_call {
                Call::DecisionCall(call) => Some((call, vec![external.name.as_str()])),
                _ => None,
            },
            _ => None,
        });
    let mut results: Vec<HierObjectId> = Vec::new();
    for (call, sets) in tasks.chain(populating) {
        let Some(holder) = &call.result_variable else {
            continue;
        };
        if !sets
            .iter()
            .any(|name| basis.iter().any(|read| read == name))
        {
            continue;
        }
        let held = values
            .iter()
            .filter(|value| &value.variable == holder)
            .filter_map(|value| value.value.as_deref())
            // NOTE: no specification governs this: our own design; a value the engine did not write as a uid names no result, so it is left out.
            .filter_map(|json| HierObjectId::deserialize(json).ok());
        for uid in held {
            if !results.contains(&uid) {
                results.push(uid);
            }
        }
    }
    results
}

/// The variables a decision call's `output_map` binds.
fn outputs(call: &DecisionCall) -> Vec<&str> {
    call.output_map
        .iter()
        .flatten()
        .filter_map(|mapping| mapping.variable.as_deref())
        .collect()
}

/// Confirms `proposal` by `actor`, who asks as `decider`, with its target
/// as it now stands (`confirm_move`).
///
/// # Errors
///
/// Returns [`ProposalRefusal::NotPending`] for a proposal that is no longer
/// pending, [`ProposalRefusal::NotEntitled`] for a caller who may not
/// decide it, and [`ProposalRefusal::Lifecycle`] when the move is no longer
/// allowed in the target's state.
pub fn confirm(
    proposal: &Proposal,
    decider: Decider,
    actor: PartyProxy,
    target: &Target,
    stamp: Stamp<'_>,
) -> Result<Decided, ProposalRefusal> {
    entitled(proposal, decider)?;
    let act = act(
        &proposal.kind,
        (
            proposal.transition.as_ref(),
            proposal.branch_id.as_deref(),
            proposal.priority.as_deref(),
        ),
        target,
    )?;
    let confirmed = decide(
        proposal,
        ProposalState::Confirmed,
        Some(actor.clone()),
        stamp,
    );
    let event = event(
        Some(proposal),
        &confirmed,
        EventSource::Performer,
        Some(actor.clone()),
        None,
        stamp,
    )?;
    Ok(Decided {
        attribution: Some(Attribution {
            actor,
            proposal: confirmed.uid.clone(),
        }),
        proposal: confirmed,
        event,
        act: Some(act),
    })
}

/// Rejects `proposal` by `actor`, who asks as `decider`, with an optional
/// coded `reason` (`reject_move`).
///
/// # Errors
///
/// Returns [`ProposalRefusal::NotPending`], [`ProposalRefusal::NotEntitled`]
/// as [`confirm`] does, [`ProposalRefusal::TargetMismatch`] for a
/// `data_absent` proposal whose target is no task, and
/// [`ProposalRefusal::Lifecycle`] when its settlement is not allowed in the
/// task's state.
pub fn reject(
    proposal: &Proposal,
    decider: Decider,
    actor: PartyProxy,
    reason: Option<DvCodedText>,
    target: &Target,
    stamp: Stamp<'_>,
) -> Result<Decided, ProposalRefusal> {
    entitled(proposal, decider)?;
    let act = if proposal.kind == ProposalKind::DataAbsent {
        let Target::Task {
            item,
            state,
            necessity,
            ..
        } = target
        else {
            return Err(ProposalRefusal::TargetMismatch);
        };
        // NOTE: PROC 2.0.0 draft, "Availability": rejecting a data_absent proposal applies cancel,
        // or abandon for a required task.
        let verb = match necessity {
            Necessity::Required => TaskTransition::Abandon,
            Necessity::Optional => TaskTransition::Cancel,
        };
        Some(Act::Task(task_move(*item, state, verb, Cause::Performer)?))
    } else {
        None
    };
    let rejected = decide(
        proposal,
        ProposalState::Rejected,
        Some(actor.clone()),
        stamp,
    );
    let event = event(
        Some(proposal),
        &rejected,
        EventSource::Performer,
        Some(actor),
        reason,
        stamp,
    )?;
    Ok(Decided {
        proposal: rejected,
        event,
        act,
        attribution: None,
    })
}

/// Withdraws a pending `proposal` for `why`.
///
/// # Errors
///
/// Returns [`ProposalRefusal::NotPending`] for a proposal that is no longer
/// pending.
pub fn withdraw(
    proposal: &Proposal,
    why: Withdrawal,
    stamp: Stamp<'_>,
) -> Result<Decided, ProposalRefusal> {
    pending(proposal)?;
    let decided = decide(proposal, ProposalState::Withdrawn, None, stamp);
    let header =
        Header::at(stamp.time(), history::Attribution::system()).with_comment(why.comment());
    let event = history::changed(header, proposal, &decided)?;
    Ok(Decided {
        proposal: decided,
        event,
        act: None,
        attribution: None,
    })
}

/// Checks the move a proposal of `kind` stands for against `target`, and
/// returns what confirming it applies.
fn act(
    kind: &ProposalKind,
    (transition, branch_id, priority): (
        Option<&TaskTransition>,
        Option<&str>,
        Option<&TerminologyCode>,
    ),
    target: &Target,
) -> Result<Act, ProposalRefusal> {
    // NOTE: PROC 2.0.0 draft, PROPOSAL, Inv_priority_value: kind priority if and only if priority present.
    if (*kind == ProposalKind::Priority) != priority.is_some() {
        return Err(ProposalRefusal::PriorityMismatch);
    }
    match (kind, transition) {
        (ProposalKind::Other(kind), _) => Err(ProposalRefusal::NotAKind(kind.clone())),
        (ProposalKind::Priority, None) => match (target, priority) {
            (Target::Task { .. }, Some(priority)) => Ok(Act::Priority(priority.clone())),
            _ => Err(ProposalRefusal::TargetMismatch),
        },
        (ProposalKind::Choice, None) => branch_id
            .map(|branch| Act::Choose(branch.to_owned()))
            .ok_or(ProposalRefusal::BranchMismatch),
        // NOTE: PROC 2.0.0 draft, "Availability": confirming a data_absent proposal applies
        // start_early whatever start.override says, as the performer's act.
        (ProposalKind::DataAbsent, None) => {
            let Target::Task { item, state, .. } = target else {
                return Err(ProposalRefusal::TargetMismatch);
            };
            Ok(Act::Task(task_move(
                *item,
                state,
                TaskTransition::StartEarly,
                Cause::Performer,
            )?))
        }
        (ProposalKind::Exit | ProposalKind::Trigger | ProposalKind::DecisionMove, None) => {
            match target {
                Target::Scope => Ok(Act::Scope),
                Target::Task { .. } => Err(ProposalRefusal::TargetMismatch),
            }
        }
        (
            ProposalKind::Enable
            | ProposalKind::Exit
            | ProposalKind::Trigger
            | ProposalKind::DecisionMove
            | ProposalKind::Dispatch,
            Some(verb),
        ) => {
            if (*kind == ProposalKind::Enable) != (*verb == TaskTransition::Enable) {
                return Err(ProposalRefusal::TransitionMismatch);
            }
            let Target::Task {
                item,
                state,
                engine: Some(engine),
                ..
            } = target
            else {
                return Err(ProposalRefusal::TargetMismatch);
            };
            let step = task_move(*item, state, verb.clone(), Cause::Confirmed(engine.clone()))?;
            Ok(if *kind == ProposalKind::Dispatch {
                Act::Dispatch(step)
            } else {
                Act::Task(step)
            })
        }
        (ProposalKind::Enable | ProposalKind::Choice | ProposalKind::DataAbsent, _)
        | (ProposalKind::Priority, Some(_))
        | (ProposalKind::Dispatch, None) => Err(ProposalRefusal::TransitionMismatch),
    }
}

fn task_move(
    item: Item,
    state: &TaskState,
    verb: TaskTransition,
    cause: Cause,
) -> Result<Move, ProposalRefusal> {
    let to =
        lifecycle::transition(item, state, &verb, &cause).map_err(ProposalRefusal::Lifecycle)?;
    Ok(Move { verb, to, cause })
}

fn pending(proposal: &Proposal) -> Result<(), ProposalRefusal> {
    match &proposal.state {
        ProposalState::Pending => Ok(()),
        ProposalState::Other(state) => Err(ProposalRefusal::NotAState(state.clone())),
        state => Err(ProposalRefusal::NotPending(state.clone())),
    }
}

fn entitled(proposal: &Proposal, decider: Decider) -> Result<(), ProposalRefusal> {
    pending(proposal)?;
    if decider == Decider::Unentitled {
        return Err(ProposalRefusal::NotEntitled);
    }
    Ok(())
}

fn decide(
    proposal: &Proposal,
    state: ProposalState,
    by: Option<PartyProxy>,
    stamp: Stamp<'_>,
) -> Proposal {
    Proposal {
        state,
        decided_time: Some(Box::new(stamp.time())),
        decided_by: by.map(Box::new),
        ..proposal.clone()
    }
}

fn event(
    before: Option<&Proposal>,
    after: &Proposal,
    source: EventSource,
    actor: Option<PartyProxy>,
    reason: Option<DvCodedText>,
    stamp: Stamp<'_>,
) -> Result<Pending, EventRefusal> {
    let header = Header::at(stamp.time(), history::Attribution::new(source, actor)?);
    let header = match reason {
        Some(reason) => header.with_reason(reason),
        None => header,
    };
    history::record(header, before, after)?.ok_or(EventRefusal::Unchanged)
}
