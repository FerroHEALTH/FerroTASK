// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Engine moves that wait for a person (PROC 2.0.0 draft, "Engine moves,
//! confirmation and the never-list", `PROPOSAL`, `HOLD` and "Interruption
//! of underway work"): the confirmation rule at load, each proposal
//! transition and withdrawal cause, each way a hold ends, and the
//! never-list rules a proposal or a hold meets.

use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::execution::{Caller, Source};
use ferrotask_engine::lifecycle::{
    Cause, Commits, EngineMove, Item, Necessity, NeverRule, Refusal, Task, WorkedBy, transition,
};
use ferrotask_engine::moves::confirmation::{Effect, PolicyRefusal, Unconfirmed, admit, effect};
use ferrotask_engine::moves::hold::{
    self, Answerer, ExecutionEnd, HoldRefusal, Interruption, Subject,
};
use ferrotask_engine::moves::proposal::{
    self, Act, Attribution, Candidate, Decider, Prior, ProposalRefusal, Target, Withdrawal,
};
use ferrotask_engine::moves::{Move, Stamp};
use ferrotask_engine::temporal::Duration;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::proposal_state::ProposalState;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::json;

const PERSON: Task = Task {
    worked_by: WorkedBy::Person,
    commits: Commits::ToEhr,
};

const SYSTEM_EHR: Task = Task {
    worked_by: WorkedBy::System,
    commits: Commits::ToEhr,
};

fn id(value: &str) -> HierObjectId {
    serde_json::from_value(json!({"_type": "HIER_OBJECT_ID", "value": value})).unwrap()
}

fn ended_by(end: ExecutionEnd, source: Source) -> Interruption {
    Interruption::ExecutionEnd {
        end,
        by: Caller {
            source,
            actor: person(),
        },
    }
}

fn person() -> PartyProxy {
    serde_json::from_value(json!({"_type": "PARTY_SELF"})).unwrap()
}

fn reason() -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT",
        "value": "not indicated",
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at1"
        }
    }))
    .unwrap()
}

fn at(text: &str) -> ZonedDateTime {
    text.parse::<Timestamp>().unwrap().in_tz("UTC").unwrap()
}

fn stamp(sequence: i64, now: &ZonedDateTime) -> Stamp<'_> {
    Stamp { sequence, now }
}

fn candidate(kind: ProposalKind, transition: Option<TaskTransition>) -> Candidate {
    let branch_id = (kind == ProposalKind::Choice).then(|| "b2".to_owned());
    Candidate {
        uid: id("7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60"),
        work_plan_execution: id("2a6b9c1d-3e4f-4a5b-8c7d-9e0f1a2b3c4d"),
        target: id("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e10"),
        kind,
        transition,
        branch_id,
        basis: vec!["systolic_pressure".to_owned()],
    }
}

fn task(item: Task, state: TaskState, engine: Option<EngineMove>) -> Target {
    Target::Task {
        item: Item::Task(item),
        state,
        engine,
        necessity: Necessity::Optional,
    }
}

fn planned_enable() -> Target {
    task(PERSON, TaskState::Planned, Some(EngineMove::Availability))
}

fn pending(kind: ProposalKind, transition: Option<TaskTransition>, target: &Target) -> Proposal {
    let now = at("2027-01-04T12:00:00Z");
    proposal::propose(
        candidate(kind, transition),
        target,
        Prior::None,
        stamp(4, &now),
    )
    .unwrap()
    .proposal
}

fn enable() -> Proposal {
    pending(
        ProposalKind::Enable,
        Some(TaskTransition::Enable),
        &planned_enable(),
    )
}

// Confirmation at load.

#[test]
fn a_move_from_workflow_facts_takes_effect_at_once() {
    assert_eq!(
        Ok(Effect::AtOnce),
        effect(&ConfirmationPolicy::Required, Origin::Workflow)
    );
}

#[test]
fn a_patient_derived_move_is_proposed_by_default() {
    assert_eq!(
        Ok(Effect::Propose),
        effect(&ConfirmationPolicy::Required, Origin::Patient)
    );
}

#[test]
fn a_patient_derived_move_under_none_takes_effect_at_once() {
    assert_eq!(
        Ok(Effect::AtOnce),
        effect(&ConfirmationPolicy::None, Origin::Patient)
    );
}

