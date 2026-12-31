// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR port: every read and every commit FerroTASK makes against the
//! openEHR CDR (`docs/architecture.md` section 9.1).
//!
//! Seven operations: resolve a subject to its EHR id, register a stored AQL
//! query, run a stored query, read a composition at a version, read a version with its
//! lifecycle state, fetch an
//! operational template, and commit a contribution. FerroTASK sends no ad
//! hoc AQL: every query it runs is one it registered. The production adapter speaks
//! ITS-REST 1.1.0 (`ferrotask-cdr`); the testkit's adapter answers from
//! files. An adapter instance acts for one identity, which every call it
//! makes carries (section 9.5).
//!
//! Every failure is the adapter's typed error, never an empty result. The
//! one exception is section 9.1's: a `404` for the EHR on subject resolution
//! or on a read of its data means the inputs are absent, which the port
//! answers as `None`. No value read, no subject identifier and no template
//! renders through `Debug`. Our own design over ITS-REST.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;

use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

/// Implements a redacted `Debug` for a newtype over a subject identifier.
macro_rules! redacted {
    ($name:ident) => {
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    };
}

/// An EHR id (`EHR.ehr_id.value`), which resolves to the subject.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EhrId(String);
redacted!(EhrId);

impl EhrId {
    /// Takes `id`, an EHR id as the CDR names it.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the id.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A composition version uid (`OBJECT_VERSION_ID`), which resolves to the
/// subject through its EHR.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VersionUid(String);
redacted!(VersionUid);

impl VersionUid {
    /// Takes `uid`, a version uid as `object_id::creating_system_id::version`.
    #[must_use]
    pub fn new(uid: impl Into<String>) -> Self {
        Self(uid.into())
    }

    /// Returns the uid.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the id of the versioned object: the part before the first
    /// `::` (BASE, `OBJECT_VERSION_ID`).
    #[must_use]
    pub fn object(&self) -> &str {
        self.0
            .split_once("::")
            .map_or(self.0.as_str(), |(object, _)| object)
    }
}

/// The uid of a contribution the CDR committed.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContributionUid(String);
redacted!(ContributionUid);

impl ContributionUid {
    /// Takes `uid`, a contribution uid as the CDR names it.
    #[must_use]
    pub fn new(uid: impl Into<String>) -> Self {
        Self(uid.into())
    }

    /// Returns the uid.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A subject as the CDR indexes EHRs by it: an id within a namespace
/// (ITS-REST `GET /ehr?subject_id&subject_namespace`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Subject {
    id: String,
    namespace: String,
}

impl fmt::Debug for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subject")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

impl Subject {
    /// Takes the subject `id` in `namespace`.
    #[must_use]
    pub fn new(id: impl Into<String>, namespace: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            namespace: namespace.into(),
        }
    }

    /// Returns the subject id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the namespace.
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
}

/// The namespace of every stored query FerroTASK registers.
pub const QUERY_NAMESPACE: &str = "eu.ferrotask";

/// The version every stored query FerroTASK registers carries: its name is
/// the hash of its text, so one name never holds two texts.
pub const QUERY_VERSION: &str = "1.0.0";

/// A stored AQL query, by its qualified name and its exact version
/// (`POST /query/{qualified_query_name}/{version}`). FerroTASK runs no ad
/// hoc AQL (`docs/architecture.md` section 9.2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Query {
    name: String,
    version: String,
}

impl Query {
    /// Takes the stored query `name`, a qualified query name, at `version`.
    #[must_use]
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
        }
    }

    /// Returns the qualified query name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the exact version.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Returns the scope that gives a system client `permissions` on the
    /// query: `c` stores its definition, `r` reads the definition and `s`
    /// runs it (SMART on openEHR, Resource Scopes).
    #[must_use]
    pub fn system_scope(&self, permissions: &str) -> String {
        format!("system/aql-{}.{permissions}", self.name)
    }
}

