// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the REST API answers about an artefact: its listing, its approval
//! and grant records and its load report (`docs/architecture.md` sections
//! 10.2, 10.3, 11.1 and 12).
//!
//! The console reads these at the artefact's own REST addresses under the
//! `plan-` and `module-` scopes, `GET /definition`, `GET
//! /definition/{id}/approval` and `GET /definition/{id}?view=load_report`,
//! and the server writes them through these types. None carries instance
//! data: an artefact is a definition, never a patient's record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::lifecycle::LifecycleState;
use crate::settings::schema::ArtefactKind;

/// The approval state of an artefact: its latest approval row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    /// Uploaded and not yet approved.
    Draft,
    /// Approved for use.
    Approved,
    /// Retired: no new instance or evaluation starts, and no grant acts.
    Retired,
}

/// One artefact as `GET /definition` lists it, without its content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Artefact {
    /// The content hash, lower-case hexadecimal.
    pub content_hash: String,
    /// A work plan definition or a decision module.
    pub kind: ArtefactKind,
    /// The complete identifier it is loaded under.
    pub declared_id: String,
    /// Its version label.
    pub version_label: String,
    /// The authors its `description` names.
    pub authors: Vec<String>,
    /// Its approval state.
    pub approval_state: ApprovalState,
    /// The lifecycle state it is in now, after any `set_lifecycle_state`
    /// move (PROC 2.0.0 draft, "Versioning"), absent when its description
    /// declares none and it was never moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifecycle_state: Option<LifecycleState>,
    /// When it was uploaded, RFC 3339.
    pub uploaded_at: String,
}

/// One part of a work plan the server does not carry out by itself.
///
/// A task waits `available` until a person acts on it, and a variable a
/// `DECISION_CALL` fills keeps no value.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NotStarted {
    /// Its JSON pointer in the definition.
    pub path: String,
    /// Its class: a task's, or `EXTERNAL_VARIABLE`.
    pub class: String,
}

/// One artefact as `GET /definition/{id}` answers it: its listing's
/// members, what the server does not start of it and its definition, the
/// draft's JSON as the server holds it.
///
/// A reader refuses a member neither names, as [`Artefact`] does.
#[derive(Debug, Clone, Serialize)]
pub struct Described {
    /// The artefact's listing.
    #[serde(flatten)]
    pub artefact: Artefact,
    /// The parts of it the server does not start by itself.
    pub not_started: Vec<NotStarted>,
    /// The work plan, task definition or decision module, as JSON.
    pub definition: Box<serde_json::value::RawValue>,
}

impl<'de> Deserialize<'de> for Described {
    #[expect(
        clippy::disallowed_types,
        reason = "the wire seam: the members are held as JSON until the listing's are read"
    )]
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        // NOTE: <https://serde.rs/container-attrs.html#deny_unknown_fields>: it does not
        // combine with `flatten`, so the listing is read alone once the other members are out.
        let mut members = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let not_started = members
            .remove("not_started")
            .ok_or_else(|| D::Error::missing_field("not_started"))?;
        let not_started = Vec::<NotStarted>::deserialize(not_started).map_err(D::Error::custom)?;
        let definition = members
            .remove("definition")
            .ok_or_else(|| D::Error::missing_field("definition"))?;
        let definition = serde_json::value::to_raw_value(&definition).map_err(D::Error::custom)?;
        let artefact =
            Artefact::deserialize(serde_json::Value::Object(members)).map_err(D::Error::custom)?;
        Ok(Self {
            artefact,
            not_started,
            definition,
        })
    }
}

/// One of an artefact's approval records, by its `_type`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "_type")]
pub enum ApprovalRecord {
    /// An approval or retirement row.
    #[serde(rename = "APPROVAL")]
    Approval(Approval),
    /// An A2b grant.
    #[serde(rename = "AUTOMATION_GRANT")]
    Grant(Grant),
    /// The withdrawal of a grant.
    #[serde(rename = "GRANT_WITHDRAWAL")]
    Withdrawal(Grant),
}

/// An approval or retirement row.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// The row's id.
    pub uid: String,
    /// The artefact's content hash.
    pub artefact: String,
    /// The state the row moved the artefact to.
    pub state: String,
    /// The subject of the person who approved or retired it.
    pub approver: String,
    /// The role they acted in.
    pub role: String,
    /// When, RFC 3339.
    pub at: String,
    /// Why.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
    /// The class confirmed for each output and operation.
    pub action_classes: BTreeMap<String, String>,
    /// The hashes of the OPTs it was approved against.
    pub templates: Vec<String>,
}

