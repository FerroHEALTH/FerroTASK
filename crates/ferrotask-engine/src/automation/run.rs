// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run-time checks of `docs/architecture.md` section 10.3.
//!
//! They decide whether an A2b action applies, which change ended the
//! authorisation of an applied worklist priority and what its revert sets
//! back, and how a cancellation is handled.
//!
//! An A2b action applies only when every input and data requirement was
//! read present and none unknown, the grant covers the action on the current
//! program key, the deployment switch read in the action's own transaction
//! is on, and the CDR declared on its last check that it binds a system
//! caller by every restriction (section 11.3). Absent inputs withhold the
//! action; any other missing condition turns it into a proposal.

use std::collections::BTreeMap;

use crate::artefact::ProgramKey;
use crate::automation::approval::Grant;
use crate::automation::class::{A2bAction, Never};
use crate::automation::trigger::{Firing, Trigger};
use crate::worklist::Priority;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

/// Whether an evaluation read an input or data requirement present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    /// Every element the input or requirement names was read with a value.
    Present,
    /// The read returned no entry, or an element with no value.
    Absent,
    /// The read could not be known.
    Unknown,
}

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
    /// Whether each input and data requirement was read present, by name
    /// (CDS 3.0.0 draft master13, `A-INPUTS`).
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
    /// Nothing is committed and no priority set: these inputs were read
    /// absent or unknown.
    Withhold {
        /// The inputs, in order.
        inputs: Vec<String>,
    },
}

/// Checks one A2b action at run time: it applies under its grant, becomes a
/// proposal, or is withheld by the inputs read absent or unknown.
#[must_use]
pub fn authorise(check: &A2bCheck<'_>) -> A2bVerdict {
    let withheld: Vec<String> = check
        .inputs
        .iter()
        .filter(|(_, state)| **state != InputState::Present)
        .map(|(input, _)| input.clone())
        .collect();
    if !withheld.is_empty() {
        return A2bVerdict::Withhold { inputs: withheld };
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
        Some(held) if unmet.is_empty() => A2bVerdict::Apply(Authorised {
            action: check.action,
            grant: held.id.clone(),
            approver: held.grant.approver().to_owned(),
        }),
        _ => A2bVerdict::Propose { unmet },
    }
}

/// A grant the store found on exactly the current program, with the A2b
/// actions it names.
#[derive(Clone, Copy)]
pub struct StoredGrant<'a> {
    /// The `automation_grant` row id.
    pub id: &'a str,
    /// The A2b actions it names, by action class.
    pub actions: &'a [String],
    /// The token subject of its approver.
    pub approver: &'a str,
}

impl std::fmt::Debug for StoredGrant<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredGrant")
            .field("id", &self.id)
            .field("actions", &self.actions)
            .finish_non_exhaustive()
    }
}

/// Checks one A2b action at run time against a grant the store read.
///
/// It is the check of [`authorise`] for a caller that matched the grant to
/// the program key in its own transaction (`docs/architecture.md` section
/// 10.3), so the proof an A2b commit needs is still made here alone.
#[must_use]
pub fn authorise_stored(
    action: A2bAction,
    grant: Option<StoredGrant<'_>>,
    deployment: Deployment,
    inputs: &BTreeMap<String, InputState>,
) -> A2bVerdict {
    let withheld: Vec<String> = inputs
        .iter()
        .filter(|(_, state)| **state != InputState::Present)
        .map(|(input, _)| input.clone())
        .collect();
    if !withheld.is_empty() {
        return A2bVerdict::Withhold { inputs: withheld };
    }
    let grant = grant.filter(|held| {
        held.actions
            .iter()
            .any(|named| named.as_str() == action.class().as_str())
    });
    let mut unmet = Vec::new();
    if grant.is_none() {
        unmet.push(Unmet::Grant);
    }
    if !deployment.unattended_clinical {
        unmet.push(Unmet::Switch);
    }
    if !deployment.cdr_binds_system_caller {
        unmet.push(Unmet::CdrDeclaration);
    }
    match grant {
        Some(held) if unmet.is_empty() => A2bVerdict::Apply(Authorised {
            action,
            grant: held.id.to_owned(),
            approver: held.approver.to_owned(),
        }),
        _ => A2bVerdict::Propose { unmet },
    }
}

/// The change that ended the authorisation of an applied worklist
/// priority (section 10.1), which reverts it to the priority before the act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RevertCause {
    /// The grant was withdrawn.
    Withdrawal,
    /// The grant lapsed: the artefact or an OPT changed, or the deployment
    /// no longer serves the artefact.
    Lapse,
    /// The artefact was retired.
    Retirement,
    /// The artefact or every artefact is halted.
    Halt,
    /// The module's or the deployment's ceiling is below
    /// `unattended_derived`.
    Ceiling,
    /// The deployment switch is off.
    Switch,
    /// The CDR no longer declares that it binds a system caller by every
    /// restriction.
    Declaration,
    /// The data subject contested the decision under GDPR Art 22(3).
    Contest,
}

impl RevertCause {
    /// Every cause [`revert_cause`] gives, in the order it checks them; a
    /// contest is a person's act and no standing.
    pub const ALL: [Self; 7] = [
        Self::Retirement,
        Self::Withdrawal,
        Self::Lapse,
        Self::Halt,
        Self::Ceiling,
        Self::Switch,
        Self::Declaration,
    ];

