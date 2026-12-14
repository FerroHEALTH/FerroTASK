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
use ferrotask_engine::moves::confirmation::{Effect, PolicyRefusal, effect};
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
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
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

use crate::fixture::{json, uid_json};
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

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn person() -> PartyProxy {
    serde_json::from_value(json!({"_type": "PARTY_SELF"})).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
    let priority = (kind == ProposalKind::Priority).then(stat);
    let arguments = (kind == ProposalKind::Dispatch).then(Vec::new);
    Candidate {
        uid: id("7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60"),
        work_plan_execution: id("2a6b9c1d-3e4f-4a5b-8c7d-9e0f1a2b3c4d"),
        target: id("5f7c3a52-0d3f-4f6e-9d1b-2a8f2f4c9e10"),
        kind,
        source: "assess/start".to_owned(),
        transition,
        branch_id,
        priority,
        arguments,
        basis: vec!["systolic_pressure".to_owned()],
        results: Vec::new(),
    }
}

fn stat() -> TerminologyCode {
    TerminologyCode {
        terminology_id: "openehr".to_owned(),
        terminology_version: None,
        code_string: "stat".to_owned(),
        uri: None,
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

mod confirmations;
mod hold_actors;
mod holds;
mod never_rules;
mod policy;
mod proposals;
mod rejections;
