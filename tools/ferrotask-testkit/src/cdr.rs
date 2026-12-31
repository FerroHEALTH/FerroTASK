// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The fixture CDR adapter: the engine's CDR port answered from files, so
//! the engine's suites run with no server (`docs/architecture.md`
//! section 9.1).
//!
//! A fixture directory holds `cdr.toml`, which names each subject's EHR and
//! each query's result set file, the compositions under
//! `compositions/<ehr id>/<version uid>.json` in canonical JSON, and the
//! templates under `templates/adl1.4/<template id>.opt` and
//! `templates/adl2/<template id>.adl`. A subject or a composition the
//! fixture does not hold answers as the CDR's `404` does, absent; a query
//! or a template it does not hold is a [`FixtureError`]. Commits and stored
//! query registrations are kept, a registration of another text under a
//! registered name and version is refused as the CDR's `409` is, and every
//! call is logged. The fixtures are synthetic: no patient data.

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, ready};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ferrotask_engine::cdr::{
    CdrPort, Column, Commit, CompositionVersion, ContributionUid, EhrId, LifecycleCode, Query,
    QueryRequest, Rows, StoredQuery, StoredVersion, Subject, Template, TemplateId, VersionUid,
};
use ferrotask_engine::retrieve::versions;
use openehr_rm::v1_2::composition::composition::Composition;
use serde::Deserialize;
use serde_json::value::RawValue;

/// One call the fixture answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// A subject resolution.
    EhrOf(Subject),
    /// An EHR read, which answers whether the reader may read it.
    ReadsEhr(EhrId),
    /// A stored query registration.
    RegisterQuery(StoredQuery),
    /// A query.
    Query(QueryRequest),
    /// A composition read.
    Composition(EhrId, VersionUid),
    /// A read of a composition version with its lifecycle state.
    Version(EhrId, VersionUid),
    /// A template fetch.
    Template(TemplateId),
    /// A commit.
    Commit(EhrId),
}

/// A call the fixture cannot answer, standing in for a CDR's refusal.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FixtureError {
    /// A fixture file could not be read.
    #[error("the fixture file {} could not be read", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the file system reported.
        #[source]
        source: std::io::Error,
    },
    /// A fixture file does not hold what its place says.
    #[error("the fixture file {} does not read", path.display())]
    Shape {
        /// The file.
        path: PathBuf,
        /// What the reader reported.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// No result set is stated for the query.
    #[error("the fixture CDR holds no result for the query")]
    UnknownQuery,
    /// The stored query's name and version already hold another text, as
    /// the CDR's `409` on a registration that reads back another text.
    #[error("the fixture CDR holds another text under the stored query")]
    QueryConflict,
    /// No template of that id is stated.
    #[error("the fixture CDR holds no template {0:?}")]
    UnknownTemplate(TemplateId),
    /// The operation was set to fail.
    #[error("the fixture CDR refused the call")]
    Refused,
}

/// One EHR row of `cdr.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EhrRow {
    subject_id: String,
    namespace: String,
    ehr_id: String,
}

/// One query row of `cdr.toml`: a stored query's name and version, the EHR
/// it runs within, and the result set file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryRow {
    stored: String,
    version: String,
    ehr_id: Option<String>,
    result: PathBuf,
}

/// `cdr.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default)]
    ehr: Vec<EhrRow>,
    #[serde(default)]
    query: Vec<QueryRow>,
}

/// An ITS-REST `RESULTSET` as a fixture file holds it.
#[derive(Debug, Deserialize)]
struct ResultSetFile {
    #[serde(default)]
    columns: Vec<ColumnFile>,
    rows: Vec<Vec<Box<RawValue>>>,
}

/// One column of a result set file.
#[derive(Debug, Deserialize)]
struct ColumnFile {
    name: String,
    path: Option<String>,
}

