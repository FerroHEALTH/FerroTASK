// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval of an artefact's classes and the enabling of an A2b grant
//! (`docs/architecture.md` sections 10.2 and 10.3).
//!
//! The non-author clinical approver confirms the action class every output
//! of a decision module carries (CDS 3.0.0 draft master03, "Automation
//! ceiling and action classes") and the declared class of every operation
//! the artefact calls; a class the approver would change is a new module
//! version, so a confirmation that differs is refused. A grant is enabled
//! only by a clinical approver who is neither a named author nor the
//! uploader, on an artefact that names an author, with the controller's
//! recorded basis, and only for A2b actions the approved artefact can
//! produce. FerroTASK checks that the basis is recorded; whether it holds is
//! the controller's finding.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::artefact::ProgramKey;
use crate::automation::class::A2bAction;
use crate::automation::load::{
    ArtefactDecl, Dispatch, LoadRefused, LoadReport, Operation, Systems, classify,
};
use ferrotask_operator_api::artefact_change::{Art9Ground, Art22Ground};

/// An operation by its service and operation name.
pub type OperationName = (String, String);

/// What the approver confirmed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Confirmation {
    /// The class of every output, by output name, as confirmed.
    pub outputs: BTreeMap<String, ActionClass>,
    /// The class of every configured operation the artefact calls, as
    /// confirmed.
    pub operations: BTreeMap<OperationName, ActionClass>,
}

/// An approval the policy admits: the confirmed classes, the operations with
/// the class and signature confirmed, and the report under those classes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approved {
    /// The confirmed class of every output, by output name.
    pub classes: BTreeMap<String, ActionClass>,
    /// Every configured operation the artefact calls, as confirmed.
    pub operations: BTreeMap<OperationName, Operation>,
    /// The load report, which shows the A2b actions a grant would cover.
    pub report: LoadReport,
}

/// A confirmation that does not cover the artefact.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClassProblem {
    /// An output with no confirmed class.
    #[error("the output {0} has no confirmed class")]
    Unconfirmed(String),
    /// A confirmed class for an output the artefact lacks.
    #[error("the artefact has no output {0}")]
    UnknownOutput(String),
    /// A confirmed class that differs from the one the module carries.
    #[error("the output {output} carries the class {carried}, not {confirmed}")]
    OutputClassDiffers {
        /// The output's name.
        output: String,
        /// The class the module carries.
        carried: String,
        /// The class the approver confirmed.
        confirmed: String,
    },
    /// A called operation whose class the approver did not confirm.
    #[error("the class of the operation {operation} on {service} is not confirmed")]
    OperationUnconfirmed {
        /// The service.
        service: String,
        /// The operation.
        operation: String,
    },
    /// A confirmed class that differs from the one `systems` declares.
    #[error("the operation {operation} on {service} is declared {declared}, not {confirmed}")]
    OperationClassDiffers {
        /// The service.
        service: String,
        /// The operation.
        operation: String,
        /// The class `systems` declares.
        declared: String,
        /// The class the approver confirmed.
        confirmed: String,
    },
}

/// An approval the policy refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ApprovalRefused {
    /// The confirmation does not cover the artefact.
    #[error("the confirmation does not cover the artefact: {} problem(s)", .0.len())]
    Classes(Vec<ClassProblem>),
    /// The artefact fails the load check.
    #[error(transparent)]
    Load(#[from] LoadRefused),
}

