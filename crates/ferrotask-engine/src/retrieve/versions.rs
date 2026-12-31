// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Which version of a composition is read, and whose entries count.
//!
//! CDS 3.0.0 draft master06, "Candidates, rows and the anchor": a
//! composition is read in its latest version when that is complete, and
//! otherwise in the nearest complete version below it; a deleted or an
//! inactive version ends the search. [`read`] finds those versions through
//! the CDR port and keeps each one passed over with its [`Standing`], so
//! the retrieve can count its entries. An entry counts when it is about the
//! subject of the EHR ([`about_subject`]).
//!
//! The compiled queries name every version that holds an entry, so a finished
//! version is found below a draft that dropped it, and [`read`] starts from
//! the latest version of each composition they name.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use openehr_query::ast::{ClassExprOperand, ContainsConstraint, ContainsExpr, VersionPredicate};
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
use serde_json::Value;
use serde_json::value::to_raw_value;

use crate::cdr::{
    CdrPort, Column, EhrId, LifecycleCode, PagedError, Rows, VersionAt, VersionContent, VersionUid,
};
use crate::retrieve::compile::{CompiledRequirement, ENTRY_CLASSES};

/// Returns the containment of `contained` in every version, bound to
/// `variable`: `VERSION <variable>[ALL_VERSIONS] CONTAINS <contained>`.
#[must_use]
pub fn every_version(variable: &str, contained: ContainsExpr) -> ContainsExpr {
    ContainsExpr::Contained {
        operand: ClassExprOperand::Version {
            variable: Some(variable.to_owned()),
            predicate: Some(VersionPredicate::All),
        },
        contains: Some(Box::new(ContainsConstraint {
            negated: false,
            expr: contained,
        })),
    }
}

/// What a version read is to the retrieve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The version whose entries are candidates.
    Read,
    /// A version that is not complete, passed over: incomplete, abandoned,
    /// or in another state or none.
    Unfinished,
    /// An inactive version, which ended the search.
    Inactive,
}

/// One version of a composition with its standing.
#[derive(Debug, Clone)]
pub struct Held {
    /// The version's identifier.
    pub uid: VersionUid,
    /// Its standing.
    pub standing: Standing,
    /// When it was committed, `None` when the CDR does not say it.
    pub committed: Option<Timestamp>,
    /// What it holds, never nothing.
    pub content: VersionContent,
}

/// Returns the canonical JSON of what a version holds, null for nothing.
///
/// # Errors
///
/// Returns the serialisation failure of a composition with no canonical
/// JSON.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub fn json(content: &VersionContent) -> Result<Value, serde_json::Error> {
    match content {
        VersionContent::Composition(read) => serde_json::to_value(read.composition()),
        VersionContent::Partial(raw) => serde_json::from_str(raw.get()),
        VersionContent::Nothing => Ok(Value::Null),
    }
}

/// A deletion that ended the search in a composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    /// The deleted version's identifier.
    pub uid: VersionUid,
    /// When it was committed, `None` when the CDR does not say it.
    pub committed: Option<Timestamp>,
    /// The version it follows, which holds what was deleted.
    pub preceding: Option<VersionUid>,
}

/// What the read of the compositions a query names found.
#[derive(Debug, Default)]
pub struct Found {
    /// The versions with content: read, passed over or inactive.
    pub held: Vec<Held>,
    /// The deletions that ended a search.
    pub deleted: Vec<Deletion>,
}

/// Why the versions to read were not found.
#[derive(Debug, thiserror::Error)]
pub enum VersionsError<E: std::error::Error + 'static> {
    /// The CDR failed the query that names the versions.
    #[error("the CDR did not answer the query that names the versions")]
    Query(#[source] PagedError<E>),
    /// The CDR failed the read of a version.
    #[error("the CDR did not answer the read of a composition version")]
    Version(#[source] E),
    /// The CDR gives no composition for a version that its own query or a
    /// later version names, and says of none that it was deleted.
    #[error("the CDR did not give a composition version it names")]
    Missing,
    /// A row names no version in its first column.
    #[error("a row names no composition version")]
    Row,
}

/// Returns the composition version each of `rows` names in its first
/// column.
///
/// # Errors
///
/// Returns [`VersionsError::Row`] for a row that names none.
pub fn named<E: std::error::Error + 'static>(
    rows: &Rows,
) -> Result<Vec<VersionUid>, VersionsError<E>> {
    rows.rows
        .iter()
        .map(|row| {
            // NOTE: CDS draft master06, The compiled query: the first column is `c/uid/value`.
            row.first()
                .and_then(|cell| serde_json::from_str::<String>(cell.get()).ok())
                .map(VersionUid::new)
                .ok_or(VersionsError::Row)
        })
        .collect()
}

