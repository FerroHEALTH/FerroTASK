// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The AQL poller's query: the portable baseline of change detection
//! (`docs/architecture.md` section 9.3).
//!
//! Every ITS-REST CDR answers AQL over `commit_audit/time_committed`.
//! FerroTASK registers one system query, [`stored`], and runs only
//! that stored version, from a `$since` instant: every composition version
//! committed at or after it, oldest first, with its lifecycle state. An
//! incomplete or abandoned version is no change ([`page`]). Delivery is at least once: the
//! versions committed at the instant a page ends come again on the next
//! page. The poller's token asks for the right to register and run that one
//! query and for read on exactly the templates the deployments watch
//! ([`scopes`]), since a query returns a composition only where a
//! `composition-<template>` read scope covers it (FerroEHR book,
//! `explanation/smart-scopes.md`). AQL polling sees no deletion. No
//! specification governs this: our own design over AQL 1.1.

use std::collections::BTreeSet;

use jiff::Timestamp;
use serde_json::value::RawValue;

use crate::cdr::{
    ContributionUid, EhrId, LifecycleCode, Parameter, QueryRequest, Rows, StoredQuery, VersionUid,
};
use crate::change::{ChangeEvent, ChangedVersion, EventKind, FeedDomain};
use crate::retrieve::compile::EHR_PARAMETER;

/// The AQL text of the change query.
const AQL: &str = "SELECT e/ehr_id/value AS ehr_id, \
v/contribution/id/value AS contribution_id, \
v/commit_audit/time_committed/value AS committed_at, \
v/uid/value AS version_uid, \
v/commit_audit/change_type/defining_code/code_string AS change_type, \
c/archetype_details/template_id/value AS template_id, \
v/lifecycle_state/defining_code/code_string AS lifecycle_state \
FROM EHR e CONTAINS VERSION v[ALL_VERSIONS] CONTAINS COMPOSITION c \
WHERE v/commit_audit/time_committed/value >= $since \
ORDER BY v/commit_audit/time_committed/value ASC";

/// The AQL text of the query that names the lifecycle state of each
/// composition version of one contribution.
const COMMITTED: &str = "SELECT v/uid/value AS version_uid, \
v/lifecycle_state/defining_code/code_string AS lifecycle_state \
FROM EHR e[ehr_id/value=$ehr_id] CONTAINS VERSION v[ALL_VERSIONS] CONTAINS COMPOSITION c \
WHERE v/contribution/id/value = $contribution_id \
ORDER BY v/uid/value ASC";

/// The columns [`AQL`] selects, in order.
const COLUMNS: [&str; 7] = [
    "ehr_id",
    "contribution_id",
    "committed_at",
    "version_uid",
    "change_type",
    "template_id",
    "lifecycle_state",
];

/// Returns the stored query the poller registers and runs.
#[must_use]
pub fn stored() -> StoredQuery {
    StoredQuery::named(AQL)
}

/// Returns the stored query that names the lifecycle states of one
/// contribution's composition versions, which a change feed's event does
/// not carry (section 9.3).
#[must_use]
pub fn committed() -> StoredQuery {
    StoredQuery::named(COMMITTED)
}

/// Returns the request that runs [`committed`] for `contribution` in `ehr`.
#[must_use]
pub fn committed_request(ehr: &EhrId, contribution: &ContributionUid) -> QueryRequest {
    let mut request = QueryRequest::new(committed().query().clone());
    request.ehr = Some(ehr.clone());
    request.parameters.extend([
        (
            EHR_PARAMETER.to_owned(),
            Parameter::Text(ehr.as_str().to_owned()),
        ),
        (
            "contribution_id".to_owned(),
            Parameter::Text(contribution.as_str().to_owned()),
        ),
    ]);
    request
}

/// Whether a version in `state` is no change: an incomplete or abandoned
/// one (PROC 2.0.0 draft, "Data requirements and change detection").
fn no_change(state: Option<&str>) -> bool {
    matches!(
        LifecycleCode::of(state),
        LifecycleCode::Incomplete | LifecycleCode::Abandoned
    )
}