/// A stored query to register on the CDR: its name and version, and its
/// AQL text.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredQuery {
    query: Query,
    aql: String,
}

impl StoredQuery {
    /// Takes `aql` to register as `query`.
    #[must_use]
    pub fn new(query: Query, aql: impl Into<String>) -> Self {
        Self {
            query,
            aql: aql.into(),
        }
    }

    /// Returns `aql` as FerroTASK registers it: in [`QUERY_NAMESPACE`],
    /// named by the hex SHA-256 of the text, at [`QUERY_VERSION`], so a
    /// changed text is a new name and an upgraded server never runs the old
    /// one (`docs/architecture.md` section 9.2).
    #[must_use]
    pub fn named(aql: impl Into<String>) -> Self {
        let aql = aql.into();
        let name = format!(
            "{QUERY_NAMESPACE}::{}",
            hex::encode(Sha256::digest(aql.as_bytes()))
        );
        Self::new(Query::new(name, QUERY_VERSION), aql)
    }

    /// Returns the name and version it is registered under.
    #[must_use]
    pub fn query(&self) -> &Query {
        &self.query
    }

    /// Returns its AQL text.
    #[must_use]
    pub fn aql(&self) -> &str {
        &self.aql
    }

    /// Returns the scope a system client registers and runs it under: `c`
    /// stores it, `r` reads back a version already stored to compare the
    /// text, and `s` runs it (SMART on openEHR, Resource Scopes).
    #[must_use]
    pub fn system_scope(&self) -> String {
        self.query.system_scope("crs")
    }
}

impl fmt::Debug for StoredQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredQuery")
            .field("query", &self.query)
            .field("aql", &format_args!("{} bytes", self.aql.len()))
            .finish()
    }
}

/// The value of one AQL `$parameter`.
#[derive(Clone, PartialEq)]
pub enum Parameter {
    /// A string.
    Text(String),
    /// An integer.
    Integer(i64),
    /// A real number.
    Real(f64),
    /// A boolean.
    Boolean(bool),
}

impl fmt::Debug for Parameter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text(_) => "Text",
            Self::Integer(_) => "Integer",
            Self::Real(_) => "Real",
            Self::Boolean(_) => "Boolean",
        })
    }
}

/// One query execution.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryRequest {
    /// The query.
    pub query: Query,
    /// The EHR a single-EHR query runs within; none for a population query.
    pub ehr: Option<EhrId>,
    /// The `$parameter` values by name, without the `$`.
    pub parameters: BTreeMap<String, Parameter>,
    /// The first row to return, 0-based.
    pub offset: Option<u32>,
    /// The most rows to return.
    pub fetch: Option<u32>,
}

impl QueryRequest {
    /// Returns a request for `query` with no EHR, no parameters and no
    /// paging.
    #[must_use]
    pub fn new(query: Query) -> Self {
        Self {
            query,
            ehr: None,
            parameters: BTreeMap::new(),
            offset: None,
            fetch: None,
        }
    }
}

/// Returns the scope of `query`, when one is given, with read for a system
/// client on the compositions of each of `templates` (SMART on openEHR,
/// Resource Scopes).
#[must_use]
pub fn read_scopes(query: Option<String>, templates: &BTreeSet<String>) -> String {
    query
        .into_iter()
        .chain(
            templates
                .iter()
                .map(|template| format!("system/composition-{template}.r")),
        )
        .collect::<Vec<_>>()
        .join(" ")
}

/// One column of a result set: its name and, when the CDR gives it, the
/// path it selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// The column name.
    pub name: String,
    /// The selected path.
    pub path: Option<String>,
}

/// A query's result set: its columns, and each row as one canonical JSON
/// value per column. Its `Debug` rendering names no value.
#[derive(Clone)]
pub struct Rows {
    /// The columns, in order.
    pub columns: Vec<Column>,
    /// The rows, each cell the canonical JSON the CDR returned.
    pub rows: Vec<Vec<Box<RawValue>>>,
}

