// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run-time checks of `docs/architecture.md` section 10.3: whether an
//! A2b action applies, whether a stored priority orders a list, and how an
//! engine move or a cancellation on patient data is handled.
//!
//! An A2b action applies only when every input the artefact binds was read
//! present and none unknown, the grant covers the action on the current
//! program key, the deployment switch read in the action's own transaction
//! is on, and the CDR declared on its last check that it binds a system
//! caller by every restriction (section 11.3). Absent inputs withhold the
//! action; any other missing condition turns it into a proposal.

use std::collections::BTreeMap;

use crate::artefact::ProgramKey;
use crate::automation::approval::Grant;
use crate::automation::class::{A2bAction, Never};
use crate::automation::trigger::{Firing, Trigger};
use crate::decision::{AutomationClass, DecisionRecord, InputState};

/// A grant as the store holds it, with its row id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldGrant {
    /// The `automation_grant` row id.
    pub id: String,
    /// The grant.
    pub grant: Grant,
}

/// The deployment facts an A2b action reads in its own transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deployment {
    /// `unattended_clinical` in the `automation` runtime setting.
    pub unattended_clinical: bool,
    /// Whether the CDR declared `ferroehr-restriction-binds-system` on its
    /// last check.
    pub cdr_binds_system_caller: bool,
}

/// What one A2b action is checked against.
#[derive(Debug, Clone, Copy)]
pub struct A2bCheck<'a> {
    /// The action.
    pub action: A2bAction,
    /// The current artefact hash and OPT hashes of the compiled program.
    pub key: &'a ProgramKey,
    /// The grant the store holds for the artefact, if any.
    pub grant: Option<&'a HeldGrant>,
    /// The deployment facts.
    pub deployment: Deployment,
    /// Whether each bound input was read present, by binding.
    pub inputs: &'a BTreeMap<String, InputState>,
}

/// A condition of an A2b action that does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unmet {
    /// No grant covers the action on the current program key.
    Grant,
    /// The deployment switch is off.
    Switch,
    /// The CDR has not declared that it binds a system caller.
    CdrDeclaration,
}

/// The proof that an A2b action passed every run-time check, which an A2b
/// commit or priority write requires. Only [`authorise`] makes one. Its
/// `Debug` rendering never names the approver.
#[derive(Clone, PartialEq, Eq)]
pub struct Authorised {
    action: A2bAction,
    grant: String,
    approver: String,
}

impl std::fmt::Debug for Authorised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authorised")
            .field("action", &self.action)
            .field("grant", &self.grant)
            .finish_non_exhaustive()
    }
}

impl Authorised {
    /// Returns the action.
    #[must_use]
    pub fn action(&self) -> A2bAction {
        self.action
    }

    /// Returns the id of the grant it ran under.
    #[must_use]
    pub fn grant(&self) -> &str {
        &self.grant
    }

    /// Returns the token subject of the person who approved that grant.
    #[must_use]
    pub fn approver(&self) -> &str {
        &self.approver
    }
}

/// What the run-time check decides for an A2b action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum A2bVerdict {
    /// The action applies unattended.
    Apply(Authorised),
    /// The action becomes an A2a proposal for a clinician to confirm.
    Propose {
        /// Every condition that does not hold.
        unmet: Vec<Unmet>,
    },
    /// Nothing is committed and no priority set: these bound inputs were
    /// read absent or unknown.
    Withhold {
        /// The bindings, in order.
        bindings: Vec<String>,
    },
}

