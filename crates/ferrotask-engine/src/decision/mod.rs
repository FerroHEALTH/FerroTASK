// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision record every evaluation writes, as a value
//! (`docs/architecture.md` section 8.4).
//!
//! The record holds references and keyed digests, never a value read, unless
//! the deployment turns value snapshots on. It names the artefact and the
//! engine, the instant, each input by EHR id, composition version uid, path
//! and [`digest::Digest`], each rule with its outcome and reason, the
//! outputs, the automation class with its grant, and the acting party. Its
//! `Debug` rendering names no subject identifier and no snapshot. The store
//! seals the subject identifiers under the EHR's key when it writes the
//! record. Our own design.

pub mod digest;

use std::fmt;

use jiff::ZonedDateTime;

use crate::decision::digest::{Digest, KeyRing};

/// Whether each input's canonical JSON is kept beside its digest; off
/// unless the caller passes the deployment's `value_snapshots` choice from
/// the `decision_record` runtime setting (section 25.11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Snapshots {
    /// Only the digest is kept.
    #[default]
    Off,
    /// The canonical JSON is kept too, for the store to seal under the
    /// EHR's key.
    On,
}

/// The artefact an evaluation ran.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtefactRef {
    /// The declared id, such as `CKID_U25_EGFR`.
    pub id: String,
    /// The version label, such as `v0.1.0`.
    pub version_label: String,
    /// The SHA-256 content hash, as lower-case hexadecimal.
    pub content_hash: String,
}

/// Where one value was read: the subject's EHR, the composition version and
/// the path. The EHR id and the version uid resolve to the subject.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EntryRef {
    /// The EHR id.
    pub ehr_id: String,
    /// The composition version uid.
    pub composition_version_uid: String,
    /// The path of the element inside the composition.
    pub path: String,
}

impl fmt::Debug for EntryRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntryRef")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// One input as the record keeps it.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Input {
    /// The binding gt-code the value was bound to.
    pub binding: String,
    /// Where the value was read.
    pub entry: EntryRef,
    /// The keyed digest of the value's canonical JSON.
    pub digest: Digest,
    /// The canonical JSON itself, only under [`Snapshots::On`].
    pub snapshot: Option<Vec<u8>>,
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Input")
            .field("binding", &self.binding)
            .field("entry", &self.entry)
            .field("digest", &self.digest)
            .field("snapshot", &self.snapshot.as_ref().map(|_| "<sealed>"))
            .finish()
    }
}

/// How a rule or condition came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Its condition held and it ran.
    Fired,
    /// Its condition was false.
    NotFired,
    /// Its condition was unknown, so it did not run (section 6.3).
    Unknown,
    /// It read a multi-valued element outside an aggregate (section 6.4).
    Ambiguous,
}

/// Why a rule or condition came out as it did, by reference and never by
/// value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Reason {
    /// A rule with no `when`, which always fires.
    NoCondition,
    /// Every assertion held.
    Held,
    /// The assertion at this index was false.
    False {
        /// The index of the assertion in its list.
        assertion: usize,
    },
    /// The assertion at this index was unknown, from these inputs.
    Unknown {
        /// The index of the assertion in its list.
        assertion: usize,
        /// The gt-codes of the absent or unknown inputs it read.
        inputs: Vec<String>,
        /// What made it unknown.
        cause: Cause,
    },
    /// The binding left several entries where one value was read.
    Ambiguous {
        /// The binding gt-code.
        binding: String,
        /// How many entries it left.
        entries: usize,
    },
}

/// One rule or condition in the record.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuleOutcome {
    /// The rule's gt-code, or the pre-condition's index as `pre_conditions/<n>`.
    pub rule: String,
    /// The outcome.
    pub outcome: Outcome,
    /// The reason.
    pub reason: Reason,
}

