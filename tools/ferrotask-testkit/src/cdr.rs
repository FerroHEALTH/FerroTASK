// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The fixture CDR adapter: the engine's CDR port answered from files, so
//! the GDL2 and TP corpora run with no server (`docs/architecture.md`
//! section 9.1).
//!
//! A fixture directory holds `cdr.toml`, which names each subject's EHR and
//! each query's result set file, the compositions under
//! `compositions/<ehr id>/<version uid>.json` in canonical JSON, and the
//! templates under `templates/adl1.4/<template id>.opt` and
//! `templates/adl2/<template id>.adl`. A subject or a composition the
//! fixture does not hold answers as the CDR's `404` does, absent; a query
//! or a template it does not hold is a [`FixtureError`]. Commits are kept,
//! and every call is logged. The fixtures are synthetic: no patient data.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ferrotask_engine::cdr::{
    CdrPort, Column, Commit, CompositionVersion, ContributionUid, EhrId, Query, QueryRequest, Rows,
    Subject, Template, TemplateId, VersionUid,
};
use openehr_rm::v1_2::composition::composition::Composition;
use serde::Deserialize;
use serde_json::value::RawValue;

/// One call the fixture answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// A subject resolution.
    EhrOf(Subject),
    /// A query.
    Query(QueryRequest),
    /// A composition read.
    Composition(EhrId, VersionUid),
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

/// One query row of `cdr.toml`: an ad hoc text or a stored name, the EHR it
/// runs within, and the result set file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryRow {
    aql: Option<String>,
    stored: Option<String>,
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
    compositions: BTreeMap<(EhrId, VersionUid), CompositionVersion>,
    templates: BTreeMap<TemplateId, Template>,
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
    let (kind, text) = match query {
        Query::AdHoc(text) => ("aql", text.as_str()),
        Query::Stored(name) => ("stored", name.as_str()),
    };
    format!(
        "{kind}\u{0}{text}\u{0}{}",
        ehr.map(EhrId::as_str).unwrap_or_default()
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
            let query = match (row.aql, row.stored) {
                (Some(text), None) => Query::AdHoc(text),
                (None, Some(name)) => Query::Stored(name),
                _ => {
                    return Err(FixtureError::Shape {
                        path: manifest_path,
                        source: "a query row names exactly one of aql and stored".into(),
                    });
                }
            };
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

    /// Returns the fixture holding `template` as `id`.
    #[must_use]
    pub fn with_template(mut self, id: TemplateId, template: Template) -> Self {
        self.templates.insert(id, template);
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

    fn query(
        &self,
        request: &QueryRequest,
    ) -> impl Future<Output = Result<Rows, FixtureError>> + Send {
        ready(self.log(Call::Query(request.clone())).and_then(|()| {
            self.queries
                .get(&key(&request.query, request.ehr.as_ref()))
                .cloned()
                .ok_or(FixtureError::UnknownQuery)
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