impl fmt::Debug for Rows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rows")
            .field("columns", &self.columns)
            .field("rows", &self.rows.len())
            .finish()
    }
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        self.columns == other.columns
            && self.rows.len() == other.rows.len()
            && self.rows.iter().zip(&other.rows).all(|(a, b)| {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.get() == y.get())
            })
    }
}

/// An operational template by its id and the ADL release it is defined in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TemplateId {
    /// An ADL 1.4 OPT (`GET /definition/template/adl1.4/{template_id}`).
    Adl14(String),
    /// An ADL2 OPT (`GET /definition/template/adl2/{template_id}`).
    Adl2(String),
}

/// An operational template as the CDR serves it.
#[derive(Clone, PartialEq, Eq)]
pub enum Template {
    /// An ADL 1.4 OPT, its XML.
    Adl14(String),
    /// An ADL2 OPT, its ADL text.
    Adl2(String),
}

impl fmt::Debug for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adl14(xml) => write!(f, "Adl14({} bytes)", xml.len()),
            Self::Adl2(text) => write!(f, "Adl2({} bytes)", text.len()),
        }
    }
}

/// A composition read at a version. Its `Debug` rendering names no value.
#[derive(Clone, PartialEq)]
pub struct CompositionVersion(Box<Composition>);

impl fmt::Debug for CompositionVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CompositionVersion(..)")
    }
}

impl CompositionVersion {
    /// Takes `composition`.
    #[must_use]
    pub fn new(composition: Composition) -> Self {
        Self(Box::new(composition))
    }

    /// Returns the composition.
    #[must_use]
    pub fn composition(&self) -> &Composition {
        &self.0
    }

    /// Returns the composition, taken.
    #[must_use]
    pub fn into_composition(self) -> Composition {
        *self.0
    }
}

/// The lifecycle state of a version, by its code in the openEHR group
/// "version lifecycle state" (RM Common IM, Version Lifecycle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleCode {
    /// `532`, complete.
    Complete,
    /// `553`, incomplete.
    Incomplete,
    /// `801`, abandoned.
    Abandoned,
    /// `800`, inactive.
    Inactive,
    /// `523`, deleted.
    Deleted,
    /// Any other code, or none.
    Other,
}

impl LifecycleCode {
    /// Returns the state the code `code` names.
    #[must_use]
    pub fn of(code: Option<&str>) -> Self {
        // NOTE: RM Release-1.1.0 Common IM 6.3.1 has 532, 553 and 523; 800 and 801 are of RM development, Common IM 6.3.1.2, and TERM Release-3.0.0.
        match code {
            Some("532") => Self::Complete,
            Some("553") => Self::Incomplete,
            Some("801") => Self::Abandoned,
            Some("800") => Self::Inactive,
            Some("523") => Self::Deleted,
            Some(_) | None => Self::Other,
        }
    }
}

/// What a version holds. Its `Debug` rendering names no value.
#[derive(Clone)]
pub enum VersionContent {
    /// The composition of a complete version.
    Composition(CompositionVersion),
    /// The canonical JSON of a version in another state, which need not read
    /// as a composition: an incomplete one may lack mandatory attributes (RM
    /// Common IM, Version Lifecycle).
    Partial(Box<RawValue>),
    /// No composition, as a deletion.
    Nothing,
}

impl fmt::Debug for VersionContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Composition(_) => "Composition(..)",
            Self::Partial(_) => "Partial(..)",
            Self::Nothing => "Nothing",
        })
    }
}

/// Which version of a composition a read asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionAt {
    /// The version with this identifier.
    Uid(VersionUid),
    /// The latest version of the composition this version is of.
    LatestOf(VersionUid),
}

