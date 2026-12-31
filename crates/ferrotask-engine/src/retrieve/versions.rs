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
//! The compiled queries find an entry in latest versions alone, so an
//! unfinished version that dropped an entry would hide a finished one.
//! [`read`] therefore also asks [`unfinished_query`] for the compositions
//! whose latest version is not known to be complete.

use std::collections::{BTreeMap, BTreeSet};

#[expect(
    clippy::disallowed_types,
    reason = "an entry is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
use serde_json::Value;
use serde_json::value::to_raw_value;

use crate::cdr::{
    CdrPort, Column, CompositionVersion, EhrId, LifecycleCode, PagedError, Parameter, QueryRequest,
    Rows, StoredQuery, VersionUid, query_all,
};
use crate::retrieve::compile::{CompiledRequirement, EHR_PARAMETER, ENTRY_CLASSES};

/// The AQL of [`unfinished_query`].
const UNFINISHED: &str = "SELECT v/uid/value AS version_uid \
FROM EHR e[ehr_id/value=$ehr_id] CONTAINS VERSION v[LATEST_VERSION] CONTAINS COMPOSITION c \
WHERE NOT EXISTS v/lifecycle_state/defining_code/code_string \
OR v/lifecycle_state/defining_code/code_string != '532' \
ORDER BY v/uid/value ASC";

/// Returns the stored query that names the compositions of one EHR whose
/// latest version is not known to be complete.
#[must_use]
pub fn unfinished_query() -> StoredQuery {
    StoredQuery::named(UNFINISHED)
}

/// Returns the request that runs [`unfinished_query`] for `ehr`.
#[must_use]
pub fn unfinished_request(ehr: &EhrId) -> QueryRequest {
    let mut request = QueryRequest::new(unfinished_query().query().clone());
    request.ehr = Some(ehr.clone());
    request.parameters.insert(
        EHR_PARAMETER.to_owned(),
        Parameter::Text(ehr.as_str().to_owned()),
    );
    request
}

/// What a version read is to the retrieve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The version whose entries are candidates.
    Read,
    /// An incomplete version, or one of a state the draft does not name,
    /// passed over.
    Unfinished,
    /// An abandoned version, passed over.
    Abandoned,
    /// An inactive version, which ended the search.
    Inactive,
}

/// One version of a composition with its standing.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    /// The version's identifier.
    pub uid: VersionUid,
    /// Its standing.
    pub standing: Standing,
    /// Its composition.
    pub composition: CompositionVersion,
}

/// Why the versions to read were not found.
#[derive(Debug, thiserror::Error)]
pub enum VersionsError<E: std::error::Error + 'static> {
    /// The CDR failed the query for the unfinished versions.
    #[error("the CDR did not answer the query for the unfinished versions")]
    Query(#[source] PagedError<E>),
    /// The CDR failed the read of a version.
    #[error("the CDR did not answer the read of a composition version")]
    Version(#[source] E),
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

/// Reads through `cdr` each composition of `ehr` that `latest` names or
/// whose latest version is not known to be complete, in the version the
/// draft reads, with the versions passed over on the way.
///
/// One composition is read once: a later name of it replaces an earlier
/// one, and the unfinished versions are asked for last. A version the CDR
/// no longer answers ends the search as a deletion does.
///
/// # Errors
///
/// Returns [`VersionsError`] when the CDR fails a call or names no version.
pub async fn read<C: CdrPort + Sync>(
    cdr: &C,
    ehr: &EhrId,
    latest: Vec<VersionUid>,
) -> Result<Vec<Held>, VersionsError<C::Error>> {
    let unfinished = query_all(cdr, &unfinished_request(ehr))
        .await
        .map_err(VersionsError::Query)?;
    let heads: BTreeMap<String, VersionUid> = latest
        .into_iter()
        .chain(named(&unfinished)?)
        .map(|uid| (uid.object().to_owned(), uid))
        .collect();
    let mut held = Vec::with_capacity(heads.len());
    for head in heads.into_values() {
        let mut seen = BTreeSet::new();
        let mut next = Some(head);
        while let Some(uid) = next.take() {
            if !seen.insert(uid.clone()) {
                break;
            }
            let Some(version) = cdr
                .version(ehr, &uid)
                .await
                .map_err(VersionsError::Version)?
            else {
                break;
            };
            let standing = match version.state {
                LifecycleCode::Complete => Standing::Read,
                LifecycleCode::Incomplete | LifecycleCode::Other => Standing::Unfinished,
                LifecycleCode::Abandoned => Standing::Abandoned,
                LifecycleCode::Inactive => Standing::Inactive,
                LifecycleCode::Deleted => break,
            };
            if let Some(composition) = version.composition {
                held.push(Held {
                    uid,
                    standing,
                    composition,
                });
            }
            if matches!(standing, Standing::Unfinished | Standing::Abandoned) {
                next = version.preceding;
            }
        }
    }
    Ok(held)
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
        let composition = version.composition.composition();
        let template = composition
            .archetype_details
            .as_ref()
            .and_then(|details| details.template_id.as_ref())
            .map(|id| id.value.as_str());
        if requirement
            .template_id()
            .is_some_and(|named| template != Some(named))
        {
            continue;
        }
        let start = composition
            .context
            .as_ref()
            .map(|context| &context.start_time);
        for entry in entries(serde_json::to_value(composition)?) {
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
