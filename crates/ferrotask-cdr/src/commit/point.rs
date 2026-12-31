// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One attempt at a commit: ask the CDR for the key, adopt what it holds or
//! write once (`docs/architecture.md` section 9.4).
//!
//! Before every write, the first included, the CDR is asked by AQL whether a
//! composition with the commit key in `workflow_id` exists. A found one is
//! adopted: its version is the outcome and nothing is written. So a write
//! the CDR took before a timeout, a crash or a restore lost its outcome is
//! never repeated, and no key produces two compositions. After a write the
//! key is read back once, so the outcome is always the version the CDR
//! holds. Our own design.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use openehr_query::ast::{
    ClassExprOperand, ColumnExpr, CompareOperand, ContainsConstraint, ContainsExpr, IdentifiedExpr,
    IdentifiedPath, ObjectPath, PathPart, PathPredicate, PathPredicateOperand, Primitive,
    SelectClause, SelectExpr, SelectQuery, StandardPredicate, Terminal, VersionPredicate,
    WhereExpr,
};
use openehr_query::lexer::CompOp;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::value::RawValue;

use ferrotask_engine::cdr::{
    CdrPort, Commit, ContributionUid, EhrId, Parameter, QueryRequest, Rows, StoredQuery, VersionUid,
};

use crate::commit::key::{CommitKey, NAMESPACE};
use crate::error::CdrError;

/// The parameter naming the EHR the key query reads.
const EHR_PARAMETER: &str = "ehr_id";

/// The parameter naming the key the key query looks for.
const KEY_PARAMETER: &str = "commit_key";

/// What an attempt ended in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The CDR already held a composition with the key; nothing was written.
    Adopted(VersionUid),
    /// The composition was written and read back by its key.
    Committed {
        /// The contribution the CDR committed.
        contribution: ContributionUid,
        /// The version of the composition.
        version: VersionUid,
    },
}

impl Outcome {
    /// Returns the version of the composition that carries the key.
    #[must_use]
    pub fn version(&self) -> &VersionUid {
        match self {
            Self::Adopted(version) | Self::Committed { version, .. } => version,
        }
    }
}

/// Why an attempt did not reach an outcome.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AttemptError {
    /// A CDR call failed or was refused: the key query or the write.
    #[error("the CDR call failed")]
    Cdr(#[from] CdrError),
    /// The key reads back on more than one composition, which no write of
    /// FerroTASK's makes.
    #[error("the commit key is held by {0} compositions")]
    Ambiguous(usize),
    /// The CDR took the write, and the key reads back on no composition.
    #[error("the CDR committed contribution {} and the key reads back nothing", .0.as_str())]
    Unconfirmed(ContributionUid),
    /// A row of the key query is not the version uid it selects.
    #[error("a row of the key query is no version uid")]
    Unread,
    /// The key query's rows reached the largest offset a page request
    /// carries.
    #[error("the key query selects more rows than a paged read reaches")]
    TooMany,
}

/// The versions of a composition the key query reads.
///
/// A composition a person deleted holds its key in an earlier version alone
/// (RM Release-1.1.0, Common IM, 6.3.2: a deleted version has no data).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// Every version: an engine commit whose composition a person deleted
    /// since counts as made.
    Every,
    /// The latest version alone: a performer who works a task again after a
    /// deletion writes a new composition, which is that person's act.
    Latest,
}

/// One commit: its key, the EHR, the composition and its audit.
pub struct Attempt<'a> {
    /// The EHR the composition goes to.
    pub ehr: &'a EhrId,
    /// The key every entry of the composition carries.
    pub key: &'a CommitKey,
    /// The versions in which a composition with the key counts as this
    /// commit.
    pub reads: Reads,
    /// The composition, stamped with the key, as the canonical JSON the CDR
    /// receives.
    pub composition: Box<RawValue>,
    /// The committer the contribution's audit names (section 9.5).
    pub committer: &'a PartyProxy,
    /// The audit description.
    pub description: Option<&'a str>,
}

