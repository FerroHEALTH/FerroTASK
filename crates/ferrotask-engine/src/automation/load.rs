// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load-time classification of an artefact (`docs/architecture.md`
//! section 10.3).
//!
//! Every output is checked against the action class its decision module
//! carries and the load-time rules of the CDS 3.0.0 draft (master03,
//! "Automation ceiling and action classes"; master09, `Priority_class`),
//! and every dispatch of a PROC 2.0.0 dispatch task against the systems the
//! deployment configures. The load proves only what the action class and
//! the RM class show; the commit check catches the rest. Every refusal is
//! collected, each with its element's path. The engine's own moves on
//! patient data are classified by the draft's confirmation rule in
//! [`crate::moves::confirmation`].

use std::collections::BTreeSet;

use openehr_base::v1_3::base_types::identification::party_ref::PartyRef;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::automation::class::{A2bAction, Never, RmClass, a2b, never_unattended};
use crate::automation::trigger::{Attendance, Firing, Trigger};

/// The name of the built-in system that runs a `QUERY_CALL` as a stored AQL
/// query on the CDR (section 7.6).
pub const CDR_AQL: &str = "cdr.aql";

/// An operation the `systems` runtime setting declares (section 7.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    /// Its one action class.
    pub class: ActionClass,
    /// The signature the system publishes for the call, as the setting
    /// records it.
    pub signature: String,
}

/// The organisation an `EXTERNAL_REQUEST_TASK` posts to: the `PARTY_REF`
/// of its `recipient.organisation` (PROC 2.0.0 draft, `PERFORMER_SPEC`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Organisation {
    /// The `PARTY_REF`'s namespace.
    pub namespace: String,
    /// The `PARTY_REF`'s id.
    pub id: String,
}

impl Organisation {
    /// Returns the organisation the `PARTY_REF` `reference` names.
    #[must_use]
    pub fn of(reference: &PartyRef) -> Self {
        Self {
            namespace: reference.namespace.clone(),
            id: crate::focus::id_value(&reference.id),
        }
    }
}

/// The systems and organisation endpoints the deployment's `systems`
/// setting configures, as one snapshot.
pub trait Systems {
    /// Returns the operation `operation` of the configured service
    /// `service`, or `None` when the setting declares none.
    fn operation(&self, service: &str, operation: &str) -> Option<Operation>;

    /// Returns whether the setting configures an endpoint for the
    /// organisation.
    fn endpoint(&self, organisation: &Organisation) -> bool;
}

/// Where an output goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sink {
    /// The CDR, as an entry of this RM class at the output's target; `None`
    /// when the output names no RM class.
    Cdr(Option<RmClass>),
    /// The subject's open task executions, through `set_priority`.
    Worklist,
}

/// One output of a decision module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDecl {
    /// The output's name.
    pub id: String,
    /// The path the refusals name.
    pub path: String,
    /// The action class the module carries for it.
    pub class: ActionClass,
    /// Where it goes: the CDR when it has an RM class or a target, the
    /// worklist otherwise.
    pub sink: Sink,
    /// Whether its type is a `Terminology_code` whose values are codes of
    /// the `task priority` group (master09, `Priority_class`).
    pub priority_code: bool,
    /// Whether a person or the engine commits or applies it.
    pub attendance: Attendance,
    /// What fires it.
    pub trigger: Trigger,
}

/// A dispatch a PROC 2.0.0 dispatch task makes (section 7.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    /// A `HAND_OFF_TASK`.
    HandOff,
    /// An `EXTERNAL_REQUEST_TASK` to the organisation its recipient names,
    /// if any.
    ExternalRequest {
        /// The recipient's organisation.
        organisation: Option<Organisation>,
    },
    /// A `SYSTEM_REQUEST_TASK`'s `SYSTEM_CALL`.
    SystemRequest {
        /// `SYSTEM_CALL.service`.
        service: String,
        /// `SYSTEM_CALL.operation`.
        operation: String,
        /// Whether a performer's commencement or the engine dispatches it.
        firing: Firing,
    },
}

/// One dispatch, with what fires it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchDecl {
    /// The element's path.
    pub path: String,
    /// The dispatch.
    pub dispatch: Dispatch,
    /// What fires it, by the free variables of the start or condition.
    pub trigger: Trigger,
}

/// What the policy reads of one artefact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtefactDecl {
    /// Every output it can commit or apply.
    pub outputs: Vec<OutputDecl>,
    /// Every dispatch it can make.
    pub dispatches: Vec<DispatchDecl>,
}