/// Returns the versioned objects of which `rows`, the answer to
/// [`committed_request`], names an incomplete or abandoned version.
///
/// # Errors
///
/// Returns [`PollError`] for a cell of another shape.
pub fn unfinished_objects(rows: &Rows) -> Result<BTreeSet<String>, PollError> {
    let mut objects = BTreeSet::new();
    for row in &rows.rows {
        let cell = |index: usize| row.get(index).map(Box::as_ref);
        let version = VersionUid::new(text(cell(0), "version_uid")?);
        if no_change(optional(cell(1), "lifecycle_state")?.as_deref()) {
            objects.insert(version.object().to_owned());
        }
    }
    Ok(objects)
}

/// Returns the request for the versions committed at or after `since`,
/// from row `offset`, at most `fetch` rows.
#[must_use]
pub fn request(since: Timestamp, offset: u32, fetch: u32) -> QueryRequest {
    let mut request = QueryRequest::new(stored().query().clone());
    request
        .parameters
        .insert("since".to_owned(), Parameter::Text(since.to_string()));
    request.offset = Some(offset);
    request.fetch = Some(fetch);
    request
}

/// Returns the token scope the poller asks for: the right to register and
/// run [`stored`] and read on each of `templates`, and nothing
/// broader.
#[must_use]
pub fn scopes(templates: &BTreeSet<String>) -> String {
    let mut scopes = vec![stored().system_scope()];
    scopes.extend(
        templates
            .iter()
            .map(|template| format!("system/composition-{template}.r")),
    );
    scopes.join(" ")
}

/// A page of the poller's query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// One commit event per version row that is a change, oldest first.
    pub events: Vec<ChangeEvent>,
    /// The rows the page held, the ones that are no change included.
    pub rows: usize,
    /// The latest commit instant of the page; `None` for an empty page.
    pub latest: Option<Timestamp>,
}

/// A result set the poller does not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PollError {
    /// The columns are not those [`AQL`] selects, in order.
    #[error("the change query answered other columns")]
    Columns,
    /// A cell is not of its column's shape.
    #[error("a cell of column {column} is not of its shape")]
    Cell {
        /// The column.
        column: &'static str,
    },
}

fn text(cell: Option<&RawValue>, column: &'static str) -> Result<String, PollError> {
    cell.and_then(|raw| serde_json::from_str::<String>(raw.get()).ok())
        .ok_or(PollError::Cell { column })
}

fn optional(cell: Option<&RawValue>, column: &'static str) -> Result<Option<String>, PollError> {
    let raw = cell.ok_or(PollError::Cell { column })?;
    serde_json::from_str::<Option<String>>(raw.get()).map_err(|_shape| PollError::Cell { column })
}

