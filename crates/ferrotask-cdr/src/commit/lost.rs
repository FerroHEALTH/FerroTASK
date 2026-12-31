// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The work plan executions a restore lost (`docs/architecture.md` section
//! 25.1, step 6).
//!
//! An engine commit stamps every entry with its commit key in
//! `ENTRY.workflow_id` ([`crate::commit::key`]). After a restore the CDR is
//! asked by AQL for every key committed at or after the restore point, and
//! the work plan execution each key names is read from it. An execution the
//! restored store does not hold did work in the lost window. The same rows
//! name the composition version each key was committed in, so a task of an
//! execution the store does hold is found done in the lost window too
//! ([`commits`]). The query is
//! stored in `eu.ferrotask` under the hex SHA-256 of its text, as the key
//! query is. Our own design over AQL 1.1.

use openehr_query::ast::Primitive;
use openehr_query::ast::{
    ClassExprOperand, ColumnExpr, CompareOperand, ContainsConstraint, ContainsExpr, IdentifiedExpr,
    OrderByExpr, SelectClause, SelectExpr, SelectQuery, Terminal, VersionPredicate, WhereExpr,
};
use openehr_query::lexer::CompOp;
use uuid::Uuid;

use ferrotask_engine::cdr::{
    CdrPort, PagedError, Parameter, QueryRequest, Rows, StoredQuery, VersionUid,
};

use crate::commit::key::{CommitKey, NAMESPACE, SCHEME};
use crate::commit::point::path;
use crate::error::CdrError;

/// The parameter naming the restore point.
const SINCE_PARAMETER: &str = "since";

/// A lost-execution read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LostError {
    /// The CDR refused or failed the query.
    #[error(transparent)]
    Cdr(#[from] CdrError),
    /// A row is no commit key.
    #[error("a row of the lost-execution query is no commit key")]
    Unread,
    /// The query's rows reached the largest offset a page request carries.
    #[error("the lost-execution query selects more rows than a paged read reaches")]
    TooMany,
}

/// Runs the lost-execution query from `since` through `port`, page by page.
async fn rows<P>(port: &P, since: jiff::Timestamp) -> Result<Rows, LostError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    ferrotask_engine::cdr::query_all(port, &request(since))
        .await
        .map_err(|failed| match failed {
            PagedError::Cdr(error) => LostError::Cdr(error),
            PagedError::TooMany => LostError::TooMany,
        })
}

/// Returns the stored query that lists every commit key committed at or
/// after `$since`.
#[must_use]
pub fn query() -> StoredQuery {
    StoredQuery::named(openehr_query::printer::to_aql(&select(), None))
}

/// Returns the request for the keys committed at or after `since`.
#[must_use]
pub fn request(since: jiff::Timestamp) -> QueryRequest {
    let mut request = QueryRequest::new(query().query().clone());
    request.parameters.insert(
        SINCE_PARAMETER.to_owned(),
        Parameter::Text(since.to_string()),
    );
    request
}

/// Asks the CDR which work plan executions committed at or after `since`,
/// and returns them sorted, each once.
///
/// # Errors
///
/// Returns [`LostError::Cdr`] for a failed call and [`LostError::Unread`]
/// for a row that is no commit key.
pub async fn executions<P>(port: &P, since: jiff::Timestamp) -> Result<Vec<Uuid>, LostError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    read(&rows(port, since).await?)
}

/// One commit of the lost window: the key its entries carry and the
/// composition version it was committed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    /// The commit key.
    pub key: CommitKey,
    /// The composition version.
    pub version: VersionUid,
    /// The RM class of the entry that carries the key, read from its
    /// archetype id (`OBSERVATION` for `openEHR-EHR-OBSERVATION.lab.v1`).
    pub entry_class: String,
}

/// Asks the CDR for every commit key committed at or after `since`, each
/// with the composition version it was committed in, in key order.
///
/// # Errors
///
/// Returns [`LostError::Cdr`] for a failed call and [`LostError::Unread`]
/// for a row that is no commit key and version uid.
pub async fn commits<P>(port: &P, since: jiff::Timestamp) -> Result<Vec<Committed>, LostError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    let rows = rows(port, since).await?;
    let mut commits = std::collections::BTreeMap::new();
    for row in &rows.rows {
        let (Some(key), Some(version), Some(archetype)) = (row.first(), row.get(1), row.get(2))
        else {
            return Err(LostError::Unread);
        };
        let archetype: String =
            serde_json::from_str(archetype.get()).map_err(|_unread| LostError::Unread)?;
        let entry_class = archetype
            .split('-')
            .nth(2)
            .and_then(|class| class.split('.').next())
            .filter(|class| !class.is_empty())
            .ok_or(LostError::Unread)?
            .to_owned();
        let key: String = serde_json::from_str(key.get()).map_err(|_unread| LostError::Unread)?;
        let version: String =
            serde_json::from_str(version.get()).map_err(|_unread| LostError::Unread)?;
        let key = CommitKey::parse(&key).map_err(|_unread| LostError::Unread)?;
        commits.insert(
            (key.clone(), version.clone()),
            Committed {
                key,
                version: VersionUid::new(version),
                entry_class,
            },
        );
    }
    Ok(commits.into_values().collect())
}