impl std::fmt::Debug for Attempt<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attempt")
            .field("key", self.key)
            .finish_non_exhaustive()
    }
}

/// Makes one attempt: asks the CDR for the key and adopts a composition it
/// holds, or writes the composition and reads its version back.
///
/// The key query must be registered ([`key_query`]) before the first
/// attempt.
///
/// # Errors
///
/// Returns [`AttemptError`] for a failed or refused call, a key held by more
/// than one composition, a write whose key reads back nothing, and a row
/// that is no version uid. After any error the next attempt asks for the key
/// first, so a write the CDR took is adopted then.
pub async fn attempt<P>(port: &P, attempt: Attempt<'_>) -> Result<Outcome, AttemptError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    if let Some(version) = lookup(port, attempt.ehr, attempt.key, attempt.reads).await? {
        return Ok(Outcome::Adopted(version));
    }
    let commit = Commit {
        compositions: vec![attempt.composition],
        committer: attempt.committer.clone(),
        description: attempt.description.map(str::to_owned),
    };
    let contribution = port.commit(attempt.ehr, &commit).await?;
    match lookup(port, attempt.ehr, attempt.key, attempt.reads).await? {
        Some(version) => Ok(Outcome::Committed {
            contribution,
            version,
        }),
        None => Err(AttemptError::Unconfirmed(contribution)),
    }
}

/// Asks the CDR for the composition that carries `key` in the EHR `ehr`.
///
/// It reads the versions `reads` names and returns the first that carries
/// the key: FerroTASK creates compositions only, so that one is its commit.
///
/// A composition the CDR deleted for good, or one restricted for the
/// service identity, answers nothing, as a key never written does.
///
/// # Errors
///
/// Returns [`AttemptError`] for a failed call, a key on more than one
/// composition, and a row that is no version uid.
pub async fn lookup<P>(
    port: &P,
    ehr: &EhrId,
    key: &CommitKey,
    reads: Reads,
) -> Result<Option<VersionUid>, AttemptError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    let rows = ferrotask_engine::cdr::query_all(port, &key_request(ehr, key, reads))
        .await
        .map_err(|failed| match failed {
            ferrotask_engine::cdr::PagedError::Cdr(error) => AttemptError::Cdr(error),
            ferrotask_engine::cdr::PagedError::TooMany => AttemptError::TooMany,
        })?;
    versions(&rows)
}

/// Returns the first version of the one composition the key query's rows
/// name, if any.
fn versions(rows: &Rows) -> Result<Option<VersionUid>, AttemptError> {
    let mut found: BTreeMap<String, VersionUid> = BTreeMap::new();
    for row in &rows.rows {
        let cell = row.first().ok_or(AttemptError::Unread)?;
        let uid: String =
            serde_json::from_str(cell.get()).map_err(|_unread| AttemptError::Unread)?;
        let uid = VersionUid::new(uid);
        match found.entry(uid.object().to_owned()) {
            Entry::Vacant(first) => {
                first.insert(uid);
            }
            Entry::Occupied(mut first) => {
                if tree(&uid) < tree(first.get()) {
                    first.insert(uid);
                }
            }
        }
    }
    if found.len() > 1 {
        return Err(AttemptError::Ambiguous(found.len()));
    }
    Ok(found.into_values().next())
}

/// Returns the numbers of `uid`'s version tree id, which order the versions
/// of one composition (BASE, `VERSION_TREE_ID`).
fn tree(uid: &VersionUid) -> Vec<Option<u64>> {
    uid.as_str()
        .rsplit("::")
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|number| number.parse().ok())
        .collect()
}

/// Returns the request that asks for `key` in the EHR `ehr`, in the
/// versions `reads` names.
#[must_use]
pub fn key_request(ehr: &EhrId, key: &CommitKey, reads: Reads) -> QueryRequest {
    let mut request = QueryRequest::new(key_query(reads).query().clone());
    request.ehr = Some(ehr.clone());
    request.parameters.insert(
        EHR_PARAMETER.to_owned(),
        Parameter::Text(ehr.as_str().to_owned()),
    );
    request
        .parameters
        .insert(KEY_PARAMETER.to_owned(), Parameter::Text(key.value()));
    request
}