#[test]
fn a_policy_outside_its_set_is_refused() {
    assert_eq!(
        Err(PolicyRefusal::NotAPolicy("sometimes".to_owned())),
        effect(
            &ConfirmationPolicy::Other("sometimes".to_owned()),
            Origin::Workflow
        )
    );
}

#[test]
fn none_on_a_patient_derived_move_is_refused_where_the_deployment_does_not_allow_it() {
    assert_eq!(
        Err(PolicyRefusal::UnconfirmedPatientMove),
        admit(
            &ConfirmationPolicy::None,
            Origin::Patient,
            Unconfirmed::Refused
        )
    );
}

#[test]
fn none_on_a_patient_derived_move_loads_where_the_deployment_allows_it() {
    assert_eq!(
        Ok(Effect::AtOnce),
        admit(
            &ConfirmationPolicy::None,
            Origin::Patient,
            Unconfirmed::Allowed
        )
    );
}

#[test]
fn none_on_a_workflow_move_loads_under_any_deployment() {
    assert_eq!(
        Ok(Effect::AtOnce),
        admit(
            &ConfirmationPolicy::None,
            Origin::Workflow,
            Unconfirmed::Refused
        )
    );
}

#[test]
fn a_deployment_refuses_unconfirmed_patient_moves_unless_set() {
    assert_eq!(Unconfirmed::Refused, Unconfirmed::default());
}

// Making a proposal.

#[test]
fn a_proposal_is_made_pending_with_its_event() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::None,
        stamp(4, &now),
    )
    .unwrap();
    assert_eq!(ProposalState::Pending, made.proposal.state);
    assert_eq!("2027-01-04T12:00:00Z", made.proposal.created_time.value);
    assert_eq!(None, made.proposal.decided_time);
    assert_eq!(None, made.proposal.decided_by);
    assert_eq!(
        Some(vec!["systolic_pressure".to_owned()]),
        made.proposal.basis
    );
    assert_eq!(StructureEventKind::ProposalMade, made.event.kind);
    assert_eq!(EventSource::System, made.event.source);
    assert_eq!(None, made.event.actor);
    assert_eq!(4, made.event.sequence);
    assert_eq!(Some(made.proposal.uid.clone()), made.event.record);
    assert_eq!(
        Some(made.proposal.target.clone()),
        made.event.item_execution
    );
}

#[test]
fn a_trigger_proposal_is_recorded_from_its_state_trigger() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Trigger, Some(TaskTransition::Cancel)),
        &task(
            PERSON,
            TaskState::Available,
            Some(EngineMove::Exit(ExitOutcome::Cancelled)),
        ),
        Prior::None,
        stamp(1, &now),
    )
    .unwrap();
    assert_eq!(EventSource::StateTrigger, made.event.source);
}

#[test]
fn no_second_proposal_is_made_while_one_is_pending() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::Pending,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::AlreadyPending), refused);
}

#[test]
fn a_rejected_move_is_not_proposed_again_until_its_basis_changes() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::RejectedBasisUnchanged,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::RejectedUnchanged), refused);
}

#[test]
fn a_rejected_move_is_proposed_again_once_its_basis_changed() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::RejectedBasisChanged,
        stamp(1, &now),
    );
    assert!(made.is_ok(), "{made:?}");
}

#[test]
fn a_choice_proposal_names_a_branch() {
    let mut choice = candidate(ProposalKind::Choice, None);
    choice.branch_id = None;
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(choice, &Target::Scope, Prior::None, stamp(1, &now));
    assert_eq!(Err(ProposalRefusal::BranchMismatch), refused);
}

#[test]
fn only_a_choice_proposal_names_a_branch() {
    let mut exit = candidate(ProposalKind::Exit, None);
    exit.branch_id = Some("b1".to_owned());
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(exit, &Target::Scope, Prior::None, stamp(1, &now));
    assert_eq!(Err(ProposalRefusal::BranchMismatch), refused);
}

#[test]
fn an_enable_proposal_applies_enable_only() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::StartEarly)),
        &planned_enable(),
        Prior::None,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::TransitionMismatch), refused);
}

#[test]
fn a_proposal_kind_outside_its_set_is_refused() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Other("guess".to_owned()), None),
        &Target::Scope,
        Prior::None,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::NotAKind("guess".to_owned())), refused);
}