/// Approves the classes of an artefact.
///
/// # Errors
///
/// Returns [`ApprovalRefused::Classes`] when an output or a called operation
/// has no confirmed class, a class is confirmed for an output the artefact
/// lacks, or a confirmed class differs from the one the module carries or
/// `systems` declares; and [`ApprovalRefused::Load`] when the artefact
/// fails the load check of section 10.3.
pub fn approve(
    artefact: &ArtefactDecl,
    confirmation: &Confirmation,
    systems: &impl Systems,
) -> Result<Approved, ApprovalRefused> {
    let mut problems = Vec::new();
    let mut classes = BTreeMap::new();
    for output in &artefact.outputs {
        match confirmation.outputs.get(&output.id) {
            None => problems.push(ClassProblem::Unconfirmed(output.id.clone())),
            Some(class) if *class != output.class => {
                problems.push(ClassProblem::OutputClassDiffers {
                    output: output.id.clone(),
                    carried: output.class.as_str().to_owned(),
                    confirmed: class.as_str().to_owned(),
                });
            }
            Some(class) => {
                classes.insert(output.id.clone(), class.clone());
            }
        }
    }
    for id in confirmation.outputs.keys() {
        if !artefact.outputs.iter().any(|output| &output.id == id) {
            problems.push(ClassProblem::UnknownOutput(id.clone()));
        }
    }
    let mut operations = BTreeMap::new();
    for dispatch in &artefact.dispatches {
        let Dispatch::SystemRequest {
            service, operation, ..
        } = &dispatch.dispatch
        else {
            continue;
        };
        let Some(declared) = systems.operation(service, operation) else {
            continue;
        };
        let name = (service.clone(), operation.clone());
        match confirmation.operations.get(&name) {
            None => problems.push(ClassProblem::OperationUnconfirmed {
                service: service.clone(),
                operation: operation.clone(),
            }),
            Some(class) if *class != declared.class => {
                problems.push(ClassProblem::OperationClassDiffers {
                    service: service.clone(),
                    operation: operation.clone(),
                    declared: declared.class.as_str().to_owned(),
                    confirmed: class.as_str().to_owned(),
                });
            }
            Some(_) => {
                operations.insert(name, declared);
            }
        }
    }
    if !problems.is_empty() {
        return Err(ApprovalRefused::Classes(problems));
    }
    let report = classify(artefact, systems)?;
    Ok(Approved {
        classes,
        operations,
        report,
    })
}

/// The controller's basis as the grant request carries it, each field
/// possibly missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BasisRequest {
    /// The Art 22(2) ground (profile, `ART22_GROUND`).
    pub art22: Option<Art22Ground>,
    /// The Art 9(2) ground (profile, `ART9_GROUND`).
    pub art9: Option<Art9Ground>,
    /// The reference to the suitable measures.
    pub measures_reference: Option<String>,
    /// The reference to the controller's Art 35 assessment.
    pub assessment_reference: Option<String>,
}

/// The controller's recorded basis of an enabled grant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Basis {
    /// The Art 22(2) ground.
    pub art22: Art22Ground,
    /// The Art 9(2) ground.
    pub art9: Art9Ground,
    /// The reference to the suitable measures.
    pub measures_reference: String,
    /// The reference to the controller's Art 35 assessment.
    pub assessment_reference: String,
}

/// An author the artefact names, as recorded at upload, with the identity
/// the deployment's table of author identities maps the name to.
#[derive(Clone, PartialEq, Eq)]
pub struct Author {
    /// The name the artefact's `AUTHORED_RESOURCE` metadata gives.
    pub name: String,
    /// The token subject the deployment's author table maps it to.
    pub identity: Option<String>,
}

impl fmt::Debug for Author {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Author")
            .field("mapped", &self.identity.is_some())
            .finish_non_exhaustive()
    }
}

/// A request to enable an A2b grant on one program key.
#[derive(Clone, PartialEq, Eq)]
pub struct GrantRequest {
    /// The artefact's content hash and the OPT hashes it was approved
    /// against.
    pub key: ProgramKey,
    /// The A2b actions the grant covers.
    pub actions: BTreeSet<A2bAction>,
    /// For `priority`, the plan items whose priority the grant covers.
    pub tasks: BTreeSet<String>,
    /// The plan items of the approved work plan definition whose priority
    /// is patient-derived ([`crate::priority::grantable`]); empty for a
    /// module.
    pub patient_priorities: BTreeSet<String>,
    /// The approver's token subject.
    pub approver: String,
    /// Whether the approver holds the customer's clinical-approver role.
    pub clinical_approver: bool,
    /// Every author the artefact names.
    pub authors: Vec<Author>,
    /// The uploader's token subject.
    pub uploader: String,
    /// The approver's reason.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
    /// The controller's basis.
    pub basis: BasisRequest,
}