    /// Returns the cause as the store and the history name it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Withdrawal => "withdrawal",
            Self::Lapse => "lapse",
            Self::Retirement => "retirement",
            Self::Halt => "halt",
            Self::Ceiling => "ceiling",
            Self::Switch => "switch",
            Self::Declaration => "declaration",
            Self::Contest => "contest",
        }
    }

    /// Returns the comment the revert's `priority_set` event carries.
    #[must_use]
    pub const fn comment(self) -> &'static str {
        match self {
            Self::Withdrawal => "worklist_priority reverted: the grant was withdrawn",
            Self::Lapse => "worklist_priority reverted: the grant lapsed",
            Self::Retirement => "worklist_priority reverted: the artefact was retired",
            Self::Halt => "worklist_priority reverted: the artefact is halted",
            Self::Ceiling => "worklist_priority reverted: a ceiling is below unattended_derived",
            Self::Switch => "worklist_priority reverted: the deployment switch is off",
            Self::Declaration => {
                "worklist_priority reverted: the CDR no longer declares it binds a system caller"
            }
            Self::Contest => "worklist_priority reverted: the decision was contested",
        }
    }
}

/// Where the grant an applied priority ran under stands now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantStanding {
    /// It is the current grant on the program and names the output.
    Held,
    /// It was withdrawn.
    Withdrawn,
    /// It no longer covers the current program.
    Lapsed,
    /// Its artefact was retired.
    Retired,
}

/// What an applied worklist priority's authorisation stands on now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// The grant it ran under.
    pub grant: GrantStanding,
    /// Whether its artefact or every artefact is halted.
    pub halted: bool,
    /// Whether both ceilings are still `unattended_derived`.
    pub ceilings: bool,
    /// The deployment facts.
    pub deployment: Deployment,
}

/// Returns the change that ended the authorisation of an applied worklist
/// priority, `None` while every condition of section 10.1 still holds.
#[must_use]
pub fn revert_cause(standing: Standing) -> Option<RevertCause> {
    match standing.grant {
        GrantStanding::Retired => return Some(RevertCause::Retirement),
        GrantStanding::Withdrawn => return Some(RevertCause::Withdrawal),
        GrantStanding::Lapsed => return Some(RevertCause::Lapse),
        GrantStanding::Held => {}
    }
    if standing.halted {
        Some(RevertCause::Halt)
    } else if !standing.ceilings {
        Some(RevertCause::Ceiling)
    } else if !standing.deployment.unattended_clinical {
        Some(RevertCause::Switch)
    } else if !standing.deployment.cdr_binds_system_caller {
        Some(RevertCause::Declaration)
    } else {
        None
    }
}

/// What a revert does to one task an unattended act set a priority on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revert {
    /// The task still carries the act's value: set this priority back, none
    /// when the task had none before the act.
    SetBack(Option<Priority>),
    /// A performer has replaced the act's value, which stays as they set
    /// it.
    Stays,
}

/// Returns what a revert does to a task whose priority is now `current`,
/// after an unattended act set `applied` over `prior`.
#[must_use]
pub fn reverted(
    current: Option<&DvCodedText>,
    applied: Priority,
    prior: Option<Priority>,
) -> Revert {
    if current.and_then(Priority::of) == Some(applied) {
        Revert::SetBack(prior)
    } else {
        Revert::Stays
    }
}

/// A cancellation the engine is asked to make (section 10.4 item 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancellation {
    /// A `cancel` of the task itself.
    Direct {
        /// Who fires it.
        firing: Firing,
    },
    /// The end of the task's scope by an exit, a timeout, a join or the end
    /// of its execution (section 7.5, the scope-exit table).
    ScopeExit {
        /// What the cause reads.
        trigger: Trigger,
        /// Whether a performer confirmed the cause's `PROPOSAL`.
        confirmed: bool,
        /// Whether the task is a person's `underway` or `suspended` task.
        started: bool,
    },
}

/// What the engine does with a cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelVerdict {
    /// The task is cancelled in the move's transaction.
    Cancel,
    /// The cause is posted to a performer as a proposal and changes nothing.
    Propose,
    /// The task is held through a `HOLD` until its owner acknowledges it or
    /// `hold_until` passes.
    Hold,
    /// The engine refuses it.
    Refuse(Never),
}

/// Decides one cancellation by the PROC 2.0.0 draft's rules.
///
/// A person cancels a task, and the engine never does by itself; a scope's
/// end derived from patient data is a proposal until a performer confirms
/// it; and a person's started task is only ever held ("Engine moves,
/// confirmation and the never-list", "Interruption of underway work").
#[must_use]
pub fn cancellation(cancel: Cancellation) -> CancelVerdict {
    match cancel {
        Cancellation::Direct {
            firing: Firing::NonHuman,
        } => CancelVerdict::Refuse(Never::UnattendedCancel),
        Cancellation::ScopeExit {
            trigger: Trigger::PatientData,
            confirmed: false,
            ..
        } => CancelVerdict::Propose,
        Cancellation::ScopeExit { started: true, .. } => CancelVerdict::Hold,
        Cancellation::Direct {
            firing: Firing::Human,
        }
        | Cancellation::ScopeExit { .. } => CancelVerdict::Cancel,
    }
}