// Confirming.

#[test]
fn a_confirmed_proposal_is_the_confirming_persons_act() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &enable(),
        Decider::Performer,
        person(),
        &planned_enable(),
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(ProposalState::Confirmed, decided.proposal.state);
    assert_eq!(Some(Box::new(person())), decided.proposal.decided_by);
    assert_eq!(
        Some("2027-01-04T12:05:00Z"),
        decided
            .proposal
            .decided_time
            .as_deref()
            .map(|t| t.value.as_str())
    );
    assert_eq!(StructureEventKind::ProposalConfirmed, decided.event.kind);
    assert_eq!(EventSource::Performer, decided.event.source);
    assert_eq!(Some(Box::new(person())), decided.event.actor);
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::Enable,
            to: TaskState::Available,
            cause: Cause::Confirmed(EngineMove::Availability),
        })),
        decided.act
    );
    let attribution = decided.attribution.unwrap();
    assert_eq!(EventSource::Performer, Attribution::SOURCE);
    assert_eq!(person(), attribution.actor);
    assert_eq!(decided.proposal.uid, attribution.proposal);
}

#[test]
fn the_deployments_confirming_role_confirms_a_proposal() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &enable(),
        Decider::ConfirmingRole,
        person(),
        &planned_enable(),
        stamp(5, &now),
    );
    assert!(decided.is_ok(), "{decided:?}");
}

#[test]
fn a_caller_who_may_not_decide_is_refused_a_confirmation() {
    let now = at("2027-01-04T12:05:00Z");
    let refused = proposal::confirm(
        &enable(),
        Decider::Unentitled,
        person(),
        &planned_enable(),
        stamp(5, &now),
    );
    assert_eq!(Err(ProposalRefusal::NotEntitled), refused);
}

#[test]
fn a_caller_who_may_not_decide_is_refused_a_rejection() {
    let now = at("2027-01-04T12:05:00Z");
    let refused = proposal::reject(
        &enable(),
        Decider::Unentitled,
        person(),
        None,
        &planned_enable(),
        stamp(5, &now),
    );
    assert_eq!(Err(ProposalRefusal::NotEntitled), refused);
}

#[test]
fn a_decided_proposal_is_not_confirmed_again() {
    let now = at("2027-01-04T12:05:00Z");
    let confirmed = proposal::confirm(
        &enable(),
        Decider::Performer,
        person(),
        &planned_enable(),
        stamp(5, &now),
    )
    .unwrap()
    .proposal;
    let refused = proposal::confirm(
        &confirmed,
        Decider::Performer,
        person(),
        &planned_enable(),
        stamp(6, &now),
    );
    assert_eq!(
        Err(ProposalRefusal::NotPending(ProposalState::Confirmed)),
        refused
    );
}

#[test]
fn a_confirmation_is_refused_when_the_move_no_longer_fits_the_target() {
    let now = at("2027-01-04T12:05:00Z");
    let refused = proposal::confirm(
        &enable(),
        Decider::Performer,
        person(),
        &task(PERSON, TaskState::Available, Some(EngineMove::Availability)),
        stamp(5, &now),
    );
    assert!(
        matches!(
            refused,
            Err(ProposalRefusal::Lifecycle(Refusal::NoTransition { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn a_confirmed_choice_chooses_its_branch() {
    let choice = pending(ProposalKind::Choice, None, &Target::Scope);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &choice,
        Decider::Performer,
        person(),
        &Target::Scope,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(Some(Act::Choose("b2".to_owned())), decided.act);
}

#[test]
fn a_confirmed_exit_of_a_group_is_applied_by_the_executor() {
    let exit = pending(ProposalKind::Exit, None, &Target::Scope);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &exit,
        Decider::Performer,
        person(),
        &Target::Scope,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(Some(Act::Scope), decided.act);
}

#[test]
fn a_confirmed_data_absent_proposal_starts_the_task_early() {
    let target = task(PERSON, TaskState::Planned, None);
    let absent = pending(ProposalKind::DataAbsent, None, &target);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &absent,
        Decider::Performer,
        person(),
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::StartEarly,
            to: TaskState::Available,
            cause: Cause::Performer,
        })),
        decided.act
    );
}

// Rejecting.

#[test]
fn a_rejected_proposal_leaves_its_target_unchanged() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::reject(
        &enable(),
        Decider::Performer,
        person(),
        Some(reason()),
        &planned_enable(),
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(ProposalState::Rejected, decided.proposal.state);
    assert_eq!(Some(Box::new(person())), decided.proposal.decided_by);
    assert!(decided.proposal.decided_time.is_some());
    assert_eq!(StructureEventKind::ProposalRejected, decided.event.kind);
    assert_eq!(EventSource::Performer, decided.event.source);
    assert_eq!(Some(Box::new(reason())), decided.event.reason);
    assert_eq!(None, decided.act);
    assert_eq!(None, decided.attribution);
}

#[test]
fn a_rejected_data_absent_proposal_cancels_an_optional_task() {
    let target = task(PERSON, TaskState::Planned, None);
    let absent = pending(ProposalKind::DataAbsent, None, &target);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::reject(
        &absent,
        Decider::Performer,
        person(),
        None,
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::Cancel,
            to: TaskState::Cancelled,
            cause: Cause::Performer,
        })),
        decided.act
    );
}