/// How an action reaches the world, with its automation class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Handling {
    /// A person acts on it under their own identity.
    Attended,
    /// A performer carries it out on the worklist: an
    /// `EXTERNAL_REQUEST_TASK`.
    Manual,
    /// A1: the engine makes it unattended as logistics.
    Logistics,
    /// A2a: a proposal that changes nothing until a person acts.
    Proposal,
    /// A2b: unattended only when every check of CDS master03 holds, a
    /// proposal otherwise.
    Grantable(A2bAction),
}

/// What the load reports of one output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputReport {
    /// The output's name.
    pub id: String,
    /// The output's path.
    pub path: String,
    /// Its action class.
    pub class: ActionClass,
    /// How it is handled.
    pub handling: Handling,
}

/// A configured operation a dispatch calls: its service, its name and its
/// declaration.
pub type Called = (String, String, Operation);

/// What the load reports of one dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchReport {
    /// The element's path.
    pub path: String,
    /// The configured operation it calls; `None` for a built-in system, a
    /// hand-off or an external request.
    pub operation: Option<Called>,
    /// How it is handled.
    pub handling: Handling,
}

/// The load report of an artefact the policy admits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadReport {
    /// Every output.
    pub outputs: Vec<OutputReport>,
    /// Every dispatch.
    pub dispatches: Vec<DispatchReport>,
}

impl LoadReport {
    /// Returns the A2b actions the artefact can produce, which a grant may
    /// cover.
    #[must_use]
    pub fn a2b(&self) -> BTreeSet<A2bAction> {
        self.outputs
            .iter()
            .filter_map(|output| match output.handling {
                Handling::Grantable(action) => Some(action),
                _ => None,
            })
            .collect()
    }
}

/// Why the policy refuses an element at load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// An action class outside the closed list of master09.
    #[error("{0:?} is not an action class")]
    UnknownClass(String),
    /// A never-unattended class on an unattended path (section 10.4 item
    /// 1).
    #[error("the action class {0} is never committed unattended")]
    DeniedUnattended(String),
    /// An `INSTRUCTION` or `ACTION` on an unattended path (section 10.4
    /// item 1).
    #[error("an {0:?} is never committed unattended")]
    OrderOrCareUnattended(RmClass),
    /// A `worklist_priority` output with an RM class or a target (master09,
    /// `Priority_class`).
    #[error("a worklist_priority output has an RM class or a target")]
    WorklistToCdr,
    /// An output of another class with no RM class and no target, which
    /// would go to the worklist.
    #[error("only a worklist_priority output goes to the worklist, not one of class {0}")]
    WorklistOfOtherClass(String),
    /// A `worklist_priority` output whose type is not a `DV_CODED_TEXT` of
    /// the `task priority` group (master09, `Priority_class`).
    #[error("a worklist_priority output is not a task priority code")]
    WorklistNotPriorityCode,
    /// A system call to an operation `systems` does not declare (section
    /// 10.4 item 8).
    #[error("the systems setting declares no operation {operation} on {service}")]
    UndeclaredOperation {
        /// `SYSTEM_CALL.service`.
        service: String,
        /// `SYSTEM_CALL.operation`.
        operation: String,
    },
    /// An external request naming no organisation, or one `systems`
    /// configures no endpoint for.
    #[error("the external request names no configured organisation endpoint")]
    UnconfiguredEndpoint,
}

impl Refusal {
    /// Returns the never-list item the refusal enforces, if any.
    #[must_use]
    pub const fn never(&self) -> Option<Never> {
        match self {
            Self::DeniedUnattended(_) | Self::OrderOrCareUnattended(_) => {
                Some(Never::UnattendedOrder)
            }
            Self::UndeclaredOperation { .. } => Some(Never::UnattendedCall),
            _ => None,
        }
    }
}

/// One refused element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadRefusal {
    /// The element's path.
    pub path: String,
    /// Why.
    pub refusal: Refusal,
}

/// An artefact the automation policy refuses, with every refused element.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the automation policy refuses {} element(s) of the artefact", .refusals.len())]
pub struct LoadRefused {
    /// Each refused element, in declaration order.
    pub refusals: Vec<LoadRefusal>,
}

/// Classifies an artefact at load.
///
/// # Errors
///
/// Returns [`LoadRefused`] with every element the policy refuses: an output
/// whose class is outside the list, a never-unattended class or an
/// `INSTRUCTION` or `ACTION` on an unattended path, a `worklist_priority`
/// output with an RM class or a target or of another type than a task
/// priority code, an output of another class bound to the worklist; and a
/// dispatch to an undeclared operation or an unconfigured endpoint.
pub fn classify(
    artefact: &ArtefactDecl,
    systems: &impl Systems,
) -> Result<LoadReport, LoadRefused> {
    let mut report = LoadReport::default();
    let mut refusals = Vec::new();
    let mut refuse = |path: &str, refusal: Refusal| {
        refusals.push(LoadRefusal {
            path: path.to_owned(),
            refusal,
        });
    };
    for output in &artefact.outputs {
        match classify_output(output) {
            Ok(entry) => report.outputs.push(entry),
            Err(found) => found.into_iter().for_each(|r| refuse(&output.path, r)),
        }
    }
    for dispatch in &artefact.dispatches {
        match classify_dispatch(dispatch, systems) {
            Ok(entry) => report.dispatches.push(entry),
            Err(refusal) => refuse(&dispatch.path, refusal),
        }
    }
    if refusals.is_empty() {
        Ok(report)
    } else {
        Err(LoadRefused { refusals })
    }
}