/// Reads `rows`, the answer to [`request`], as commit events.
///
/// # Errors
///
/// Returns [`PollError`] for other columns or a cell of another shape.
pub fn page(rows: &Rows) -> Result<Page, PollError> {
    let named: Vec<&str> = rows.columns.iter().map(|c| c.name.as_str()).collect();
    if named != COLUMNS {
        return Err(PollError::Columns);
    }
    let mut events = Vec::with_capacity(rows.rows.len());
    let mut latest: Option<Timestamp> = None;
    for row in &rows.rows {
        let cell = |index: usize| row.get(index).map(Box::as_ref);
        let committed_at = text(cell(2), "committed_at")?;
        let instant: Timestamp = committed_at.parse().map_err(|_unparsed| PollError::Cell {
            column: "committed_at",
        })?;
        latest = Some(latest.map_or(instant, |seen| seen.max(instant)));
        let version = VersionUid::new(text(cell(3), "version_uid")?);
        if no_change(optional(cell(6), "lifecycle_state")?.as_deref()) {
            continue;
        }
        events.push(ChangeEvent {
            domain: FeedDomain::Clinical,
            seq: None,
            kind: EventKind::Commit,
            ehr_id: Some(EhrId::new(text(cell(0), "ehr_id")?)),
            contribution: Some(ContributionUid::new(text(cell(1), "contribution_id")?)),
            committed_at: Some(committed_at),
            versions: vec![ChangedVersion {
                vo_id: Some(version.object().to_owned()),
                kind: "COMPOSITION".to_owned(),
                template_id: optional(cell(5), "template_id")?,
                change_type: text(cell(4), "change_type")?,
            }],
        });
    }
    Ok(Page {
        events,
        rows: rows.rows.len(),
        latest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdr::Column;

    fn rows(cells: &[[&str; 7]]) -> Rows {
        Rows {
            columns: COLUMNS
                .iter()
                .map(|name| Column {
                    name: (*name).to_owned(),
                    path: None,
                })
                .collect(),
            rows: cells
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| RawValue::from_string((*cell).to_owned()).unwrap())
                        .collect()
                })
                .collect(),
        }
    }

    #[test]
    fn the_change_queries_are_aql_the_reference_parser_reads() {
        openehr_query::parser::parse_str(AQL).expect("the change query parses");
        openehr_query::parser::parse_str(COMMITTED).expect("the contribution's query parses");
    }

    // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": complete, inactive and deleted are a change, incomplete and abandoned are none.
    #[test]
    fn a_draft_is_no_change_and_the_version_its_author_finishes_is_one() {
        let row = |version: &'static str, state: &'static str| {
            [
                r#""e1""#,
                r#""c1""#,
                r#""2026-11-02T09:15:00Z""#,
                version,
                r#""251""#,
                r#""lab.v2""#,
                state,
            ]
        };
        let page = page(&rows(&[
            row(r#""a::sys::2""#, r#""553""#),
            row(r#""b::sys::2""#, r#""801""#),
            row(r#""c::sys::2""#, r#""532""#),
            row(r#""d::sys::2""#, r#""800""#),
            row(r#""e::sys::2""#, r#""523""#),
            row(r#""f::sys::2""#, "null"),
        ]))
        .expect("reads");
        let changed: Vec<_> = page
            .events
            .iter()
            .filter_map(|event| event.versions[0].vo_id.as_deref())
            .collect();
        assert_eq!(vec!["c", "d", "e", "f"], changed);
        assert_eq!(6, page.rows, "a page is full by its rows, not its changes");
        assert!(page.latest.is_some(), "the position moves past a draft");
    }

    #[test]
    fn a_contribution_s_drafts_are_named_by_their_objects() {
        let mut answered = rows(&[]);
        let cell = |text: &str| RawValue::from_string(text.to_owned()).unwrap();
        answered.rows = vec![
            vec![cell(r#""a::sys::2""#), cell(r#""553""#)],
            vec![cell(r#""b::sys::1""#), cell(r#""532""#)],
        ];
        assert_eq!(
            Ok(BTreeSet::from(["a".to_owned()])),
            unfinished_objects(&answered)
        );
    }

    #[test]
    fn the_scope_names_the_one_query_and_each_watched_template() {
        let templates: BTreeSet<String> = ["vital_signs.v1", "lab.v2"].map(str::to_owned).into();
        let query = format!("system/aql-{}.crs", stored().query().name());
        assert_eq!(
            scopes(&templates),
            format!("{query} system/composition-lab.v2.r system/composition-vital_signs.v1.r")
        );
        assert_eq!(scopes(&BTreeSet::new()), query);
    }

    #[test]
    fn a_row_reads_as_a_commit_event_and_the_page_keeps_its_latest_instant() {
        let page = page(&rows(&[
            [
                r#""e1""#,
                r#""c1""#,
                r#""2026-11-02T09:15:00Z""#,
                r#""v1::sys::2""#,
                r#""251""#,
                r#""vital_signs.v1""#,
                r#""532""#,
            ],
            [
                r#""e2""#,
                r#""c2""#,
                r#""2026-11-02T09:16:00+01:00""#,
                r#""v2::sys::1""#,
                r#""249""#,
                "null",
                r#""532""#,
            ],
        ]))
        .expect("reads");
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.events[0].versions[0].vo_id.as_deref(), Some("v1"));
        assert_eq!(page.events[1].versions[0].template_id, None);
        assert_eq!(
            page.latest,
            Some("2026-11-02T09:15:00Z".parse().unwrap()),
            "the latest instant across offsets"
        );
    }

    #[test]
    fn other_columns_or_a_bad_instant_are_refused() {
        let mut other = rows(&[]);
        other.columns.pop();
        assert_eq!(page(&other), Err(PollError::Columns));
        let bad = rows(&[[
            r#""e""#,
            r#""c""#,
            r#""yesterday""#,
            r#""v""#,
            r#""249""#,
            "null",
            r#""532""#,
        ]]);
        assert_eq!(
            page(&bad),
            Err(PollError::Cell {
                column: "committed_at"
            })
        );
    }
}