#[test]
fn a_rejected_data_absent_proposal_abandons_a_required_task() {
    let target = Target::Task {
        item: Item::Task(PERSON),
        state: TaskState::Planned,
        engine: None,
        necessity: Necessity::Required,
    };
    let absent = pending(ProposalKind::DataAbsent, None, &target);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::reject(
        &absent,
        Decider::Performer,
        person(),
        None,
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::Abandon,
            to: TaskState::Abandoned,
            cause: Cause::Performer,
        })),
        decided.act
    );
}

// Withdrawing.

#[test]
fn a_proposal_whose_basis_no_longer_gives_the_move_is_withdrawn() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::withdraw(&enable(), Withdrawal::BasisGone, stamp(5, &now)).unwrap();
    assert_eq!(ProposalState::Withdrawn, decided.proposal.state);
    assert_eq!(None, decided.proposal.decided_by);
    assert!(decided.proposal.decided_time.is_some());
    assert_eq!(StructureEventKind::ProposalWithdrawn, decided.event.kind);
    assert_eq!(EventSource::System, decided.event.source);
    assert_eq!(None, decided.event.actor);
    assert_eq!(
        Some(Withdrawal::BasisGone.comment().to_owned()),
        decided.event.comment
    );
}

#[test]
fn a_proposal_whose_target_ended_is_withdrawn() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::withdraw(&enable(), Withdrawal::TargetEnded, stamp(5, &now)).unwrap();
    assert_eq!(ProposalState::Withdrawn, decided.proposal.state);
    assert_eq!(
        Some(Withdrawal::TargetEnded.comment().to_owned()),
        decided.event.comment
    );
}

#[test]
fn a_decided_proposal_is_not_withdrawn() {
    let now = at("2027-01-04T12:05:00Z");
    let withdrawn = proposal::withdraw(&enable(), Withdrawal::BasisGone, stamp(5, &now))
        .unwrap()
        .proposal;
    let refused = proposal::withdraw(&withdrawn, Withdrawal::TargetEnded, stamp(6, &now));
    assert_eq!(
        Err(ProposalRefusal::NotPending(ProposalState::Withdrawn)),
        refused
    );
}

// The never-list, as a proposal or a hold meets it.

#[test]
fn never_rule_1_the_engine_does_not_complete_an_ehr_task_and_a_confirmed_move_may() {
    let engine = EngineMove::DecisionEnded(
        openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus::Completed,
    );
    assert!(matches!(
        transition(
            Item::Task(SYSTEM_EHR),
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Engine(engine.clone()),
        ),
        Err(Refusal::Never {
            rule: NeverRule::CompletesEhrTask,
            ..
        })
    ));
    let target = task(SYSTEM_EHR, TaskState::Underway, Some(engine));
    let decision = pending(
        ProposalKind::DecisionMove,
        Some(TaskTransition::Finish),
        &target,
    );
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &decision,
        Decider::Performer,
        person(),
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert!(matches!(
        decided.act,
        Some(Act::Task(Move {
            to: TaskState::Completed,
            ..
        }))
    ));
}