/// Reads through `cdr` each composition of `ehr` that `versions` names, in
/// the version the draft reads, with the versions passed over on the way and
/// the deletions that ended a search.
///
/// One composition is read once, from its latest version downwards.
///
/// # Errors
///
/// Returns [`VersionsError`] when the CDR fails a call, and
/// [`VersionsError::Missing`] when it answers `404` or no composition for a
/// version it named that is not deleted: to read that as nothing recorded
/// would tell a rule that an entry the CDR holds is absent.
pub async fn read<C: CdrPort + Sync>(
    cdr: &C,
    ehr: &EhrId,
    versions: Vec<VersionUid>,
) -> Result<Found, VersionsError<C::Error>> {
    let named: BTreeMap<String, VersionUid> = versions
        .into_iter()
        .map(|uid| (uid.object().to_owned(), uid))
        .collect();
    let mut found = Found::default();
    for uid in named.into_values() {
        let mut seen = BTreeSet::new();
        let mut next = Some(VersionAt::LatestOf(uid));
        while let Some(at) = next.take() {
            let Some(version) = cdr
                .version(ehr, &at)
                .await
                .map_err(VersionsError::Version)?
            else {
                return Err(VersionsError::Missing);
            };
            if !seen.insert(version.uid.clone()) {
                break;
            }
            let standing = match version.state {
                LifecycleCode::Complete => Standing::Read,
                LifecycleCode::Incomplete | LifecycleCode::Abandoned | LifecycleCode::Other => {
                    Standing::Unfinished
                }
                LifecycleCode::Inactive => Standing::Inactive,
                LifecycleCode::Deleted => {
                    found.deleted.push(Deletion {
                        uid: version.uid,
                        committed: version.committed,
                        preceding: version.preceding,
                    });
                    break;
                }
            };
            if matches!(version.content, VersionContent::Nothing) {
                return Err(VersionsError::Missing);
            }
            found.held.push(Held {
                uid: version.uid,
                standing,
                committed: version.committed,
                content: version.content,
            });
            if standing == Standing::Unfinished {
                next = version.preceding.map(VersionAt::Uid);
            }
        }
    }
    Ok(found)
}

/// What FerroTASK stamped on an entry of a decision module's output it
/// committed (`docs/architecture.md` section 9.4).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    /// The commit key, `ENTRY.workflow_id`.
    pub key: String,
    /// The module, `CARE_ENTRY.guideline_id`.
    pub module: String,
}

/// Returns the stamp of `entry`, in canonical JSON, or `None` for an entry
/// that is no decision module's output FerroTASK committed.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
#[must_use]
pub fn stamp(entry: &Value) -> Option<Stamp> {
    let reference = |attribute: &str| {
        let reference = entry.get(attribute)?;
        let ours = reference.get("namespace").and_then(Value::as_str) == Some("ferrotask");
        let value = reference.pointer("/id/value")?.as_str()?;
        ours.then(|| value.to_owned())
    };
    Some(Stamp {
        module: reference("guideline_id")?,
        key: reference("workflow_id")?,
    })
}

/// Returns the entries under a composition's `content` and its sections'
/// `items`, in depth-first order, from its canonical JSON.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
#[must_use]
pub fn entries(composition: Value) -> Vec<Value> {
    fn collect(mut node: Value, out: &mut Vec<Value>) {
        for member in ["content", "items"] {
            let Some(Value::Array(children)) = node.get_mut(member).map(Value::take) else {
                continue;
            };
            for child in children {
                let class = child
                    .get("_type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if ENTRY_CLASSES.contains(&class) {
                    out.push(child);
                } else {
                    collect(child, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    collect(composition, &mut out);
    out
}

/// Returns the template id a composition in canonical JSON names.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
#[must_use]
pub fn template_id(composition: &Value) -> Option<&str> {
    composition
        .pointer("/archetype_details/template_id/value")?
        .as_str()
}

/// Returns whether `entry`, in canonical JSON, is about the subject of the
/// EHR: its `subject` is a `PARTY_SELF`, or a `PARTY_RELATED` whose
/// `relationship` is `openehr::0` (self).
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
#[must_use]
pub fn about_subject(entry: &Value) -> bool {
    let Some(subject) = entry.get("subject") else {
        return false;
    };
    match subject.get("_type").and_then(Value::as_str) {
        Some("PARTY_SELF") => true,
        Some("PARTY_RELATED") => {
            // NOTE: RM Common IM, PARTY_RELATED.relationship: "If it is the patient, coded as self"; the openEHR group "subject relationship" codes self as 0.
            let code = subject.pointer("/relationship/defining_code");
            let read = |path: &str| code.and_then(|code| code.pointer(path)?.as_str());
            read("/terminology_id/value") == Some("openehr") && read("/code_string") == Some("0")
        }
        _ => false,
    }
}

/// Returns `held` as the rows `requirement`'s compiled query answers.
///
/// There is one row per entry of its archetype about the subject in a
/// version read, with the version identifier, the composition's start time
/// and the entry.
///
/// # Errors
///
/// Returns the serialisation failure of a composition with no canonical
/// JSON.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub fn rows(requirement: &CompiledRequirement, held: &[Held]) -> Result<Rows, serde_json::Error> {
    let mut rows = Vec::new();
    for version in held.iter().filter(|held| held.standing == Standing::Read) {
        let composition = json(&version.content)?;
        if requirement
            .template_id()
            .is_some_and(|named| template_id(&composition) != Some(named))
        {
            continue;
        }
        let start = composition.pointer("/context/start_time").cloned();
        for entry in entries(composition) {
            let archetype = entry.get("archetype_node_id").and_then(Value::as_str);
            if archetype == Some(requirement.archetype_id()) && about_subject(&entry) {
                rows.push(vec![
                    to_raw_value(version.uid.as_str())?,
                    to_raw_value(&start)?,
                    to_raw_value(&entry)?,
                ]);
            }
        }
    }
    let column = |name: &str| Column {
        name: name.to_owned(),
        path: None,
    };
    Ok(Rows {
        columns: ["#0", "#1", "#2"].map(column).into(),
        rows,
    })
}