impl fmt::Debug for GrantRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrantRequest")
            .field("key", &self.key)
            .field("actions", &self.actions)
            .field("clinical_approver", &self.clinical_approver)
            .field("authors", &self.authors)
            .finish_non_exhaustive()
    }
}

/// Why a grant is not enabled.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GrantProblem {
    /// The approver does not hold the clinical-approver role.
    #[error("the approver is not a clinical approver")]
    NotClinicalApprover,
    /// The artefact names no author.
    #[error("the artefact names no author")]
    NoAuthor,
    /// A named author the deployment's author table does not map, so the
    /// approver cannot be shown to differ from them.
    #[error("the named author at index {0} has no identity in the author table")]
    UnmappedAuthor(usize),
    /// The approver is a named author.
    #[error("the approver is an author of the artefact")]
    ApproverIsAuthor,
    /// The approver uploaded the artefact.
    #[error("the approver uploaded the artefact")]
    ApproverIsUploader,
    /// The grant covers no action.
    #[error("the grant covers no A2b action")]
    NoAction,
    /// The grant covers an action the approved artefact cannot produce.
    #[error("the artefact produces no {0:?} action")]
    NotProduced(A2bAction),
    /// A `priority` grant names no task, or another grant names one.
    #[error("a priority grant names its tasks, and only a priority grant names tasks")]
    TasksAndPriority,
    /// A named task's priority is not patient-derived, so the grant would
    /// authorise nothing there.
    #[error("the priority of task {0} is not patient-derived")]
    NotPatientPriority(String),
    /// The approver gives no reason.
    #[error("the grant records no reason")]
    NoReason,
    /// The grant names no risk assessment reference.
    #[error("the grant records no risk assessment reference")]
    NoRiskReference,
    /// The basis lacks its Art 22(2) ground.
    #[error("the basis records no GDPR Art 22(2) ground")]
    NoArt22Ground,
    /// The basis lacks its Art 9(2) ground.
    #[error("the basis records no GDPR Art 9(2) ground")]
    NoArt9Ground,
    /// The basis lacks the reference to the suitable measures.
    #[error("the basis records no reference to the suitable measures")]
    NoMeasuresReference,
    /// The basis lacks the reference to the Art 35 assessment.
    #[error("the basis records no reference to the Art 35 assessment")]
    NoAssessmentReference,
}

/// A grant the policy refuses: a pre-approved grant of section 10.4 item 5
/// ([`Never::PreApprovedGrant`](crate::automation::class::Never::PreApprovedGrant)).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the grant is refused: {} problem(s)", .problems.len())]
pub struct GrantRefused {
    /// Every problem, in the order checked.
    pub problems: Vec<GrantProblem>,
}

/// An enabled A2b grant: built only by [`Grant::enable`], so every grant the
/// engine holds passed its checks.
#[derive(Clone, PartialEq, Eq)]
pub struct Grant {
    key: ProgramKey,
    actions: BTreeSet<A2bAction>,
    tasks: BTreeSet<String>,
    approver: String,
    basis: Basis,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("key", &self.key)
            .field("actions", &self.actions)
            .field("basis", &self.basis)
            .finish_non_exhaustive()
    }
}

/// Returns the text when it holds more than whitespace.
fn recorded(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.trim().is_empty())
}