/// What one output came to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum OutputValue {
    /// A value, kept as the keyed digest of its canonical JSON.
    Known {
        /// The digest.
        digest: Digest,
    },
    /// Unknown, so never committed, applied or sent (section 6.3).
    Unknown {
        /// What made it unknown.
        because_of: Cause,
    },
}

/// What made a value unknown (sections 6.3 and 6.6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Cause {
    /// A binding read nothing or could not be known: the root binding.
    Binding {
        /// The binding's gt-code.
        binding: String,
    },
    /// A division by zero or another operation with no finite result.
    NonFinite,
    /// Two values that do not compare, such as quantities in units that do
    /// not convert.
    Incomparable,
}

/// One output in the record.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Output {
    /// The output's gt-code.
    pub element: String,
    /// The path the output binding writes.
    pub path: String,
    /// What it came to.
    pub value: OutputValue,
}

/// The automation class of section 10.1 the outputs fall in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutomationClass {
    /// Bookkeeping.
    A0,
    /// Logistics.
    A1,
    /// Proposals a clinician acts on.
    A2a,
    /// Unattended derived scores and reprioritisation, under a grant.
    A2b,
}

/// The automation class, with the grant an A2b output ran under.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Automation {
    /// The class.
    pub class: AutomationClass,
    /// The id of the A2b grant, for an A2b output.
    pub grant: Option<String>,
}

/// Whether an evaluation read a bound input present (section 10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputState {
    /// Every element the binding names was read with a value.
    Present,
    /// The read returned no entry, or an element with no value.
    Absent,
    /// The read could not be known (sections 5.4 and 6.5).
    Unknown,
}

/// Who the evaluation acted for; its `Debug` rendering names no subject.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Actor {
    /// A person, by the subject of their access token.
    Person {
        /// The subject.
        subject: String,
    },
    /// A process, with the person who approved what it runs.
    Process {
        /// The process, such as a timer or a deployment trigger.
        process: String,
        /// The approver's subject.
        approver: String,
    },
}

impl fmt::Debug for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Person { .. } => f.write_str("Actor::Person"),
            Self::Process { process, .. } => write!(f, "Actor::Process({process})"),
        }
    }
}

/// The decision record of one evaluation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DecisionRecord {
    /// The artefact.
    pub artefact: ArtefactRef,
    /// The engine version that evaluated.
    pub engine_version: String,
    /// The evaluation instant the caller passed in.
    pub instant: ZonedDateTime,
    /// Each input.
    pub inputs: Vec<Input>,
    /// Each rule and pre-condition, in evaluation order.
    pub rules: Vec<RuleOutcome>,
    /// The outputs.
    pub outputs: Vec<Output>,
    /// The automation class and grant.
    pub automation: Automation,
    /// Who the evaluation acted for.
    pub actor: Actor,
    /// The bound inputs read absent or unknown that withheld an A2b output
    /// (section 10.3), by binding.
    pub withheld_by: Vec<String>,
}

impl DecisionRecord {
    /// Starts the record of an evaluation of `artefact` at `instant`.
    #[must_use]
    pub fn new(
        artefact: ArtefactRef,
        instant: ZonedDateTime,
        automation: Automation,
        actor: Actor,
    ) -> Self {
        Self {
            artefact,
            engine_version: env!("CARGO_PKG_VERSION").to_owned(),
            instant,
            inputs: Vec::new(),
            rules: Vec::new(),
            outputs: Vec::new(),
            automation,
            actor,
            withheld_by: Vec::new(),
        }
    }

    /// Records the value read at `entry` for `binding`: its keyed digest,
    /// and under [`Snapshots::On`] its canonical JSON.
    pub fn read(
        &mut self,
        binding: impl Into<String>,
        entry: EntryRef,
        canonical: &[u8],
        keys: &KeyRing,
        snapshots: Snapshots,
    ) {
        self.inputs.push(Input {
            binding: binding.into(),
            entry,
            digest: keys.digest(canonical),
            snapshot: (snapshots == Snapshots::On).then(|| canonical.to_vec()),
        });
    }
}