/// Checks one A2b action at run time and writes the outcome into its
/// decision record: the automation class with the grant, or the bindings
/// that withheld it.
pub fn authorise(check: &A2bCheck<'_>, record: &mut DecisionRecord) -> A2bVerdict {
    let withheld: Vec<String> = check
        .inputs
        .iter()
        .filter(|(_, state)| **state != InputState::Present)
        .map(|(binding, _)| binding.clone())
        .collect();
    if !withheld.is_empty() {
        record.automation.class = AutomationClass::A2a;
        record.automation.grant = None;
        record.withheld_by.clone_from(&withheld);
        return A2bVerdict::Withhold { bindings: withheld };
    }
    let grant = check
        .grant
        .filter(|held| held.grant.covers(check.key, check.action));
    let mut unmet = Vec::new();
    if grant.is_none() {
        unmet.push(Unmet::Grant);
    }
    if !check.deployment.unattended_clinical {
        unmet.push(Unmet::Switch);
    }
    if !check.deployment.cdr_binds_system_caller {
        unmet.push(Unmet::CdrDeclaration);
    }
    match grant {
        Some(held) if unmet.is_empty() => {
            record.automation.class = AutomationClass::A2b;
            record.automation.grant = Some(held.id.clone());
            A2bVerdict::Apply(Authorised {
                action: check.action,
                grant: held.id.clone(),
                approver: held.grant.approver().to_owned(),
            })
        }
        _ => {
            record.automation.class = AutomationClass::A2a;
            record.automation.grant = None;
            A2bVerdict::Propose { unmet }
        }
    }
}

/// What a read of the worklist checks before a stored priority orders it
/// (section 10.1).
#[derive(Debug, Clone, Copy)]
pub struct PriorityRead<'a> {
    /// The current key of the artefact that computed the value.
    pub key: &'a ProgramKey,
    /// The enabled grant the store holds for it, if any.
    pub grant: Option<&'a Grant>,
    /// Whether the artefact is active and not halted.
    pub artefact_live: bool,
    /// The deployment facts.
    pub deployment: Deployment,
}

/// Returns whether a stored `worklist_priority` value orders a list now; the
/// list ignores it otherwise and uses the default order.
#[must_use]
pub fn priority_applies(read: &PriorityRead<'_>) -> bool {
    read.grant
        .is_some_and(|grant| grant.covers(read.key, A2bAction::WorklistPriority))
        && read.artefact_live
        && read.deployment.unattended_clinical
        && read.deployment.cdr_binds_system_caller
}

/// A cancellation the engine is asked to make (section 10.4 item 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancellation {
    /// A task cancelled by itself: a handler, a callback, a notification.
    Direct {
        /// Who fires it.
        firing: Firing,
    },
    /// The XOR cancellation of the branches a group decision leaves
    /// unchosen, none of whose tasks a performer commenced (section 7.4).
    Decision {
        /// Who decides.
        firing: Firing,
        /// What the deciding event or condition reads.
        trigger: Trigger,
    },
    /// A resume's cancellation of a task it passes or departs (section 7.8).
    Resume {
        /// Who fires the resume.
        firing: Firing,
        /// Whether patient data can steer the resume.
        steered_by: Trigger,
        /// Whether a performer confirmed the resume's proposal.
        confirmed: bool,
        /// Whether a performer commenced the task.
        commenced: bool,
    },
}

/// What the engine does with a cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelVerdict {
    /// The task is cancelled in the move's transaction.
    Cancel,
    /// The move is posted to a performer as a proposal and changes nothing.
    Propose,
    /// The move holds until the task is terminal through its performer or
    /// its callback.
    Hold,
    /// The engine refuses it.
    Refuse(Never),
}

/// Decides one cancellation: a task is cancelled unattended only as part of
/// a decision or a resume on workflow facts, and a commenced task only by a
/// resume a human action fires or a performer confirms.
#[must_use]
pub fn cancellation(cancel: Cancellation) -> CancelVerdict {
    match cancel {
        Cancellation::Direct {
            firing: Firing::Human,
        }
        | Cancellation::Decision {
            firing: Firing::Human,
            ..
        }
        | Cancellation::Decision {
            trigger: Trigger::Workflow,
            ..
        } => CancelVerdict::Cancel,
        Cancellation::Direct {
            firing: Firing::NonHuman,
        } => CancelVerdict::Refuse(Never::UnattendedCancel),
        Cancellation::Decision { .. }
        | Cancellation::Resume {
            steered_by: Trigger::PatientData,
            confirmed: false,
            ..
        } => CancelVerdict::Propose,
        Cancellation::Resume {
            firing: Firing::NonHuman,
            confirmed: false,
            commenced: true,
            ..
        } => CancelVerdict::Hold,
        Cancellation::Resume { .. } => CancelVerdict::Cancel,
    }
}