/// Returns the executions the keys of `rows` name, sorted, each once; the
/// key of an unattended score names none.
///
/// # Errors
///
/// Returns [`LostError::Unread`] for a row that is no commit key.
pub fn read(rows: &Rows) -> Result<Vec<Uuid>, LostError> {
    let mut executions = std::collections::BTreeSet::new();
    for row in &rows.rows {
        let cell = row.first().ok_or(LostError::Unread)?;
        let value: String =
            serde_json::from_str(cell.get()).map_err(|_unread| LostError::Unread)?;
        let key = CommitKey::parse(&value).map_err(|_unread| LostError::Unread)?;
        executions.extend(key.execution());
    }
    Ok(executions.into_iter().collect())
}

/// Builds `SELECT DISTINCT n/workflow_id/id/value, c/uid/value,
/// n/archetype_node_id FROM EHR h CONTAINS
/// VERSION v CONTAINS COMPOSITION c CONTAINS ENTRY n WHERE
/// n/workflow_id/namespace = 'ferrotask' AND n/workflow_id/id/scheme =
/// 'ferrotask-commit-key' AND v/commit_audit/time_committed/value >=
/// $since`.
fn select() -> SelectQuery {
    let class =
        |rm_type: &str, variable: &str, contains: Option<ContainsExpr>| ContainsExpr::Contained {
            operand: ClassExprOperand::Class {
                rm_type: rm_type.to_owned(),
                variable: Some(variable.to_owned()),
                predicate: None,
            },
            contains: contains.map(|expr| {
                Box::new(ContainsConstraint {
                    negated: false,
                    expr,
                })
            }),
        };
    let entry = class("ENTRY", "n", None);
    let composition = class("COMPOSITION", "c", Some(entry));
    // NOTE: RM Release-1.1.0, Common IM, 6.3.2: a deleted version has no data, so a commit deleted since is found in an earlier version alone.
    let version = ContainsExpr::Contained {
        operand: ClassExprOperand::Version {
            variable: Some("v".to_owned()),
            predicate: Some(VersionPredicate::All),
        },
        contains: Some(Box::new(ContainsConstraint {
            negated: false,
            expr: composition,
        })),
    };
    let ehr = class("EHR", "h", Some(version));
    let equals = |root: &str, names: &[&str], value: &str| {
        WhereExpr::identified(IdentifiedExpr::Compare {
            lhs: CompareOperand::Path(path(root, names)),
            op: CompOp::Eq,
            rhs: Terminal::Primitive(Primitive::String(value.to_owned())),
        })
    };
    let since = WhereExpr::identified(IdentifiedExpr::Compare {
        lhs: CompareOperand::Path(path("v", &["commit_audit", "time_committed", "value"])),
        op: CompOp::Ge,
        rhs: Terminal::Parameter(format!("${SINCE_PARAMETER}")),
    });
    let namespace = equals("n", &["workflow_id", "namespace"], NAMESPACE);
    let scheme = equals("n", &["workflow_id", "id", "scheme"], SCHEME);
    SelectQuery {
        select: SelectClause {
            distinct: true,
            top: None,
            columns: vec![
                SelectExpr {
                    column: ColumnExpr::Path(path("n", &["workflow_id", "id", "value"])),
                    alias: None,
                },
                SelectExpr {
                    column: ColumnExpr::Path(path("c", &["uid", "value"])),
                    alias: None,
                },
                SelectExpr {
                    column: ColumnExpr::Path(path("n", &["archetype_node_id"])),
                    alias: None,
                },
            ],
        },
        from: ehr,
        where_: Some(WhereExpr::And(
            Box::new(WhereExpr::And(Box::new(namespace), Box::new(scheme))),
            Box::new(since),
        )),
        // NOTE: CDS 3.0.0 draft master06, Paging: an order over every selected column, so the pages never shift.
        order_by: [
            path("n", &["workflow_id", "id", "value"]),
            path("c", &["uid", "value"]),
            path("n", &["archetype_node_id"]),
        ]
        .into_iter()
        .map(|path| OrderByExpr { path, order: None })
        .collect(),
        limit: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{query, read};
    use crate::commit::key::CommitKey;
    use ferrotask_engine::cdr::{Column, Rows};
    use serde_json::value::RawValue;
    use uuid::Uuid;

    #[test]
    fn the_query_reads_every_ferrotask_key_since_the_restore_point() {
        let stored = query();
        let aql = stored.aql();
        assert!(aql.contains("CONTAINS VERSION v[ALL_VERSIONS]"), "{aql}");
        assert!(aql.contains("'ferrotask-commit-key'"), "{aql}");
        assert!(aql.contains(">= $since"), "{aql}");
        assert!(stored.query().name().starts_with("eu.ferrotask::"));
    }

    #[test]
    fn the_rows_name_each_execution_once_and_a_foreign_value_is_unread() {
        let one = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_1a2b);
        let cell = |value: &str| RawValue::from_string(format!("\"{value}\"")).unwrap();
        let rows = Rows {
            columns: vec![Column {
                name: "#0".to_owned(),
                path: None,
            }],
            rows: vec![
                vec![cell(&format!("{one}::/definition/tasks/2::follow-up::1"))],
                vec![cell(&format!("{one}::/definition/tasks/3::note::1"))],
            ],
        };
        assert_eq!(vec![one], read(&rows).unwrap());
        let score = CommitKey::of_cause(&[7; 32], "risk", "score").unwrap();
        let scored = Rows {
            columns: rows.columns.clone(),
            rows: vec![vec![cell(&score.value())]],
        };
        assert_eq!(Vec::<Uuid>::new(), read(&scored).unwrap());
        let foreign = Rows {
            columns: rows.columns.clone(),
            rows: vec![vec![cell("not-a-key")]],
        };
        assert!(read(&foreign).is_err());
    }
}