#[test]
fn never_rule_3_no_proposal_moves_a_record_to_entered_in_error() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Exit, Some(TaskTransition::MarkInError)),
        &task(
            PERSON,
            TaskState::Available,
            Some(EngineMove::Exit(ExitOutcome::Cancelled)),
        ),
        Prior::None,
        stamp(1, &now),
    );
    assert!(
        matches!(
            refused,
            Err(ProposalRefusal::Lifecycle(Refusal::NotAdmitted { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn never_rule_5_a_confirmed_exit_does_not_end_a_persons_started_task() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Exit, Some(TaskTransition::Cancel)),
        &task(
            PERSON,
            TaskState::Underway,
            Some(EngineMove::Exit(ExitOutcome::Cancelled)),
        ),
        Prior::None,
        stamp(1, &now),
    );
    assert!(
        matches!(
            refused,
            Err(ProposalRefusal::Lifecycle(Refusal::NotAdmitted { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn never_rule_5_a_persons_started_task_ends_through_a_hold() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = open_exit(None, &now);
    let ended = hold::acknowledge(
        &opened,
        Answerer::Owner,
        person(),
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Move {
            verb: TaskTransition::Cancel,
            to: TaskState::Cancelled,
            cause: Cause::Engine(EngineMove::HoldEnded(TaskTransition::Cancel)),
        }),
        ended.applied
    );
}

#[test]
fn never_rule_7_proposal_and_hold_events_carry_no_clinical_value() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::None,
        stamp(1, &now),
    )
    .unwrap();
    let withdrawn = proposal::withdraw(&made.proposal, Withdrawal::BasisGone, stamp(2, &now))
        .unwrap()
        .event;
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        &Interruption::Join,
        stamp(3, &now),
    )
    .unwrap()
    .event;
    for event in [made.event, withdrawn, opened] {
        let text = serde_json::to_string(&event).unwrap();
        assert!(
            !text.contains("systolic_pressure"),
            "an event names its record, not its basis: {text}"
        );
        assert_eq!(None, event.code);
        assert_eq!(None, event.instant);
    }
}

// Holds.

fn subject() -> Subject {
    Subject {
        uid: id("9b8a7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d"),
        work_plan_execution: id("2a6b9c1d-3e4f-4a5b-8c7d-9e0f1a2b3c4d"),
        task_execution: id("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e10"),
    }
}

fn five_minutes() -> Duration {
    Duration::read(&Iso8601Duration {
        value: "PT5M".to_owned(),
    })
    .unwrap()
}

fn open_exit(
    hold: Option<Duration>,
    now: &ZonedDateTime,
) -> openehr_proc::draft::proc_2_0::execution::hold::Hold {
    hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        &Interruption::Exit {
            outcome: ExitOutcome::Cancelled,
            hold,
        },
        stamp(1, now),
    )
    .unwrap()
    .hold
}

#[test]
fn each_interruption_gives_its_cause_and_outcome() {
    let cases = [
        (
            Interruption::Exit {
                outcome: ExitOutcome::Cancelled,
                hold: None,
            },
            HoldCause::Exit,
            TaskTransition::Cancel,
        ),
        (
            Interruption::Exit {
                outcome: ExitOutcome::Completed,
                hold: None,
            },
            HoldCause::Exit,
            TaskTransition::Cancel,
        ),
        (
            Interruption::Exit {
                outcome: ExitOutcome::Abandoned,
                hold: None,
            },
            HoldCause::Exit,
            TaskTransition::Abandon,
        ),
        (Interruption::Join, HoldCause::Join, TaskTransition::Cancel),
        (
            Interruption::Timeout(TimeoutOutcome::Abandon),
            HoldCause::Timeout,
            TaskTransition::Abandon,
        ),
        (
            Interruption::Timeout(TimeoutOutcome::Fail),
            HoldCause::Timeout,
            TaskTransition::Fail,
        ),
        (
            ended_by(ExecutionEnd::Replace, Source::Performer),
            HoldCause::ExecutionEnd,
            TaskTransition::Cancel,
        ),
        (
            ended_by(ExecutionEnd::Cancel, Source::Performer),
            HoldCause::ExecutionEnd,
            TaskTransition::Cancel,
        ),
        (
            ended_by(ExecutionEnd::Abandon, Source::Performer),
            HoldCause::ExecutionEnd,
            TaskTransition::Abandon,
        ),
    ];
    for (interruption, cause, verb) in cases {
        assert_eq!(
            (cause, verb),
            hold::outcome(&interruption).unwrap(),
            "{interruption:?}"
        );
    }
}

#[test]
fn a_timeout_that_only_notifies_opens_no_hold() {
    assert!(matches!(
        hold::outcome(&Interruption::Timeout(TimeoutOutcome::Notify)),
        Err(HoldRefusal::NoOutcome)
    ));
}

#[test]
fn a_hold_opens_on_a_persons_started_task_with_its_event() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Suspended,
        &Interruption::Join,
        stamp(1, &now),
    )
    .unwrap();
    assert_eq!(HoldState::Open, opened.hold.state);
    assert_eq!(None, opened.hold.hold_until);
    assert_eq!(None, opened.hold.ended_time);
    assert_eq!(StructureEventKind::HoldOpened, opened.event.kind);
    assert_eq!(EventSource::System, opened.event.source);
    assert_eq!(Some(opened.hold.uid.clone()), opened.event.record);
}