/// An A2b grant row or its withdrawal (section 10.2).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// The row's id, `grant-{n}`.
    pub uid: String,
    /// The artefact's content hash.
    pub artefact: String,
    /// The grant's state.
    pub state: String,
    /// The grant a withdrawal withdraws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdraws: Option<String>,
    /// The `score` outputs it covers.
    pub outputs: Vec<String>,
    /// The tasks whose priority it covers.
    pub tasks: Vec<String>,
    /// The subject of the clinical approver.
    pub approver: String,
    /// When, RFC 3339.
    pub at: String,
    /// Why.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
    /// The GDPR Art 22(2) ground, the CDS draft's `ART22_GROUND`.
    pub art22: String,
    /// The GDPR Art 9(2) ground, the CDS draft's `ART9_GROUND`.
    pub art9: String,
    /// The reference to the suitable measures.
    pub measures_reference: String,
    /// The reference to the controller's Art 35 assessment.
    pub assessment_reference: String,
    /// The hashes of the OPTs it is keyed on.
    pub templates: Vec<String>,
}

/// How the automation policy handles an output or a dispatch (section
/// 10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Handling {
    /// A person acts on it under their own identity.
    Attended,
    /// A performer carries it out on the worklist.
    Manual,
    /// A1: the engine makes it unattended as logistics.
    Logistics,
    /// A2a: a proposal that changes nothing until a person acts.
    Proposal,
    /// A2b: unattended only when every check of CDS master03 holds.
    Grantable,
}

/// One output or dispatch of a load report.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Handled {
    /// The JSON pointer of the element in the artefact.
    pub path: String,
    /// The output's name, for an output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The action class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// The `service/operation` a dispatch calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// How the policy handles it.
    pub handling: Handling,
}

/// The automation policy's load report of an artefact under the current
/// `systems` setting: every output and dispatch with its handling and the
/// A2b actions a grant may cover, or every element it refuses.
///
/// Of a work plan or task definition it also names each engine move and
/// whether a person confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LoadReport {
    /// The outputs, empty when the artefact is refused.
    pub outputs: Vec<Handled>,
    /// The dispatches, empty when the artefact is refused.
    pub dispatches: Vec<Handled>,
    /// The A2b actions a grant may cover.
    pub a2b: Vec<String>,
    /// Each refused element, its JSON pointer and why.
    pub refusals: Vec<String>,
    /// The engine moves of a work plan or task definition, in document
    /// order; empty for a decision module.
    pub moves: Vec<Move>,
}

/// The kind of an engine move, named by the definition element that holds
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveKind {
    /// An enable: a `START_SPEC`'s preconditions or one of its state
    /// triggers.
    Start,
    /// An exit: an `EXIT_SPEC`'s condition or one of its state triggers.
    Exit,
    /// A `CHOICE_GROUP`'s choice: its guards, its `selector` or a branch's
    /// state trigger.
    Choice,
    /// The end of a repeat: a state trigger in a `REPEAT_SPEC`'s `until`.
    Repeat,
    /// A dispatch: a `DISPATCH_TASK`'s call arguments.
    Dispatch,
    /// A task's `priority`.
    Priority,
}

/// One engine move of a work plan or task definition and whether a person
/// confirms it, as the loader derives it from what the move reads.
// NOTE: PROC 2.0.0 draft, "Engine moves, confirmation and the never-list": a move derived from patient data is a `PROPOSAL` a person confirms, and one from workflow facts takes effect at once.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    /// The JSON pointer of the element that holds the move: the start,
    /// exit, state trigger, choice group or task, or a task's `priority`.
    pub path: String,
    /// What the move is.
    pub kind: MoveKind,
    /// The `CONFIRMATION_POLICY` value in force for it, absent where the
    /// definition states none, which reads as `required`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
    /// Whether a person confirms it: it reads a patient-derived variable.
    pub person_confirms: bool,
    /// Whether an authorisation of the implementation lifts the person's
    /// confirmation, which holds only for a priority a person confirms.
    pub authorisation_lifts: bool,
}