/// One version of a composition with its place among the versions, as
/// ITS-REST 1.1.0 answers it under `versioned_composition`.
#[derive(Debug, Clone)]
pub struct StoredVersion {
    /// Its identifier; an imported version has that of the version it wraps
    /// (RM Common IM, `IMPORTED_VERSION.uid`).
    pub uid: VersionUid,
    /// Its lifecycle state; an imported version has that of the version it
    /// wraps (RM Common IM, `IMPORTED_VERSION.lifecycle_state`).
    pub state: LifecycleCode,
    /// The version it follows, none for a first version.
    pub preceding: Option<VersionUid>,
    /// When it was committed to this CDR (`VERSION.commit_audit`), an
    /// imported version when it was imported; `None` when the CDR does not
    /// say it.
    pub committed: Option<jiff::Timestamp>,
    /// What it holds.
    pub content: VersionContent,
}

/// A contribution to commit: the compositions it creates and its audit. Its
/// `Debug` rendering names no value and no party.
///
/// A commit only creates compositions: the port has no way to write a new
/// version of a composition or to delete one, so FerroTASK can never change
/// a composition another party committed (`docs/architecture.md` section
/// 9.4, the never-list of section 10.4).
#[derive(Clone)]
pub struct Commit {
    /// The compositions, in order, each the first version of a new one
    /// (change type `creation`), as the canonical JSON the CDR receives.
    pub compositions: Vec<Box<RawValue>>,
    /// The committer the contribution's `AUDIT_DETAILS` names (section 9.5).
    pub committer: PartyProxy,
    /// The audit description: for an engine commit, the decision record and
    /// the artefact hash (section 9.5).
    pub description: Option<String>,
}

impl PartialEq for Commit {
    fn eq(&self, other: &Self) -> bool {
        self.committer == other.committer
            && self.description == other.description
            && self
                .compositions
                .iter()
                .map(|json| json.get())
                .eq(other.compositions.iter().map(|json| json.get()))
    }
}

impl fmt::Debug for Commit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Commit")
            .field("compositions", &self.compositions.len())
            .finish_non_exhaustive()
    }
}

/// What an engine commit's audit description names (section 9.5).
///
/// A client credentials token carries no RFC 8693 `act` chain, so the
/// description names the decision record and the artefact hash, and for an
/// A2b commit the grant and the person who approved it. Its `Debug`
/// rendering names no person.
#[derive(Clone, PartialEq, Eq)]
pub struct EngineAudit {
    decision: String,
    artefact_hash: String,
    grant: Option<(String, String)>,
}

impl fmt::Debug for EngineAudit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineAudit")
            .field("decision", &self.decision)
            .field("artefact_hash", &self.artefact_hash)
            .finish_non_exhaustive()
    }
}

impl EngineAudit {
    /// Returns the audit of an unattended commit the decision record
    /// `decision` made from the artefact whose content hash is
    /// `artefact_hash`.
    #[must_use]
    pub fn new(decision: impl Into<String>, artefact_hash: impl Into<String>) -> Self {
        Self {
            decision: decision.into(),
            artefact_hash: artefact_hash.into(),
            grant: None,
        }
    }

    /// Returns this audit of an A2b commit made under `authorised`, naming
    /// its grant and that grant's approver.
    #[must_use]
    pub fn under(mut self, authorised: &crate::automation::run::Authorised) -> Self {
        self.grant = Some((
            authorised.grant().to_owned(),
            authorised.approver().to_owned(),
        ));
        self
    }

    /// Returns the description the commit's `AUDIT_DETAILS` carries.
    #[must_use]
    pub fn description(&self) -> String {
        let commit = format!(
            "FerroTASK engine commit: decision record {}, artefact sha256 {}",
            self.decision, self.artefact_hash
        );
        match &self.grant {
            Some((grant, approver)) => {
                format!("{commit}, A2b grant {grant} approved by {approver}")
            }
            None => commit,
        }
    }
}