/// The engine's CDR port over fixture files.
#[derive(Debug, Default)]
pub struct FixtureCdr {
    ehrs: BTreeMap<(String, String), EhrId>,
    queries: BTreeMap<String, Rows>,
    registered: Mutex<BTreeMap<Query, String>>,
    compositions: BTreeMap<(EhrId, VersionUid), CompositionVersion>,
    states: BTreeMap<(EhrId, VersionUid), (LifecycleCode, Option<VersionUid>)>,
    templates: BTreeMap<TemplateId, Template>,
    hidden: BTreeSet<EhrId>,
    failing: bool,
    calls: Mutex<Vec<Call>>,
    commits: Mutex<Vec<(EhrId, Commit)>>,
}

/// Reads `path` whole.
fn read(path: &Path) -> Result<String, FixtureError> {
    std::fs::read_to_string(path).map_err(|source| FixtureError::Read {
        path: path.to_owned(),
        source,
    })
}

/// Returns the shape error of `path`.
fn shape(path: &Path, source: impl std::error::Error + Send + Sync + 'static) -> FixtureError {
    FixtureError::Shape {
        path: path.to_owned(),
        source: Box::new(source),
    }
}

/// Returns the file names under `dir` in name order, none when it is
/// absent.
fn entries(dir: &Path) -> Result<Vec<PathBuf>, FixtureError> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut found = std::fs::read_dir(dir)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|source| FixtureError::Read {
            path: dir.to_owned(),
            source,
        })?;
    found.sort();
    Ok(found)
}

/// Returns the file stem of `path`, the id it is named by.
fn stem(path: &Path) -> Result<String, FixtureError> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_owned)
        .ok_or_else(|| FixtureError::Shape {
            path: path.to_owned(),
            source: "the file name is not UTF-8".into(),
        })
}

/// Returns the key a query is stated and looked up under.
fn key(query: &Query, ehr: Option<&EhrId>) -> String {
    format!(
        "{}\u{0}{}\u{0}{}",
        query.name(),
        query.version(),
        ehr.map_or_default(EhrId::as_str)
    )
}

impl FixtureCdr {
    /// Reads the fixture directory `root`.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::Read`] for a file that cannot be read and
    /// [`FixtureError::Shape`] for one that does not hold what its place
    /// says.
    pub fn from_dir(root: &Path) -> Result<Self, FixtureError> {
        let mut fixture = Self::default();
        let manifest_path = root.join("cdr.toml");
        let manifest: Manifest = if manifest_path.is_file() {
            toml::from_str(&read(&manifest_path)?)
                .map_err(|source| shape(&manifest_path, source))?
        } else {
            Manifest::default()
        };
        for row in manifest.ehr {
            fixture = fixture.with_ehr(
                &Subject::new(row.subject_id, row.namespace),
                EhrId::new(row.ehr_id),
            );
        }
        for row in manifest.query {
            let query = Query::new(row.stored, row.version);
            let path = root.join(&row.result);
            let file: ResultSetFile =
                serde_json::from_str(&read(&path)?).map_err(|source| shape(&path, source))?;
            let rows = Rows {
                columns: file
                    .columns
                    .into_iter()
                    .map(|column| Column {
                        name: column.name,
                        path: column.path,
                    })
                    .collect(),
                rows: file.rows,
            };
            let ehr = row.ehr_id.map(EhrId::new);
            fixture = fixture.with_rows(&query, ehr.as_ref(), rows);
        }
        for ehr_dir in entries(&root.join("compositions"))? {
            let ehr = EhrId::new(stem(&ehr_dir)?);
            for path in entries(&ehr_dir)? {
                let composition: Composition =
                    serde_json::from_str(&read(&path)?).map_err(|source| shape(&path, source))?;
                fixture = fixture.with_composition(
                    ehr.clone(),
                    VersionUid::new(stem(&path)?),
                    composition,
                );
            }
        }
        for path in entries(&root.join("templates").join("adl1.4"))? {
            let id = TemplateId::Adl14(stem(&path)?);
            fixture = fixture.with_template(id, Template::Adl14(read(&path)?));
        }
        for path in entries(&root.join("templates").join("adl2"))? {
            let id = TemplateId::Adl2(stem(&path)?);
            fixture = fixture.with_template(id, Template::Adl2(read(&path)?));
        }
        Ok(fixture)
    }