/// Classifies one output, or returns every refusal it meets.
fn classify_output(output: &OutputDecl) -> Result<OutputReport, Vec<Refusal>> {
    let class = &output.class;
    if let ActionClass::Other(unknown) = class {
        return Err(vec![Refusal::UnknownClass(unknown.clone())]);
    }
    let mut refusals = Vec::new();
    let rm = match (&output.sink, class) {
        (Sink::Cdr(_), ActionClass::WorklistPriority) => {
            refusals.push(Refusal::WorklistToCdr);
            None
        }
        (Sink::Cdr(rm), _) => *rm,
        (Sink::Worklist, ActionClass::WorklistPriority) => {
            if !output.priority_code {
                refusals.push(Refusal::WorklistNotPriorityCode);
            }
            None
        }
        (Sink::Worklist, _) => {
            refusals.push(Refusal::WorklistOfOtherClass(class.as_str().to_owned()));
            None
        }
    };
    let handling = match output.attendance {
        Attendance::Attended => Handling::Attended,
        Attendance::Unattended => {
            if never_unattended(class) {
                refusals.push(Refusal::DeniedUnattended(class.as_str().to_owned()));
            }
            if let Some(rm) = rm.filter(|rm| rm.is_order_or_care()) {
                refusals.push(Refusal::OrderOrCareUnattended(rm));
            }
            unattended(class, rm)
        }
    };
    if refusals.is_empty() {
        Ok(OutputReport {
            id: output.id.clone(),
            path: output.path.clone(),
            class: class.clone(),
            handling,
        })
    } else {
        Err(refusals)
    }
}

/// Returns how an unattended output of `class`, committed as `rm`, is
/// handled: exactly the two acts of CDS master03 are grantable, and every
/// other output reaches a person.
fn unattended(class: &ActionClass, rm: Option<RmClass>) -> Handling {
    match (a2b(class), rm) {
        (Some(A2bAction::WorklistPriority), None) => {
            Handling::Grantable(A2bAction::WorklistPriority)
        }
        (Some(A2bAction::Score), Some(rm)) if rm.carries_unattended(class) => {
            Handling::Grantable(A2bAction::Score)
        }
        _ => Handling::Proposal,
    }
}

/// Classifies one dispatch.
fn classify_dispatch(
    decl: &DispatchDecl,
    systems: &impl Systems,
) -> Result<DispatchReport, Refusal> {
    let report = |operation, handling| DispatchReport {
        path: decl.path.clone(),
        operation,
        handling,
    };
    let (service, operation, firing) = match &decl.dispatch {
        Dispatch::HandOff => return Ok(report(None, Handling::Logistics)),
        Dispatch::ExternalRequest { organisation } => {
            return match organisation {
                Some(organisation) if systems.endpoint(organisation) => {
                    Ok(report(None, Handling::Manual))
                }
                _ => Err(Refusal::UnconfiguredEndpoint),
            };
        }
        Dispatch::SystemRequest {
            service,
            operation,
            firing,
        } => (service, operation, *firing),
    };
    if service == CDR_AQL {
        let handling = match firing {
            Firing::Human => Handling::Attended,
            Firing::NonHuman => Handling::Logistics,
        };
        return Ok(report(None, handling));
    }
    let declared =
        systems
            .operation(service, operation)
            .ok_or_else(|| Refusal::UndeclaredOperation {
                service: service.clone(),
                operation: operation.clone(),
            })?;
    let handling = dispatch_handling(&declared.class, firing, decl.trigger);
    Ok(report(
        Some((service.clone(), operation.clone(), declared)),
        handling,
    ))
}

/// Returns how a call to a configured operation of `class` is handled: a
/// performer's own dispatch is theirs, and the engine calls by itself only a
/// `logistics` operation on a workflow trigger.
#[must_use]
pub(crate) fn dispatch_handling(class: &ActionClass, firing: Firing, trigger: Trigger) -> Handling {
    match firing {
        Firing::Human => Handling::Attended,
        Firing::NonHuman if *class == ActionClass::Logistics && trigger == Trigger::Workflow => {
            Handling::Logistics
        }
        Firing::NonHuman => Handling::Proposal,
    }
}