/// Every call FerroTASK makes against the CDR (section 9.1).
///
/// An implementation never answers a refused or failed call with an empty
/// result: every failure is [`CdrPort::Error`], except the `404` for the
/// EHR, which is `None`.
pub trait CdrPort {
    /// A call that did not reach an answer the operation states.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Resolves `subject` to its EHR id; `None` when the CDR answers `404`,
    /// no EHR or one the subject's restrictions hide (EHDS Art 8).
    fn ehr_of(
        &self,
        subject: &Subject,
    ) -> impl Future<Output = Result<Option<EhrId>, Self::Error>> + Send;

    /// Returns whether the identity the port reads under may read the EHR
    /// `ehr`: `false` when the CDR answers `404`, no EHR or one that
    /// identity's restrictions hide (EHDS Art 8).
    fn reads_ehr(&self, ehr: &EhrId) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Registers `query` as a stored query. A query already stored under
    /// the same name and version with the same AQL text is registered.
    fn register_query(
        &self,
        query: &StoredQuery,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Runs `request` and returns its result set.
    fn query(
        &self,
        request: &QueryRequest,
    ) -> impl Future<Output = Result<Rows, Self::Error>> + Send;

    /// Reads the composition at `version` in the EHR `ehr`; `None` when the
    /// CDR answers `404` for the EHR or the version, or the version is a
    /// deletion.
    fn composition(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> impl Future<Output = Result<Option<CompositionVersion>, Self::Error>> + Send;

    /// Reads the version of a composition in the EHR `ehr` that `at` names
    /// with its lifecycle state; `None` when the CDR answers `404` for the
    /// EHR or the version.
    fn version(
        &self,
        ehr: &EhrId,
        at: &VersionAt,
    ) -> impl Future<Output = Result<Option<StoredVersion>, Self::Error>> + Send;

    /// Fetches the operational template `id`.
    fn template(
        &self,
        id: &TemplateId,
    ) -> impl Future<Output = Result<Template, Self::Error>> + Send;

    /// Commits `commit` to the EHR `ehr` and returns the contribution's uid.
    fn commit(
        &self,
        ehr: &EhrId,
        commit: &Commit,
    ) -> impl Future<Output = Result<ContributionUid, Self::Error>> + Send;
}

/// The rows one page of a paged read asks for, at or below any page a CDR
/// serves (CDS 3.0.0 draft master06, "Paging").
pub const PAGE_ROWS: u32 = 1_000;

/// Why a paged read stopped short of every row.
#[derive(Debug, thiserror::Error)]
pub enum PagedError<E: std::error::Error + 'static> {
    /// The CDR failed a page.
    #[error("the CDR failed a page of a paged read")]
    Cdr(#[source] E),
    /// The next page's offset leaves the range of an offset.
    #[error("a paged read reached the largest offset a request carries")]
    TooMany,
}

/// Runs `request` through `port` page by page and returns every row.
///
/// Pages of [`PAGE_ROWS`] rows run from offset 0, and the read ends at the
/// first page shorter than that (CDS 3.0.0 draft master06, "Paging"). The
/// query carries the order its pages follow.
///
/// # Errors
///
/// Returns [`PagedError::Cdr`] when a page fails, and
/// [`PagedError::TooMany`] when the offset would overflow; no partial
/// result is returned.
pub async fn query_all<C: CdrPort + Sync>(
    port: &C,
    request: &QueryRequest,
) -> Result<Rows, PagedError<C::Error>> {
    let full = |rows: &Rows| u32::try_from(rows.rows.len()).map_or(true, |n| n >= PAGE_ROWS);
    let mut page = request.clone();
    page.fetch = Some(PAGE_ROWS);
    page.offset = Some(0);
    let mut all = port.query(&page).await.map_err(PagedError::Cdr)?;
    let mut offset = 0_u32;
    let mut last_full = full(&all);
    while last_full {
        offset = offset.checked_add(PAGE_ROWS).ok_or(PagedError::TooMany)?;
        page.offset = Some(offset);
        let read = port.query(&page).await.map_err(PagedError::Cdr)?;
        last_full = full(&read);
        all.rows.extend(read.rows);
    }
    Ok(all)
}
