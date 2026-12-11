// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The automation policy of `docs/architecture.md` section 10: the load
//! classification, the approval of classes and the enabling of a grant, the
//! run-time, commit and dispatch checks and the confirmation of a proposal.
//! Every system, operation, plan and person here is invented.

mod approval;
mod commit;
mod dispatch;
mod load;
mod proposal;
mod run;
mod unattended;

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::artefact::{ContentHash, ProgramKey};
use ferrotask_engine::automation::approval::{
    Art9Ground, Art22Ground, Author, BasisRequest, Confirmation, Grant, GrantRequest, approve,
};
use ferrotask_engine::automation::class::{A2bAction, ActionClass, RmClass};
use ferrotask_engine::automation::load::{
    ArtefactDecl, ExternalRef, LoadRefused, Operation, OutputDecl, PlanTasks, Sink, Systems,
    WorklistTarget,
};
use ferrotask_engine::automation::trigger::{Attendance, Trigger};
use ferrotask_engine::decision::{Actor, ArtefactRef, Automation, AutomationClass, DecisionRecord};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// The invented system every configured operation lives on.
pub(crate) const SYSTEM: &str = "lab.test";

/// A `systems` snapshot over fixed operations and endpoints.
#[derive(Debug, Clone, Default)]
pub(crate) struct FixedSystems {
    pub(crate) operations: BTreeMap<(String, String), Operation>,
    pub(crate) endpoints: BTreeSet<ExternalRef>,
}

impl FixedSystems {
    /// Declares the operation `call` on [`SYSTEM`] with `class`.
    pub(crate) fn with(mut self, call: &str, class: ActionClass) -> Self {
        self.operations.insert(
            (SYSTEM.to_owned(), call.to_owned()),
            Operation {
                class,
                signature: format!("{call}(order_id: String)"),
            },
        );
        self
    }
}

impl Systems for FixedSystems {
    fn operation(&self, system_id: &str, call_name: &str) -> Option<Operation> {
        self.operations
            .get(&(system_id.to_owned(), call_name.to_owned()))
            .cloned()
    }

    fn endpoint(&self, organisation: &ExternalRef) -> bool {
        self.endpoints.contains(organisation)
    }
}

/// The task definitions of fixed plan artefacts.
#[derive(Debug, Clone, Default)]
pub(crate) struct FixedPlans(pub(crate) BTreeSet<(String, String)>);

impl FixedPlans {
    /// One plan, `plan.test`, with one task, `task.review`.
    pub(crate) fn one() -> Self {
        Self(BTreeSet::from([(
            "plan.test".to_owned(),
            "task.review".to_owned(),
        )]))
    }
}

impl PlanTasks for FixedPlans {
    fn defines(&self, plan: &str, task: &str) -> bool {
        self.0.contains(&(plan.to_owned(), task.to_owned()))
    }
}

/// An unattended output of `class` committed as `rm`, on a workflow trigger.
pub(crate) fn unattended(class: ActionClass, rm: RmClass) -> OutputDecl {
    OutputDecl {
        id: "gt0002".to_owned(),
        path: "definition/data_bindings/gt0002".to_owned(),
        declared: Some(class.as_str().to_owned()),
        sink: Sink::Cdr(Some(rm)),
        count: false,
        attendance: Attendance::Unattended,
        trigger: Trigger::Workflow,
    }
}

/// Returns the refusals of a refused load, panicking on anything else.
pub(crate) fn refused<T: std::fmt::Debug>(
    result: Result<T, LoadRefused>,
) -> Vec<ferrotask_engine::automation::load::LoadRefusal> {
    match result {
        Err(refused) => refused.refusals,
        Ok(other) => panic!("expected a refusal, got {other:?}"),
    }
}

/// The program key of an invented artefact and OPT text.
pub(crate) fn key(artefact: &str, template: &str) -> ProgramKey {
    ProgramKey {
        artefact: ContentHash::of(artefact.as_bytes()),
        templates: BTreeMap::from([(
            "ferrotask_test".to_owned(),
            ContentHash::of(template.as_bytes()),
        )]),
    }
}

/// The grant request every check of section 10.2 passes, for `actions`.
pub(crate) fn grant_request(key: ProgramKey, actions: &[A2bAction]) -> GrantRequest {
    GrantRequest {
        key,
        actions: actions.iter().copied().collect(),
        approver: "approver-test-1".to_owned(),
        clinical_approver: true,
        authors: vec![Author {
            name: "Author Test".to_owned(),
            identity: Some("author-test-1".to_owned()),
        }],
        uploader: "uploader-test-1".to_owned(),
        reason: "validated against the local score".to_owned(),
        risk_reference: "RISK-TEST-1".to_owned(),
        basis: BasisRequest {
            art22: Some(Art22Ground::B),
            art9: Some(Art9Ground::G),
            measures_reference: Some("MEASURES-TEST-1".to_owned()),
            assessment_reference: Some("DPIA-TEST-1".to_owned()),
        },
    }
}

/// An enabled grant on `key` for `actions`, on an artefact with an
/// unattended score output and an unattended worklist priority output.
pub(crate) fn grant_on(key: ProgramKey, actions: &[A2bAction]) -> Grant {
    let worklist = OutputDecl {
        id: "gt0003".to_owned(),
        path: "definition/data_bindings/gt0003".to_owned(),
        sink: Sink::Worklist(vec![WorklistTarget {
            plan: "plan.test".to_owned(),
            task: "task.review".to_owned(),
        }]),
        count: true,
        ..unattended(ActionClass::WorklistPriority, RmClass::Observation)
    };
    let artefact = ArtefactDecl {
        outputs: vec![
            unattended(ActionClass::Score, RmClass::Observation),
            worklist,
        ],
        ..ArtefactDecl::default()
    };
    let confirmation = Confirmation {
        outputs: BTreeMap::from([
            ("gt0002".to_owned(), ActionClass::Score),
            ("gt0003".to_owned(), ActionClass::WorklistPriority),
        ]),
        operations: BTreeMap::new(),
    };
    let approved = approve(
        &artefact,
        &confirmation,
        &FixedSystems::default(),
        &FixedPlans::one(),
    )
    .expect("the approval holds");
    Grant::enable(grant_request(key, actions), &approved).expect("the grant is enabled")
}

/// A decision record of an evaluation for an invented subject.
pub(crate) fn record() -> DecisionRecord {
    DecisionRecord::new(
        ArtefactRef {
            id: "ferrotask_test".to_owned(),
            version_label: "v1".to_owned(),
            content_hash: "0".repeat(64),
        },
        Timestamp::from_second(1_765_324_800)
            .unwrap()
            .to_zoned_datetime(TimeZone::UTC),
        Automation {
            class: AutomationClass::A2a,
            grant: None,
        },
        Actor::Process {
            process: "deployment-trigger".to_owned(),
            approver: "approver-test-1".to_owned(),
        },
    )
}