#[test]
fn a_timeout_hold_is_recorded_from_its_timer() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        &Interruption::Timeout(TimeoutOutcome::Fail),
        stamp(1, &now),
    )
    .unwrap();
    assert_eq!(EventSource::Timer, opened.event.source);
}

#[test]
fn an_exit_hold_ends_by_itself_at_its_hold_after_opening() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = open_exit(Some(five_minutes()), &now);
    assert_eq!(
        Some("2027-01-04T12:05:00Z"),
        opened.hold_until.as_deref().map(|t| t.value.as_str())
    );
}

#[test]
fn a_task_a_system_works_is_not_held() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = hold::open(
        subject(),
        SYSTEM_EHR,
        &TaskState::Underway,
        &Interruption::Join,
        stamp(1, &now),
    );
    assert!(matches!(refused, Err(HoldRefusal::NotHeld)), "{refused:?}");
}

#[test]
fn a_task_nobody_started_is_not_held() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = hold::open(
        subject(),
        PERSON,
        &TaskState::Available,
        &Interruption::Join,
        stamp(1, &now),
    );
    assert!(matches!(refused, Err(HoldRefusal::NotHeld)), "{refused:?}");
}

#[test]
fn the_owner_acknowledges_a_hold_and_its_outcome_applies() {
    let now = at("2027-01-04T12:01:00Z");
    let ended = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Owner,
        person(),
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    )
    .unwrap();
    assert_eq!(HoldState::Acknowledged, ended.hold.state);
    assert!(ended.hold.ended_time.is_some());
    assert_eq!(StructureEventKind::HoldAcknowledged, ended.event.kind);
    assert_eq!(EventSource::Performer, ended.event.source);
    assert_eq!(Some(Box::new(person())), ended.event.actor);
}

#[test]
fn a_party_with_the_right_to_reassign_acknowledges_a_hold() {
    let now = at("2027-01-04T12:01:00Z");
    let ended = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Reassigner,
        person(),
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    );
    assert!(ended.is_ok(), "{ended:?}");
}

#[test]
fn a_hold_is_answered_only_by_its_person() {
    let now = at("2027-01-04T12:01:00Z");
    let refused = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Other,
        person(),
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    );
    assert!(
        matches!(refused, Err(HoldRefusal::NotEntitled)),
        "{refused:?}"
    );
}

#[test]
fn an_ended_hold_is_not_acknowledged_again() {
    let now = at("2027-01-04T12:01:00Z");
    let acknowledged = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Owner,
        person(),
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    )
    .unwrap()
    .hold;
    let refused = hold::acknowledge(
        &acknowledged,
        Answerer::Owner,
        person(),
        PERSON,
        &TaskState::Cancelled,
        stamp(3, &now),
    );
    assert!(
        matches!(refused, Err(HoldRefusal::NotOpen(HoldState::Acknowledged))),
        "{refused:?}"
    );
}

