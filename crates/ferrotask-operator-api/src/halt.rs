// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt documents of the REST API: the halts in force, the commit
//! points they hold, a new halt and a decision on a held point
//! (`docs/architecture.md` sections 12 and 25.10).
//!
//! A held commit point names the CDR status, the typed refusal class and
//! the request id of its last attempt, never the CDR's body (section 9.1).
//! No specification governs the binding of a halt: our own design.

use serde::{Deserialize, Serialize};

/// `GET /halt`: the halts in force and one page of the held commit points.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Halts {
    /// Whether the global halt is in force.
    pub global: bool,
    /// Whether safe mode is in force after a restore (section 25.1).
    pub safe_mode: bool,
    /// The declared ids of the halted artefacts.
    pub artefacts: Vec<String>,
    /// The commit points a halt holds.
    pub held_commits: Vec<HeldCommit>,
}

/// One commit point a halt holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HeldCommit {
    /// The commit point's own id, a UUID.
    pub commit_id: String,
    /// The content hash of the artefact that generated it, in hexadecimal.
    pub artefact: String,
    /// The template of the composition it commits.
    pub template_id: String,
    /// The CDR's status on its last attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdr_status: Option<i16>,
    /// The typed refusal class of its last attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_class: Option<String>,
    /// The request id its last attempt sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `POST /halt`: halts one artefact, or every artefact when `definition`
/// is absent.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SetHalt {
    /// The declared id of the artefact halted; the global halt when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
    /// Why it is halted.
    pub reason: String,
}

/// `POST /held_commit/{commit_id}/decision`: releases or discards a held
/// commit point, once its halt is released.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PointDecision {
    /// What is decided.
    pub outcome: PointOutcome,
    /// Why.
    pub reason: String,
}

/// What a decision on a held commit point asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointOutcome {
    /// Commit it, after reconciling it by its key.
    Release,
    /// Discard it with the recorded reason.
    Discard,
}

/// What a decision on a held commit point came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PointDecided {
    /// Released to the commit lane.
    Released,
    /// Discarded.
    Discarded,
    /// The CDR already held it, so it is recorded as committed.
    Committed,
}
