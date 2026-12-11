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
    Author, BasisRequest, Confirmation, Grant, GrantRequest, approve,
};
use ferrotask_engine::automation::class::{A2bAction, RmClass};
use ferrotask_engine::automation::load::{
    ArtefactDecl, LoadRefused, Operation, Organisation, OutputDecl, Sink, Systems,
};
use ferrotask_engine::automation::trigger::{Attendance, Trigger};
use openehr_cds::draft::cds_3_0::module::art9_ground::Art9Ground;
use openehr_cds::draft::cds_3_0::module::art22_ground::Art22Ground;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

/// Every action class of CDS 3.0.0 draft master09, `ACTION_CLASS`.
pub(crate) const ALL: [ActionClass; 10] = [
    ActionClass::Order,
    ActionClass::OrderCancel,
    ActionClass::DischargeTransfer,
    ActionClass::DoseChange,
    ActionClass::TaskCancel,
    ActionClass::Score,
    ActionClass::WorklistPriority,
    ActionClass::ObservationNote,
    ActionClass::Logistics,
    ActionClass::OtherClinical,
];

/// The classes master03 makes never unattended.
pub(crate) const NEVER_UNATTENDED: [ActionClass; 5] = [
    ActionClass::Order,
    ActionClass::OrderCancel,
    ActionClass::DischargeTransfer,
    ActionClass::DoseChange,
    ActionClass::TaskCancel,
];

/// The invented service every configured operation lives on.
pub(crate) const SYSTEM: &str = "lab.test";

/// A `systems` snapshot over fixed operations and endpoints.
#[derive(Debug, Clone, Default)]
pub(crate) struct FixedSystems {
    pub(crate) operations: BTreeMap<(String, String), Operation>,
    pub(crate) endpoints: BTreeSet<Organisation>,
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
    fn operation(&self, service: &str, operation: &str) -> Option<Operation> {
        self.operations
            .get(&(service.to_owned(), operation.to_owned()))
            .cloned()
    }

    fn endpoint(&self, organisation: &Organisation) -> bool {
        self.endpoints.contains(organisation)
    }
}

/// An unattended output of `class` committed as `rm`, on a workflow trigger.
pub(crate) fn unattended(class: ActionClass, rm: RmClass) -> OutputDecl {
    OutputDecl {
        id: "risk_score".to_owned(),
        path: "/outputs/0".to_owned(),
        class,
        sink: Sink::Cdr(Some(rm)),
        priority_code: false,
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
            art22: Some(Art22Ground::Law),
            art9: Some(Art9Ground::SubstantialPublicInterest),
            measures_reference: Some("MEASURES-TEST-1".to_owned()),
            assessment_reference: Some("DPIA-TEST-1".to_owned()),
        },
    }
}

/// An enabled grant on `key` for `actions`, on an artefact with an
/// unattended score output and an unattended worklist priority output.
pub(crate) fn grant_on(key: ProgramKey, actions: &[A2bAction]) -> Grant {
    let worklist = OutputDecl {
        id: "review_priority".to_owned(),
        path: "/outputs/1".to_owned(),
        sink: Sink::Worklist,
        priority_code: true,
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
            ("risk_score".to_owned(), ActionClass::Score),
            ("review_priority".to_owned(), ActionClass::WorklistPriority),
        ]),
        operations: BTreeMap::new(),
    };
    let approved =
        approve(&artefact, &confirmation, &FixedSystems::default()).expect("the approval holds");
    Grant::enable(grant_request(key, actions), &approved).expect("the grant is enabled")
}
