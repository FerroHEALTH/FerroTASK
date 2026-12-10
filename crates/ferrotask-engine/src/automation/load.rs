// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load-time classification of an artefact (`docs/architecture.md`
//! section 10.3).
//!
//! Every output is checked against its declared action class, its sink and
//! its path; every dispatch against the systems the deployment configures;
//! every engine move on patient data is classified as a proposal; and every
//! event handler the never-list forbids is refused. The load proves only
//! what the declared class and the RM class show; the commit check catches
//! the rest. Every refusal is collected, each with its element's path.

use std::collections::BTreeSet;

use crate::automation::class::{A2bAction, ActionClass, Never, RmClass};
use crate::automation::trigger::{Attendance, Firing, Trigger};

/// The name of the built-in system that runs a `QUERY_CALL` as a stored AQL
/// query on the CDR (section 7.6).
pub const CDR_AQL: &str = "cdr.aql";

/// The name of the built-in system that evaluates a deployed GDL2 guideline
/// into the plan's context variables (section 7.6).
pub const GDL2_EVALUATE: &str = "gdl2.evaluate";

/// An operation the `systems` runtime setting declares (section 7.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    /// Its one action class.
    pub class: ActionClass,
    /// The signature the system publishes for the call, as the setting
    /// records it.
    pub signature: String,
}

/// The organisation a TP `EXTERNAL_REQUEST` names, by its
/// `PARTY_PROXY.external_ref`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExternalRef {
    /// The `external_ref`'s namespace.
    pub namespace: String,
    /// The `external_ref`'s id.
    pub id: String,
}

/// The systems and organisation endpoints the deployment's `systems`
/// setting configures, as one snapshot.
pub trait Systems {
    /// Returns the operation `call_name` of the configured system
    /// `system_id`, or `None` when the setting declares none.
    fn operation(&self, system_id: &str, call_name: &str) -> Option<Operation>;

    /// Returns whether the setting configures an endpoint for the
    /// organisation.
    fn endpoint(&self, organisation: &ExternalRef) -> bool;
}

/// The task definitions of the TP plan artefacts a `worklist_priority`
/// target can name.
pub trait PlanTasks {
    /// Returns whether the plan artefact `plan` defines the task `task`.
    fn defines(&self, plan: &str, task: &str) -> bool;
}

/// One worklist item a `worklist_priority` output targets.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct WorklistTarget {
    /// The TP plan artefact id.
    pub plan: String,
    /// The task definition id.
    pub task: String,
}

/// Where an output goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sink {
    /// The CDR, as an entry of this RM class; `None` when the artefact names
    /// no entry class.
    Cdr(Option<RmClass>),
    /// FerroTASK's worklist ordering, on these targets.
    Worklist(Vec<WorklistTarget>),
}

/// One output an artefact can commit or write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDecl {
    /// The output's id: a GDL2 `OUTPUT` binding's gt-code, a TP element's
    /// node path.
    pub id: String,
    /// The path the refusals name.
    pub path: String,
    /// The action class the upload manifest declares, as written.
    pub declared: Option<String>,
    /// Where the output goes.
    pub sink: Sink,
    /// Whether the output's value is one `DV_COUNT`.
    pub count: bool,
    /// Whether a person or the engine commits or applies it.
    pub attendance: Attendance,
    /// What fires it.
    pub trigger: Trigger,
}

/// A dispatch a TP artefact can make (section 7.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    /// A `HAND_OFF`.
    HandOff,
    /// An `EXTERNAL_REQUEST` to the organisation it names, if any.
    ExternalRequest {
        /// The organisation's `external_ref`.
        organisation: Option<ExternalRef>,
    },
    /// A `SYSTEM_REQUEST`.
    SystemRequest {
        /// `SYSTEM_CALL.system_id`.
        system_id: String,
        /// `SYSTEM_CALL.call_name`.
        call_name: String,
    },
    /// An `EVENT_ACTION.system_call`.
    SystemCall {
        /// `SYSTEM_CALL.system_id`.
        system_id: String,
        /// `SYSTEM_CALL.call_name`.
        call_name: String,
        /// Whether a performer's own action or non-human input fires it.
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
    /// What fires it, by the free variables of the event or condition.
    pub trigger: Trigger,
}

