// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The seeded reference CDR: a template FerroTASK writes itself, uploaded to
//! a started CDR, then EHRs created and compositions committed over ITS-REST
//! 1.1.0, from tens to tens of thousands in one run.
//!
//! One harness serves every suite that needs data in a real CDR: the
//! end-to-end tests of the execution core, the change-event fan-out and the
//! scale runs. [`Seeder::seed`] holds a fixed number of calls in flight, so
//! a large [`Plan`] is bounded by the CDR's commit rate and never by the
//! harness. The template, [`TEMPLATE`], is one `COMPOSITION` holding one
//! note `EVALUATION` with one `DV_TEXT` element; every composition is
//! synthetic and states RM 1.1.0, the release FerroTASK's model reads.
//!
//! No specification governs the harness: our own design over the ITS-REST
//! 1.1.0 EHR, Composition and Definition APIs.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ferrotask_engine::cdr::{EhrId, Subject, VersionUid};

/// The operational template every seeded composition conforms to.
pub const TEMPLATE: &str = include_str!("../fixtures/seed/ferrotask.e2e_note.v1.opt");

/// The canonical JSON of a seeded composition, with `{{start}}` and
/// `{{index}}` to fill.
const NOTE: &str = include_str!("../fixtures/seed/note.json");

/// The operational template of the retrieve benchmark's readings: one
/// reading `EVALUATION` whose one element is a `DV_DATE_TIME` the template
/// constrains to a complete date.
pub const READING_TEMPLATE: &str = include_str!("../fixtures/seed/ferrotask.e2e_reading.v1.opt");

/// The id [`READING_TEMPLATE`] states.
pub const READING_TEMPLATE_ID: &str = "ferrotask.e2e_reading.v1";

/// The operational template of the console's RM fixtures.
///
/// Their prototype entry and their test case composition name it: one encounter
/// `COMPOSITION` holding one weight `OBSERVATION` whose one element is a
/// `DV_QUANTITY`.
pub const ENCOUNTER_TEMPLATE: &str = include_str!("../fixtures/seed/synthetic.encounter.v1.opt");

/// The id [`ENCOUNTER_TEMPLATE`] states.
pub const ENCOUNTER_TEMPLATE_ID: &str = "synthetic.encounter.v1";

/// The archetype of the reading entry.
pub const READING_ARCHETYPE: &str = "openEHR-EHR-EVALUATION.ferrotask_reading.v1";

/// The path of the reading's time from the entry root.
pub const READING_TIME_PATH: &str = "/data[at0001]/items[at0002]/value";

/// The canonical JSON of a seeded reading, with `{{start}}` to fill.
const READING: &str = include_str!("../fixtures/seed/reading.json");

/// The canonical JSON of a seeded EHR's `EHR_STATUS`, with `{{subject}}` and
/// `{{namespace}}` to fill.
const EHR_STATUS: &str = include_str!("../fixtures/seed/ehr_status.json");

/// The id [`TEMPLATE`] states.
pub const TEMPLATE_ID: &str = "ferrotask.e2e_note.v1";

/// The archetype of the composition root.
pub const COMPOSITION_ARCHETYPE: &str = "openEHR-EHR-COMPOSITION.ferrotask_seed.v1";

/// The archetype of the note entry each composition holds.
pub const NOTE_ARCHETYPE: &str = "openEHR-EHR-EVALUATION.ferrotask_note.v1";

/// The path of the note's text from the entry root.
pub const NOTE_TEXT_PATH: &str = "/data[at0001]/items[at0002]/value";

/// The namespace every seeded subject is identified in, which EHRbase's
/// narrower namespace pattern admits as well as the RM's (#652).
pub const SUBJECT_NAMESPACE: &str = "ferrotask-test";

/// The RM release every seeded composition states.
pub const RM_VERSION: &str = "1.1.0";

/// The instant the first seeded composition's context starts; each later
/// one starts a minute after the one before it.
const FIRST_START: &str = "2026-01-01T08:00:00Z";

/// How long one call to the CDR may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// What a seeding run writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The EHRs, one per synthetic subject.
    pub ehrs: usize,
    /// The compositions committed to each EHR.
    pub compositions_per_ehr: usize,
    /// The most calls the run holds in flight.
    pub concurrency: usize,
}