impl Grant {
    /// Enables a grant for the actions of `request` on an artefact approved
    /// as `approved`.
    ///
    /// # Errors
    ///
    /// Returns [`GrantRefused`] with every problem: an approver who is not a
    /// clinical approver, is a named author or the uploader; an artefact
    /// that names no author or one the author table does not map; no action,
    /// or one the approved artefact cannot produce; no reason or risk
    /// reference; each missing field of the controller's basis; and a ground
    /// outside the draft's `ART22_GROUND` or `ART9_GROUND`.
    pub fn enable(request: GrantRequest, approved: &Approved) -> Result<Self, GrantRefused> {
        let mut problems = Vec::new();
        if !request.clinical_approver {
            problems.push(GrantProblem::NotClinicalApprover);
        }
        if request.authors.is_empty() {
            problems.push(GrantProblem::NoAuthor);
        }
        for (index, author) in request.authors.iter().enumerate() {
            if author.identity.is_none() {
                problems.push(GrantProblem::UnmappedAuthor(index));
            }
        }
        if request.authors.iter().any(|author| {
            author.name == request.approver
                || author.identity.as_deref() == Some(request.approver.as_str())
        }) {
            problems.push(GrantProblem::ApproverIsAuthor);
        }
        if request.uploader == request.approver {
            problems.push(GrantProblem::ApproverIsUploader);
        }
        if request.actions.is_empty() {
            problems.push(GrantProblem::NoAction);
        }
        let mut produced = approved.report.a2b();
        if !request.patient_priorities.is_empty() {
            produced.insert(A2bAction::Priority);
        }
        for action in request.actions.difference(&produced) {
            problems.push(GrantProblem::NotProduced(*action));
        }
        if request.actions.contains(&A2bAction::Priority) == request.tasks.is_empty() {
            problems.push(GrantProblem::TasksAndPriority);
        }
        for task in request.tasks.difference(&request.patient_priorities) {
            problems.push(GrantProblem::NotPatientPriority(task.clone()));
        }
        if recorded(Some(&request.reason)).is_none() {
            problems.push(GrantProblem::NoReason);
        }
        if recorded(Some(&request.risk_reference)).is_none() {
            problems.push(GrantProblem::NoRiskReference);
        }
        let basis = &request.basis;
        if basis.art22.is_none() {
            problems.push(GrantProblem::NoArt22Ground);
        }
        if basis.art9.is_none() {
            problems.push(GrantProblem::NoArt9Ground);
        }
        let measures = recorded(basis.measures_reference.as_deref());
        if measures.is_none() {
            problems.push(GrantProblem::NoMeasuresReference);
        }
        let assessment = recorded(basis.assessment_reference.as_deref());
        if assessment.is_none() {
            problems.push(GrantProblem::NoAssessmentReference);
        }
        match (&basis.art22, &basis.art9, measures, assessment) {
            (Some(art22), Some(art9), Some(measures), Some(assessment)) if problems.is_empty() => {
                Ok(Self {
                    basis: Basis {
                        art22: *art22,
                        art9: *art9,
                        measures_reference: measures.to_owned(),
                        assessment_reference: assessment.to_owned(),
                    },
                    key: request.key,
                    actions: request.actions,
                    tasks: request.tasks,
                    approver: request.approver,
                })
            }
            _ => Err(GrantRefused { problems }),
        }
    }

    /// Returns the program key the grant covers; any other key has no grant.
    #[must_use]
    pub fn key(&self) -> &ProgramKey {
        &self.key
    }

    /// Returns the A2b actions the grant covers.
    #[must_use]
    pub fn actions(&self) -> &BTreeSet<A2bAction> {
        &self.actions
    }

    /// Returns the plan items whose priority the grant covers.
    #[must_use]
    pub fn tasks(&self) -> &BTreeSet<String> {
        &self.tasks
    }

    /// Returns the approver's token subject.
    #[must_use]
    pub fn approver(&self) -> &str {
        &self.approver
    }

    /// Returns the controller's recorded basis.
    #[must_use]
    pub fn basis(&self) -> &Basis {
        &self.basis
    }

    /// Returns whether the grant covers `action` on the program `key`: a
    /// changed artefact or OPT hash lapses it.
    #[must_use]
    pub fn covers(&self, key: &ProgramKey, action: A2bAction) -> bool {
        &self.key == key && self.actions.contains(&action)
    }
}