/// A move the engine can make on a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Activating a plan.
    Activate {
        /// Whether a person's request or the engine activates it.
        firing: Firing,
        /// What the activation reads.
        trigger: Trigger,
    },
    /// Making a task available: `enable` on a precondition or a
    /// `STATE_TRIGGER`.
    Enable {
        /// What the precondition or trigger reads.
        trigger: Trigger,
    },
    /// The decision of a group with XOR logic, which cancels the branches it
    /// leaves unchosen (section 7.4).
    Decide {
        /// Whether a performer or the engine decides.
        firing: Firing,
        /// What the deciding event or condition reads.
        trigger: Trigger,
    },
    /// A resume (section 7.8).
    Resume {
        /// What fires it.
        firing: Firing,
        /// Whether its trigger, a condition it can traverse or a wait it can
        /// pass on any path to its location reads patient data.
        steered_by: Trigger,
    },
}

/// One engine move with its element's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveDecl {
    /// The element's path.
    pub path: String,
    /// The move.
    pub action: Move,
}

/// The state an event handler names, as far as the never-list reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandlerEffect {
    /// `completed`.
    Completes,
    /// `cancelled`.
    Cancels,
    /// Any other state.
    Other,
}

/// One event handler: a callback, a notification, a timer, a timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerDecl {
    /// The element's path.
    pub path: String,
    /// Whether a performer's own action or non-human input fires it.
    pub firing: Firing,
    /// Whether it handles a timeout.
    pub timeout: bool,
    /// The state it names.
    pub effect: HandlerEffect,
}

/// What the policy reads of one artefact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtefactDecl {
    /// Every output it can commit or write.
    pub outputs: Vec<OutputDecl>,
    /// Every dispatch it can make.
    pub dispatches: Vec<DispatchDecl>,
    /// Every move the engine can make on it.
    pub moves: Vec<MoveDecl>,
    /// Every event handler it holds.
    pub handlers: Vec<HandlerDecl>,
}

/// How an action reaches the world, with its automation class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Handling {
    /// A person acts on it under their own identity.
    Attended,
    /// A performer's own action fires it, and the performer confirms it
    /// before it runs: a deny-listed `system_call` (section 7.6).
    ConfirmFirst,
    /// A performer carries it out on the worklist: an `EXTERNAL_REQUEST`.
    Manual,
    /// A0: the engine makes it as bookkeeping.
    Bookkeeping,
    /// A1: the engine makes it unattended as logistics.
    Logistics,
    /// A2a: a proposal that changes nothing until a person acts.
    Proposal,
    /// A2b: unattended only under a grant naming the action, the controller's
    /// basis and the deployment switch, a proposal otherwise.
    Grantable(A2bAction),
}

/// What the load reports of one output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputReport {
    /// The output's id.
    pub id: String,
    /// The output's path.
    pub path: String,
    /// Its action class.
    pub class: ActionClass,
    /// How it is handled.
    pub handling: Handling,
}

/// What the load reports of one dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchReport {
    /// The element's path.
    pub path: String,
    /// The configured operation it calls, with its declared class; `None`
    /// for a built-in system, a hand-off or an external request.
    pub operation: Option<(String, String, Operation)>,
    /// How it is handled.
    pub handling: Handling,
}

