// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The AQL poller's query: the portable baseline of change detection
//! (`docs/architecture.md` section 9.3).
//!
//! Every ITS-REST CDR answers AQL over `commit_audit/time_committed`.
//! FerroTASK registers one system query, [`CHANGES_QUERY`], and runs only
//! that stored version, from a `$since` instant: every composition version
//! committed at or after it, oldest first. Delivery is at least once: the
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
    ContributionUid, EhrId, Parameter, QUERY_VERSION, Query, QueryRequest, Rows, StoredQuery,
};
use crate::change::{ChangeEvent, ChangedVersion, EventKind, FeedDomain};

/// The qualified name FerroTASK's change query is stored under.
pub const CHANGES_QUERY: &str = "eu.ferrotask::changes_since";

/// The AQL text of [`CHANGES_QUERY`].
pub const AQL: &str = "SELECT e/ehr_id/value AS ehr_id, \
v/contribution/id/value AS contribution_id, \
v/commit_audit/time_committed/value AS committed_at, \
v/uid/value AS version_uid, \
v/commit_audit/change_type/defining_code/code_string AS change_type, \
c/archetype_details/template_id/value AS template_id \
FROM EHR e CONTAINS VERSION v CONTAINS COMPOSITION c \
WHERE v/commit_audit/time_committed/value >= $since \
ORDER BY v/commit_audit/time_committed/value ASC";

/// The columns [`AQL`] selects, in order.
const COLUMNS: [&str; 6] = [
    "ehr_id",
    "contribution_id",
    "committed_at",
    "version_uid",
    "change_type",
    "template_id",
];

/// Returns the stored query the poller runs.
#[must_use]
pub fn query() -> Query {
    Query::new(CHANGES_QUERY, QUERY_VERSION)
}

/// Returns the stored query to register on the CDR.
#[must_use]
pub fn stored() -> StoredQuery {
    StoredQuery::new(query(), AQL)
}

/// Returns the request for the versions committed at or after `since`,
/// from row `offset`, at most `fetch` rows.
#[must_use]
pub fn request(since: Timestamp, offset: u32, fetch: u32) -> QueryRequest {
    let mut request = QueryRequest::new(query());
    request
        .parameters
        .insert("since".to_owned(), Parameter::Text(since.to_string()));
    request.offset = Some(offset);
    request.fetch = Some(fetch);
    request
}

/// Returns the token scope the poller asks for: the right to register and
/// run [`CHANGES_QUERY`] and read on each of `templates`, and nothing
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
    /// One commit event per version row, oldest first.
    pub events: Vec<ChangeEvent>,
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
        let version_uid = text(cell(3), "version_uid")?;
        // NOTE: RM Release 1.2.0 common, OBJECT_VERSION_ID: the versioned
        // object's id is the uid's part before the first `::`.
        let vo_id = version_uid
            .split_once("::")
            .map_or(version_uid.as_str(), |(object, _rest)| object)
            .to_owned();
        events.push(ChangeEvent {
            domain: FeedDomain::Clinical,
            seq: None,
            kind: EventKind::Commit,
            ehr_id: Some(EhrId::new(text(cell(0), "ehr_id")?)),
            contribution: Some(ContributionUid::new(text(cell(1), "contribution_id")?)),
            committed_at: Some(committed_at),
            versions: vec![ChangedVersion {
                vo_id: Some(vo_id),
                kind: "COMPOSITION".to_owned(),
                template_id: optional(cell(5), "template_id")?,
                change_type: text(cell(4), "change_type")?,
            }],
        });
    }
    Ok(Page { events, latest })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdr::Column;

    fn rows(cells: &[[&str; 6]]) -> Rows {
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
    fn the_change_query_is_in_ferrotask_s_namespace() {
        assert!(
            CHANGES_QUERY.starts_with(&format!("{}::", crate::cdr::QUERY_NAMESPACE)),
            "every stored query FerroTASK registers is in its namespace"
        );
    }

    #[test]
    fn the_change_query_is_aql_the_reference_parser_reads() {
        openehr_query::parser::parse_str(AQL).expect("the change query parses");
    }

    #[test]
    fn the_scope_names_the_one_query_and_each_watched_template() {
        let templates: BTreeSet<String> = ["vital_signs.v1", "lab.v2"].map(str::to_owned).into();
        assert_eq!(
            scopes(&templates),
            "system/aql-eu.ferrotask::changes_since.crs system/composition-lab.v2.r system/composition-vital_signs.v1.r"
        );
        assert_eq!(
            scopes(&BTreeSet::new()),
            "system/aql-eu.ferrotask::changes_since.crs"
        );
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
            ],
            [
                r#""e2""#,
                r#""c2""#,
                r#""2026-11-02T09:16:00+01:00""#,
                r#""v2::sys::1""#,
                r#""249""#,
                "null",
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
        ]]);
        assert_eq!(
            page(&bad),
            Err(PollError::Cell {
                column: "committed_at"
            })
        );
    }
}