#[test]
fn a_hold_on_a_suspended_task_applies_its_outcome_from_suspended() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Suspended,
        &ended_by(ExecutionEnd::Abandon, Source::Performer),
        stamp(1, &now),
    )
    .unwrap()
    .hold;
    let ended = hold::acknowledge(
        &opened,
        Answerer::Owner,
        person(),
        PERSON,
        &TaskState::Suspended,
        stamp(2, &now),
    )
    .unwrap();
    assert_eq!(
        Some(TaskState::Abandoned),
        ended.applied.map(|applied| applied.to)
    );
}

#[test]
fn a_hold_does_not_expire_before_its_hold_until() {
    let opened = open_exit(Some(five_minutes()), &at("2027-01-04T12:00:00Z"));
    let refused = hold::expire(
        &opened,
        PERSON,
        &TaskState::Underway,
        stamp(2, &at("2027-01-04T12:04:59Z")),
    );
    assert!(matches!(refused, Err(HoldRefusal::NotDue)), "{refused:?}");
}

#[test]
fn a_hold_expires_when_its_hold_until_passes_and_its_outcome_applies() {
    let opened = open_exit(Some(five_minutes()), &at("2027-01-04T12:00:00Z"));
    let ended = hold::expire(
        &opened,
        PERSON,
        &TaskState::Underway,
        stamp(2, &at("2027-01-04T12:05:00Z")),
    )
    .unwrap();
    assert_eq!(HoldState::Expired, ended.hold.state);
    assert_eq!(StructureEventKind::HoldExpired, ended.event.kind);
    assert_eq!(EventSource::Timer, ended.event.source);
    assert_eq!(None, ended.event.actor);
    assert_eq!(
        Some(TaskState::Cancelled),
        ended.applied.map(|applied| applied.to)
    );
}

#[test]
fn a_hold_without_hold_until_does_not_expire() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = hold::expire(
        &open_exit(None, &now),
        PERSON,
        &TaskState::Underway,
        stamp(2, &at("2027-01-05T12:00:00Z")),
    );
    assert!(matches!(refused, Err(HoldRefusal::NoExpiry)), "{refused:?}");
}

#[test]
fn a_hold_is_released_when_the_performer_ends_the_task_first() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = open_exit(Some(five_minutes()), &now);
    let ended = hold::release(&opened, stamp(2, &at("2027-01-04T12:02:00Z"))).unwrap();
    assert_eq!(HoldState::Released, ended.hold.state);
    assert_eq!(StructureEventKind::HoldReleased, ended.event.kind);
    assert_eq!(None, ended.applied);
    let refused = hold::expire(
        &ended.hold,
        PERSON,
        &TaskState::Completed,
        stamp(3, &at("2027-01-04T12:06:00Z")),
    );
    assert!(
        matches!(refused, Err(HoldRefusal::NotOpen(HoldState::Released))),
        "{refused:?}"
    );
}

// The source and actor of a hold's `hold_opened` event (history rule
// "Attribution").

fn opened_by(interruption: &Interruption) -> (EventSource, Option<Box<PartyProxy>>) {
    let now = at("2027-01-04T12:00:00Z");
    let event = hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        interruption,
        stamp(1, &now),
    )
    .unwrap()
    .event;
    (event.source, event.actor)
}

#[test]
fn an_exit_hold_is_the_engines_and_names_no_actor() {
    assert_eq!(
        (EventSource::System, None),
        opened_by(&Interruption::Exit {
            outcome: ExitOutcome::Cancelled,
            hold: None,
        })
    );
}

#[test]
fn a_join_hold_is_the_engines_and_names_no_actor() {
    assert_eq!((EventSource::System, None), opened_by(&Interruption::Join));
}

#[test]
fn a_timeout_hold_is_its_timers_and_names_no_actor() {
    assert_eq!(
        (EventSource::Timer, None),
        opened_by(&Interruption::Timeout(TimeoutOutcome::Abandon))
    );
}

#[test]
fn a_hold_a_person_s_execution_end_opens_names_that_person() {
    assert_eq!(
        (EventSource::Performer, Some(Box::new(person()))),
        opened_by(&ended_by(ExecutionEnd::Cancel, Source::Performer))
    );
}

#[test]
fn a_hold_a_service_s_execution_end_opens_names_that_service() {
    assert_eq!(
        (EventSource::Service, Some(Box::new(person()))),
        opened_by(&ended_by(ExecutionEnd::Replace, Source::Service))
    );
}