/// What the load reports of one engine move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveReport {
    /// The element's path.
    pub path: String,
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
    /// Every engine move.
    pub moves: Vec<MoveReport>,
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
    /// The manifest declares no action class for the output.
    #[error("the output declares no action class")]
    NoDeclaredClass,
    /// The manifest declares an output the artefact does not have.
    #[error("the artefact has no output the manifest declares here")]
    NoSuchOutput,
    /// The manifest declares a class outside the closed list.
    #[error("{0:?} is not an action class")]
    UnknownClass(String),
    /// A deny-listed class on an unattended path (section 10.4 item 1).
    #[error("the action class {0} is never committed unattended")]
    DeniedUnattended(ActionClass),
    /// An `INSTRUCTION` or `ACTION` on an unattended path (section 10.4
    /// item 1).
    #[error("an {0:?} is never committed unattended")]
    OrderOrCareUnattended(RmClass),
    /// A `worklist_priority` output that declares no target and so would be
    /// bound to the CDR.
    #[error("a worklist_priority output declares no worklist target")]
    WorklistWithoutTarget,
    /// Worklist targets on an output of another class.
    #[error("only a worklist_priority output targets the worklist, not one of class {0}")]
    TargetsOnOtherClass(ActionClass),
    /// A target naming a task definition its plan artefact lacks.
    #[error("the plan artefact {plan} defines no task {task}")]
    UnknownTarget {
        /// The plan artefact id.
        plan: String,
        /// The task definition id.
        task: String,
    },
    /// A `worklist_priority` output whose value is not one `DV_COUNT`.
    #[error("a worklist_priority output is not one DV_COUNT")]
    WorklistNotCount,
    /// A system request or call to an operation `systems` does not declare
    /// (section 10.4 item 8).
    #[error("the systems setting declares no operation {call_name} on {system_id}")]
    UndeclaredOperation {
        /// `SYSTEM_CALL.system_id`.
        system_id: String,
        /// `SYSTEM_CALL.call_name`.
        call_name: String,
    },
    /// An external request naming no organisation, or one `systems`
    /// configures no endpoint for.
    #[error("the external request names no configured organisation endpoint")]
    UnconfiguredEndpoint,
    /// A timeout handler naming `completed` (section 10.4 item 3).
    #[error("a timeout never completes a task")]
    TimeoutCompletes,
    /// A handler of non-human input naming `cancelled` (section 10.4 item 7).
    #[error("non-human input never cancels a task")]
    NonHumanCancel,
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
            Self::TimeoutCompletes => Some(Never::CompletionByTimeout),
            Self::NonHumanCancel => Some(Never::UnattendedCancel),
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
/// with no declared class, a class outside the list, a deny-listed class or
/// an `INSTRUCTION` or `ACTION` on an unattended path, a `worklist_priority`
/// output with no target, an unknown target or a value other than one
/// `DV_COUNT`; a dispatch to an undeclared operation or an unconfigured
/// endpoint; and a handler the never-list forbids.
pub fn classify(
    artefact: &ArtefactDecl,
    systems: &impl Systems,
    plans: &impl PlanTasks,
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
        match classify_output(output, plans) {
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
    for decl in &artefact.moves {
        report.moves.push(MoveReport {
            path: decl.path.clone(),
            handling: move_handling(decl.action),
        });
    }
    for handler in &artefact.handlers {
        if handler.timeout && handler.effect == HandlerEffect::Completes {
            refuse(&handler.path, Refusal::TimeoutCompletes);
        }
        if handler.firing == Firing::NonHuman && handler.effect == HandlerEffect::Cancels {
            refuse(&handler.path, Refusal::NonHumanCancel);
        }
    }
    if refusals.is_empty() {
        Ok(report)
    } else {
        Err(LoadRefused { refusals })
    }
}

/// Classifies one output, or returns every refusal it meets.
fn classify_output(
    output: &OutputDecl,
    plans: &impl PlanTasks,
) -> Result<OutputReport, Vec<Refusal>> {
    let class = match output.declared.as_deref().map(str::parse::<ActionClass>) {
        None => return Err(vec![Refusal::NoDeclaredClass]),
        Some(Err(unknown)) => return Err(vec![Refusal::UnknownClass(unknown.0)]),
        Some(Ok(class)) => class,
    };
    let mut refusals = Vec::new();
    let rm = match (&output.sink, class) {
        (Sink::Cdr(_), ActionClass::WorklistPriority) => {
            refusals.push(Refusal::WorklistWithoutTarget);
            None
        }
        (Sink::Cdr(rm), _) => *rm,
        (Sink::Worklist(targets), ActionClass::WorklistPriority) => {
            for target in targets {
                if !plans.defines(&target.plan, &target.task) {
                    refusals.push(Refusal::UnknownTarget {
                        plan: target.plan.clone(),
                        task: target.task.clone(),
                    });
                }
            }
            if targets.is_empty() {
                refusals.push(Refusal::WorklistWithoutTarget);
            }
            if !output.count {
                refusals.push(Refusal::WorklistNotCount);
            }
            None
        }
        (Sink::Worklist(_), _) => {
            refusals.push(Refusal::TargetsOnOtherClass(class));
            None
        }
    };
    let handling = match output.attendance {
        Attendance::Attended => Handling::Attended,
        Attendance::Unattended => {
            if class.is_denied() {
                refusals.push(Refusal::DeniedUnattended(class));
            }
            if let Some(rm) = rm.filter(|rm| rm.is_order_or_care()) {
                refusals.push(Refusal::OrderOrCareUnattended(rm));
            }
            unattended(class, rm, output.trigger)
        }
    };
    if refusals.is_empty() {
        Ok(OutputReport {
            id: output.id.clone(),
            path: output.path.clone(),
            class,
            handling,
        })
    } else {
        Err(refusals)
    }
}

/// Returns how an unattended output of `class`, committed as `rm`, is
/// handled; every pair the never-list's checks do not admit fails closed to
/// a proposal.
fn unattended(class: ActionClass, rm: Option<RmClass>, trigger: Trigger) -> Handling {
    match (class, rm) {
        (ActionClass::WorklistPriority, None) => Handling::Grantable(A2bAction::WorklistPriority),
        (ActionClass::Score, Some(rm)) if rm.carries_unattended(class) => {
            Handling::Grantable(A2bAction::Score)
        }
        (ActionClass::Logistics, Some(rm))
            if rm.carries_unattended(class) && trigger == Trigger::Workflow =>
        {
            Handling::Logistics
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
    let (system_id, call_name, firing) = match &decl.dispatch {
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
            system_id,
            call_name,
        } => (system_id, call_name, Firing::NonHuman),
        Dispatch::SystemCall {
            system_id,
            call_name,
            firing,
        } => (system_id, call_name, *firing),
    };
    if system_id == CDR_AQL || system_id == GDL2_EVALUATE {
        let handling = match firing {
            Firing::Human => Handling::Attended,
            Firing::NonHuman => Handling::Logistics,
        };
        return Ok(report(None, handling));
    }
    let operation =
        systems
            .operation(system_id, call_name)
            .ok_or_else(|| Refusal::UndeclaredOperation {
                system_id: system_id.clone(),
                call_name: call_name.clone(),
            })?;
    let handling = dispatch_handling(operation.class, firing, decl.trigger);
    Ok(report(
        Some((system_id.clone(), call_name.clone(), operation)),
        handling,
    ))
}

/// Returns how a call to a configured operation of `class` is handled.
#[must_use]
pub(crate) fn dispatch_handling(class: ActionClass, firing: Firing, trigger: Trigger) -> Handling {
    match firing {
        Firing::Human if class.is_denied() => Handling::ConfirmFirst,
        Firing::Human => Handling::Attended,
        Firing::NonHuman if class == ActionClass::Logistics && trigger == Trigger::Workflow => {
            Handling::Logistics
        }
        Firing::NonHuman => Handling::Proposal,
    }
}

/// Classifies one engine move, at load and again when it is made: every move
/// patient data can steer is a proposal unless a person makes it, and a
/// resume patient data can steer is one whatever fires it.
#[must_use]
pub fn move_handling(action: Move) -> Handling {
    match action {
        Move::Activate {
            firing: Firing::Human,
            ..
        }
        | Move::Enable {
            trigger: Trigger::Workflow,
        } => Handling::Bookkeeping,
        Move::Activate {
            firing: Firing::NonHuman,
            trigger: Trigger::Workflow,
        }
        | Move::Decide {
            firing: Firing::NonHuman,
            trigger: Trigger::Workflow,
        }
        | Move::Resume {
            firing: Firing::NonHuman,
            steered_by: Trigger::Workflow,
        } => Handling::Logistics,
        Move::Decide {
            firing: Firing::Human,
            ..
        }
        | Move::Resume {
            firing: Firing::Human,
            steered_by: Trigger::Workflow,
        } => Handling::Attended,
        Move::Activate {
            trigger: Trigger::PatientData,
            ..
        }
        | Move::Enable {
            trigger: Trigger::PatientData,
        }
        | Move::Decide {
            trigger: Trigger::PatientData,
            ..
        }
        | Move::Resume {
            steered_by: Trigger::PatientData,
            ..
        } => Handling::Proposal,
    }
}