/// Returns the stored query that finds the composition carrying a commit
/// key in the versions `reads` names.
///
/// It is named in `eu.ferrotask` by the hex SHA-256 of its text, so one name
/// never holds two texts (section 9.2).
#[must_use]
pub fn key_query(reads: Reads) -> StoredQuery {
    StoredQuery::named(openehr_query::printer::to_aql(&key_select(reads), None))
}

/// Returns the plain object path of `names`.
pub(crate) fn parts(names: &[&str]) -> ObjectPath {
    ObjectPath {
        parts: names
            .iter()
            .map(|name| PathPart {
                name: (*name).to_owned(),
                predicate: None,
            })
            .collect(),
    }
}

/// Returns the path `names` below the variable `root`.
pub(crate) fn path(root: &str, names: &[&str]) -> IdentifiedPath {
    IdentifiedPath::new(root.to_owned(), None, Some(parts(names)))
}

/// Builds `SELECT DISTINCT c/uid/value FROM EHR h[ehr_id/value=$ehr_id]
/// CONTAINS COMPOSITION c CONTAINS ENTRY n WHERE n/workflow_id/namespace =
/// 'ferrotask' AND n/workflow_id/id/value = $commit_key`, with `CONTAINS
/// VERSION v[ALL_VERSIONS]` above the composition for [`Reads::Every`].
fn key_select(reads: Reads) -> SelectQuery {
    let class = |rm_type: &str,
                 variable: &str,
                 predicate: Option<PathPredicate>,
                 contains: Option<ContainsExpr>| ContainsExpr::Contained {
        operand: ClassExprOperand::Class {
            rm_type: rm_type.to_owned(),
            variable: Some(variable.to_owned()),
            predicate,
        },
        contains: contains.map(|expr| {
            Box::new(ContainsConstraint {
                negated: false,
                expr,
            })
        }),
    };
    let entry = class("ENTRY", "n", None, None);
    let composition = class("COMPOSITION", "c", None, Some(entry));
    let below = match reads {
        Reads::Latest => composition,
        Reads::Every => ContainsExpr::Contained {
            operand: ClassExprOperand::Version {
                variable: Some("v".to_owned()),
                predicate: Some(VersionPredicate::All),
            },
            contains: Some(Box::new(ContainsConstraint {
                negated: false,
                expr: composition,
            })),
        },
    };
    let ehr = class(
        "EHR",
        "h",
        Some(PathPredicate::Standard(Box::new(StandardPredicate {
            path: parts(&["ehr_id", "value"]),
            op: CompOp::Eq,
            operand: PathPredicateOperand::Parameter(format!("${EHR_PARAMETER}")),
        }))),
        Some(below),
    );
    let namespace = WhereExpr::identified(IdentifiedExpr::Compare {
        lhs: CompareOperand::Path(path("n", &["workflow_id", "namespace"])),
        op: CompOp::Eq,
        rhs: Terminal::Primitive(Primitive::String(NAMESPACE.to_owned())),
    });
    let key = WhereExpr::identified(IdentifiedExpr::Compare {
        lhs: CompareOperand::Path(path("n", &["workflow_id", "id", "value"])),
        op: CompOp::Eq,
        rhs: Terminal::Parameter(format!("${KEY_PARAMETER}")),
    });
    SelectQuery {
        select: SelectClause {
            distinct: true,
            top: None,
            columns: vec![SelectExpr {
                column: ColumnExpr::Path(path("c", &["uid", "value"])),
                alias: None,
            }],
        },
        from: ehr,
        where_: Some(WhereExpr::And(Box::new(namespace), Box::new(key))),
        // NOTE: CDS 3.0.0 draft master06, Paging: the one selected column orders the pages.
        order_by: vec![openehr_query::ast::OrderByExpr {
            path: path("c", &["uid", "value"]),
            order: None,
        }],
        limit: None,
    }
}