/// One seeded EHR.
#[derive(Debug, Clone)]
pub struct SeededEhr {
    /// The synthetic subject the EHR is for, in [`SUBJECT_NAMESPACE`].
    pub subject: Subject,
    /// The EHR id the CDR gave it.
    pub ehr_id: EhrId,
    /// The version uid of each committed composition, in commit order.
    pub versions: Vec<VersionUid>,
}

/// What a seeding run wrote.
#[derive(Debug, Clone)]
pub struct Seeded {
    /// Every EHR, in subject order.
    pub ehrs: Vec<SeededEhr>,
    /// How long the run took.
    pub elapsed: Duration,
}

impl Seeded {
    /// Returns the number of compositions the run committed.
    #[must_use]
    pub fn compositions(&self) -> usize {
        self.ehrs.iter().map(|ehr| ehr.versions.len()).sum()
    }
}

/// A seeding call failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SeedError {
    /// The HTTP client could not be built.
    #[error("the seeding client could not be built")]
    Client(#[source] reqwest::Error),
    /// A call could not be sent or its answer read.
    #[error("the seeding call to {url} failed")]
    Send {
        /// The URL called.
        url: String,
        /// What the HTTP stack reported.
        #[source]
        source: reqwest::Error,
    },
    /// The CDR refused a call.
    #[error("the CDR answered {status} to {url}: {body}")]
    Refused {
        /// The URL called.
        url: String,
        /// The status it answered.
        status: reqwest::StatusCode,
        /// The body it answered, synthetic data alone.
        body: String,
    },
    /// The CDR answered a create with no `ETag` naming what it created.
    #[error("the CDR answered {url} with no ETag")]
    NoEtag {
        /// The URL called.
        url: String,
    },
    /// A seeding task stopped before it answered.
    #[error("a seeding task stopped")]
    Task(#[source] tokio::task::JoinError),
}

/// Seeds one reference CDR over its openEHR REST API.
#[derive(Debug, Clone)]
pub struct Seeder {
    http: reqwest::Client,
    base_url: Arc<str>,
}

impl Seeder {
    /// Returns a seeder of the CDR whose openEHR REST API root is
    /// `base_url`, as [`crate::containers::Cdr::base_url`] gives it.
    ///
    /// # Errors
    ///
    /// Returns [`SeedError::Client`] when the HTTP client does not build.
    pub fn new(base_url: &str) -> Result<Self, SeedError> {
        let http = reqwest::Client::builder()
            .timeout(CALL_TIMEOUT)
            .build()
            .map_err(SeedError::Client)?;
        Ok(Self {
            http,
            base_url: Arc::from(base_url),
        })
    }

    /// Uploads `template` as an ADL 1.4 operational template.
    ///
    /// # Errors
    ///
    /// Returns [`SeedError::Send`] when the call fails and
    /// [`SeedError::Refused`] for any answer but `201` or `204`.
    pub async fn upload(&self, template: &'static str) -> Result<(), SeedError> {
        let url = format!("{}/definition/template/adl1.4", self.base_url);
        let response = self
            .http
            .post(&url)
            .header("Content-Type", "application/xml")
            .header("Prefer", "return=minimal")
            .body(template)
            .send()
            .await
            .map_err(|source| SeedError::Send {
                url: url.clone(),
                source,
            })?;
        accepted(url, response).await.map(drop)
    }

    /// Creates the EHR of `subject` and returns its id.
    ///
    /// # Errors
    ///
    /// Returns [`SeedError::Send`] when the call fails,
    /// [`SeedError::Refused`] for any answer but `201` or `204`, and
    /// [`SeedError::NoEtag`] when the answer names no EHR.
    pub async fn create_ehr(&self, subject: &Subject) -> Result<EhrId, SeedError> {
        let url = format!("{}/ehr", self.base_url);
        let response = self
            .http
            .post(&url)
            .header("Prefer", "return=minimal")
            .header("Content-Type", "application/json")
            .body(ehr_status(subject))
            .send()
            .await
            .map_err(|source| SeedError::Send {
                url: url.clone(),
                source,
            })?;
        accepted(url, response).await.map(EhrId::new)
    }

    /// Commits `composition` to `ehr` and returns its version uid.
    ///
    /// # Errors
    ///
    /// As [`Seeder::create_ehr`].
    pub async fn commit(&self, ehr: &EhrId, composition: &str) -> Result<VersionUid, SeedError> {
        let url = format!("{}/ehr/{}/composition", self.base_url, ehr.as_str());
        let response = self
            .http
            .post(&url)
            .header("Prefer", "return=minimal")
            .header("Content-Type", "application/json")
            .body(composition.to_owned())
            .send()
            .await
            .map_err(|source| SeedError::Send {
                url: url.clone(),
                source,
            })?;
        accepted(url, response).await.map(VersionUid::new)
    }

    /// Saves `composition` in `ehr` as an incomplete version
    /// (`openehr::553`), above the version `over` or as a composition of
    /// its own, and returns its version uid.
    ///
    /// # Errors
    ///
    /// As [`Seeder::create_ehr`].
    pub async fn draft(
        &self,
        ehr: &EhrId,
        over: Option<&VersionUid>,
        composition: &str,
    ) -> Result<VersionUid, SeedError> {
        let compositions = format!("{}/ehr/{}/composition", self.base_url, ehr.as_str());
        let (url, request) = match over {
            Some(version) => {
                let url = format!("{compositions}/{}", version.object());
                let request = self
                    .http
                    .put(&url)
                    .header("If-Match", format!("\"{}\"", version.as_str()));
                (url, request)
            }
            None => (compositions.clone(), self.http.post(&compositions)),
        };
        let response = request
            .header("Prefer", "return=minimal")
            .header("Content-Type", "application/json")
            // NOTE: ITS-REST 1.1.0 overview, openehr-version: the header names the lifecycle state of the version committed.
            .header("openehr-version", r#"lifecycle_state.code_string="553""#)
            .body(composition.to_owned())
            .send()
            .await
            .map_err(|source| SeedError::Send {
                url: url.clone(),
                source,
            })?;
        accepted(url, response).await.map(VersionUid::new)
    }

    /// Deletes the composition whose latest version is `version` in `ehr`
    /// and returns the uid of the deleted version.
    ///
    /// # Errors
    ///
    /// As [`Seeder::create_ehr`].
    pub async fn delete(&self, ehr: &EhrId, version: &VersionUid) -> Result<VersionUid, SeedError> {
        let url = format!(
            "{}/ehr/{}/composition/{}",
            self.base_url,
            ehr.as_str(),
            version.as_str()
        );
        let response = self
            .http
            .delete(&url)
            .send()
            .await
            .map_err(|source| SeedError::Send {
                url: url.clone(),
                source,
            })?;
        accepted(url, response).await.map(VersionUid::new)
    }

    /// Uploads [`TEMPLATE`], creates `plan.ehrs` EHRs and commits
    /// `plan.compositions_per_ehr` notes to each, with at most
    /// `plan.concurrency` calls in flight.
    ///
    /// Subject `n` is `seeded-subject-{n}` in [`SUBJECT_NAMESPACE`], and
    /// composition `n` of the run is [`note`]`(n)`.
    ///
    /// # Errors
    ///
    /// Returns the first [`SeedError`] of a call; what was committed before
    /// it stays committed.
    pub async fn seed(&self, plan: &Plan) -> Result<Seeded, SeedError> {
        let started = Instant::now();
        self.upload(TEMPLATE).await?;
        let concurrency = plan.concurrency.max(1);
        let mut subjects: Vec<Subject> = (0..plan.ehrs).map(subject).collect();
        // NOTE: FerroTASK #653: a fresh EHRbase answers concurrent first writes 409, so the first EHR is created alone.
        let rest = subjects.split_off(subjects.len().min(1));
        let mut ehr_ids = Vec::with_capacity(plan.ehrs);
        for first in &subjects {
            ehr_ids.push(self.create_ehr(first).await?);
        }
        ehr_ids.extend(
            bounded(rest, concurrency, {
                let seeder = self.clone();
                move |_, subject| {
                    let seeder = seeder.clone();
                    async move { seeder.create_ehr(&subject).await }
                }
            })
            .await?,
        );
        let per_ehr = plan.compositions_per_ehr;
        let targets = ehr_ids
            .iter()
            .flat_map(|ehr| std::iter::repeat_n(ehr.clone(), per_ehr))
            .collect();
        let versions = bounded(targets, concurrency, {
            let seeder = self.clone();
            move |index, ehr| {
                let seeder = seeder.clone();
                async move { seeder.commit(&ehr, &note(index)).await }
            }
        })
        .await?;
        let mut versions = versions.into_iter();
        let ehrs = ehr_ids
            .into_iter()
            .enumerate()
            .map(|(index, ehr_id)| SeededEhr {
                subject: subject(index),
                ehr_id,
                versions: versions.by_ref().take(per_ehr).collect(),
            })
            .collect();
        Ok(Seeded {
            ehrs,
            elapsed: started.elapsed(),
        })
    }

    /// Commits `count` more notes to `ehrs`, round robin, with at most
    /// `concurrency` calls in flight, and returns their version uids in
    /// order. Note `k` of the call is [`note`]`(first + k)`, so a run that
    /// grows a seeded CDR keeps every note's text distinct.
    ///
    /// # Errors
    ///
    /// Returns the first [`SeedError`] of a call; what was committed before
    /// it stays committed.
    pub async fn grow(
        &self,
        ehrs: &[EhrId],
        first: usize,
        count: usize,
        concurrency: usize,
    ) -> Result<Vec<VersionUid>, SeedError> {
        let targets = ehrs.iter().cycle().take(count).cloned().collect();
        bounded(targets, concurrency.max(1), {
            let seeder = self.clone();
            move |index, ehr| {
                let seeder = seeder.clone();
                async move {
                    seeder
                        .commit(&ehr, &note(first.saturating_add(index)))
                        .await
                }
            }
        })
        .await
    }
}

/// Returns the synthetic subject `index` of a run.
#[must_use]
pub fn subject(index: usize) -> Subject {
    Subject::new(format!("seeded-subject-{index}"), SUBJECT_NAMESPACE)
}

/// Returns the canonical JSON of note composition `index` of a run: one
/// note whose text names the index, its context starting `index` minutes
/// after the run's first.
#[must_use]
pub fn note(index: usize) -> String {
    let start = FIRST_START
        .parse::<jiff::Timestamp>()
        .ok()
        .and_then(|first| {
            let minutes = i64::try_from(index).ok()?;
            first
                .checked_add(jiff::SignedDuration::from_mins(minutes))
                .ok()
        })
        .map_or_else(|| FIRST_START.to_owned(), |at| at.to_string());
    NOTE.replace("{{start}}", &start)
        .replace("{{index}}", &index.to_string())
}

/// Returns the canonical JSON of a reading taken, and its composition
/// started, at `at`.
#[must_use]
pub fn reading(at: jiff::Timestamp) -> String {
    READING.replace("{{start}}", &at.to_string())
}

/// Returns the `EHR_STATUS` that creates the EHR of `subject`, whose id and
/// namespace the seeder writes itself and need no JSON escape.
fn ehr_status(subject: &Subject) -> String {
    EHR_STATUS
        .replace("{{subject}}", subject.id())
        .replace("{{namespace}}", subject.namespace())
}

/// Returns the `ETag` value of a `201` or `204` answer to `url`, its quotes
/// removed, or the refusal it is.
async fn accepted(url: String, response: reqwest::Response) -> Result<String, SeedError> {
    let status = response.status();
    if status != reqwest::StatusCode::CREATED && status != reqwest::StatusCode::NO_CONTENT {
        return match response.text().await {
            Ok(body) => Err(SeedError::Refused { url, status, body }),
            Err(source) => Err(SeedError::Send { url, source }),
        };
    }
    response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(|etag| etag.trim_start_matches("W/").trim_matches('"').to_owned())
        .ok_or(SeedError::NoEtag { url })
}

/// Runs `call` on every input, with its index, with at most `concurrency`
/// calls in flight, and returns the answers in input order.
async fn bounded<I, T, F, Fut>(
    inputs: Vec<I>,
    concurrency: usize,
    call: F,
) -> Result<Vec<T>, SeedError>
where
    I: Send + 'static,
    T: Send + 'static,
    F: Fn(usize, I) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T, SeedError>> + Send + 'static,
{
    let count = inputs.len();
    let pending = Arc::new(Mutex::new(inputs.into_iter().enumerate()));
    let call = Arc::new(call);
    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..concurrency.min(count) {
        let pending = Arc::clone(&pending);
        let call = Arc::clone(&call);
        workers.spawn(async move {
            let mut done = Vec::new();
            loop {
                let next = pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .next();
                let Some((index, input)) = next else {
                    return Ok::<_, SeedError>(done);
                };
                done.push((index, call(index, input).await?));
            }
        });
    }
    let mut answers = Vec::with_capacity(count);
    // NOTE: no specification governs this: our own design; returning on the
    // first failure drops the set, which aborts every other call.
    while let Some(joined) = workers.join_next().await {
        answers.extend(joined.map_err(SeedError::Task)??);
    }
    answers.sort_by_key(|(index, _)| *index);
    Ok(answers.into_iter().map(|(_, answer)| answer).collect())
}