    /// Returns the fixture with `subject` resolving to `ehr`.
    #[must_use]
    pub fn with_ehr(mut self, subject: &Subject, ehr: EhrId) -> Self {
        self.ehrs.insert(
            (subject.id().to_owned(), subject.namespace().to_owned()),
            ehr,
        );
        self
    }

    /// Returns the fixture answering `query`, within `ehr` when it names
    /// one, with `rows`.
    #[must_use]
    pub fn with_rows(mut self, query: &Query, ehr: Option<&EhrId>, rows: Rows) -> Self {
        self.queries.insert(key(query, ehr), rows);
        self
    }

    /// Returns the fixture holding `composition` at `version` in `ehr`.
    #[must_use]
    pub fn with_composition(
        mut self,
        ehr: EhrId,
        version: VersionUid,
        composition: Composition,
    ) -> Self {
        self.compositions
            .insert((ehr, version), CompositionVersion::new(composition));
        self
    }

    /// Returns the fixture holding `version` as `uid` in `ehr`; a version
    /// held by [`FixtureCdr::with_composition`] alone is a complete first
    /// version.
    #[must_use]
    pub fn with_version(mut self, ehr: EhrId, uid: VersionUid, version: StoredVersion) -> Self {
        let place = (ehr, uid);
        if let Some(composition) = version.composition {
            self.compositions.insert(place.clone(), composition);
        }
        self.states
            .insert(place, (version.state, version.preceding));
        self
    }

    /// Returns the version `uid` held in `ehr`.
    fn held(&self, ehr: &EhrId, uid: &VersionUid) -> Option<StoredVersion> {
        let place = (ehr.clone(), uid.clone());
        let composition = self.compositions.get(&place).cloned();
        match self.states.get(&place) {
            Some((state, preceding)) => Some(StoredVersion {
                state: *state,
                preceding: preceding.clone(),
                composition,
            }),
            None => composition.map(|composition| StoredVersion {
                state: LifecycleCode::Complete,
                preceding: None,
                composition: Some(composition),
            }),
        }
    }

    /// The answer to [`versions::unfinished_query`]: each version of `ehr`
    /// no other follows that holds a composition and is not complete.
    fn unfinished(&self, ehr: &EhrId) -> Rows {
        let followed: BTreeSet<&VersionUid> = self
            .states
            .iter()
            .filter(|((held, _), _)| held == ehr)
            .filter_map(|(_, (_, preceding))| preceding.as_ref())
            .collect();
        let rows = self
            .states
            .iter()
            .filter(|((held, uid), (state, _))| {
                held == ehr
                    && *state != LifecycleCode::Complete
                    && !followed.contains(uid)
                    && self.compositions.contains_key(&(held.clone(), uid.clone()))
            })
            .filter_map(|((_, uid), _)| serde_json::value::to_raw_value(uid.as_str()).ok())
            .map(|cell| vec![cell])
            .collect();
        Rows {
            columns: vec![Column {
                name: "version_uid".to_owned(),
                path: None,
            }],
            rows,
        }
    }

    /// Returns the fixture holding `template` as `id`.
    #[must_use]
    pub fn with_template(mut self, id: TemplateId, template: Template) -> Self {
        self.templates.insert(id, template);
        self
    }

    /// Returns the fixture answering `404` for `ehr`, as the CDR does for
    /// an EHR the reader's restrictions hide.
    #[must_use]
    pub fn hiding(mut self, ehr: EhrId) -> Self {
        self.hidden.insert(ehr);
        self
    }

    /// Returns the fixture refusing every call, as a CDR that is down.
    #[must_use]
    pub fn failing(mut self) -> Self {
        self.failing = true;
        self
    }

    /// Returns every call answered so far, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<Call> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns every stored query registered so far, with its text.
    #[must_use]
    pub fn registered(&self) -> BTreeMap<Query, String> {
        self.registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns every commit so far, in order, with its EHR.
    #[must_use]
    pub fn commits(&self) -> Vec<(EhrId, Commit)> {
        self.commits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Logs `call` and refuses it when the fixture is failing.
    fn log(&self, call: Call) -> Result<(), FixtureError> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
        if self.failing {
            Err(FixtureError::Refused)
        } else {
            Ok(())
        }
    }
}

impl CdrPort for FixtureCdr {
    type Error = FixtureError;

    fn ehr_of(
        &self,
        subject: &Subject,
    ) -> impl Future<Output = Result<Option<EhrId>, FixtureError>> + Send {
        ready(self.log(Call::EhrOf(subject.clone())).map(|()| {
            self.ehrs
                .get(&(subject.id().to_owned(), subject.namespace().to_owned()))
                .cloned()
        }))
    }

    fn reads_ehr(&self, ehr: &EhrId) -> impl Future<Output = Result<bool, FixtureError>> + Send {
        ready(self.log(Call::ReadsEhr(ehr.clone())).map(|()| {
            !self.hidden.contains(ehr)
                && (self.ehrs.values().any(|held| held == ehr)
                    || self.compositions.keys().any(|(held, _)| held == ehr))
        }))
    }

    fn register_query(
        &self,
        query: &StoredQuery,
    ) -> impl Future<Output = Result<(), FixtureError>> + Send {
        ready(self.log(Call::RegisterQuery(query.clone())).and_then(|()| {
            let mut registered = self
                .registered
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match registered.get(query.query()) {
                Some(held) if held != query.aql() => Err(FixtureError::QueryConflict),
                Some(_) => Ok(()),
                None => {
                    registered.insert(query.query().clone(), query.aql().to_owned());
                    Ok(())
                }
            }
        }))
    }

    fn query(
        &self,
        request: &QueryRequest,
    ) -> impl Future<Output = Result<Rows, FixtureError>> + Send {
        ready(self.log(Call::Query(request.clone())).and_then(|()| {
            let stated = self
                .queries
                .get(&key(&request.query, request.ehr.as_ref()))
                .cloned();
            let mut rows = match (stated, &request.ehr) {
                (Some(rows), _) => rows,
                (None, Some(ehr)) if request.query == *versions::unfinished_query().query() => {
                    self.unfinished(ehr)
                }
                (None, _) => return Err(FixtureError::UnknownQuery),
            };
            // NOTE: ITS-REST Release-1.1.0, Query API: `offset` skips rows and `fetch` bounds the page, as a CDR serves them.
            let skip = request
                .offset
                .map_or(0, |offset| usize::try_from(offset).unwrap_or(usize::MAX));
            rows.rows = rows
                .rows
                .into_iter()
                .skip(skip)
                .take(request.fetch.map_or(usize::MAX, |fetch| {
                    usize::try_from(fetch).unwrap_or(usize::MAX)
                }))
                .collect();
            Ok(rows)
        }))
    }

    fn composition(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> impl Future<Output = Result<Option<CompositionVersion>, FixtureError>> + Send {
        ready(
            self.log(Call::Composition(ehr.clone(), version.clone()))
                .map(|()| {
                    self.compositions
                        .get(&(ehr.clone(), version.clone()))
                        .cloned()
                }),
        )
    }

    fn version(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> impl Future<Output = Result<Option<StoredVersion>, FixtureError>> + Send {
        ready(
            self.log(Call::Version(ehr.clone(), version.clone()))
                .map(|()| self.held(ehr, version)),
        )
    }

    fn template(
        &self,
        id: &TemplateId,
    ) -> impl Future<Output = Result<Template, FixtureError>> + Send {
        ready(self.log(Call::Template(id.clone())).and_then(|()| {
            self.templates
                .get(id)
                .cloned()
                .ok_or_else(|| FixtureError::UnknownTemplate(id.clone()))
        }))
    }

    fn commit(
        &self,
        ehr: &EhrId,
        commit: &Commit,
    ) -> impl Future<Output = Result<ContributionUid, FixtureError>> + Send {
        ready(self.log(Call::Commit(ehr.clone())).map(|()| {
            let mut commits = self.commits.lock().unwrap_or_else(PoisonError::into_inner);
            commits.push((ehr.clone(), commit.clone()));
            ContributionUid::new(format!("fixture-contribution-{}", commits.len()))
        }))
    }
}
