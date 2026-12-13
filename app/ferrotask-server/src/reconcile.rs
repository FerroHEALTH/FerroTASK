// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's reconciliation jobs (`docs/architecture.md` section
//! 8.5): `erasure reconcile`, `erasure confirm` and `erasure dismiss`.
//!
//! `erasure reconcile` connects as the privacy role, unwraps every subject
//! key under the key-encryption key (each unwrap recorded in the history),
//! and asks the CDR's existence check about the EHR ids, 100 a call, under
//! the privacy role's own CDR client identity, never the service identity.
//! A `deleted` or `unknown` answer raises a candidate by the rules of
//! `ferrotask_store::reconcile`; a CDR without the check raises none, and a
//! failed check raises nothing for its ids and fails the run so the next
//! run retries. It then lists every undecided candidate with what the
//! privacy role sees before deciding, naming no EHR id and no clinical
//! value. `erasure confirm` and `erasure dismiss` decide one candidate under
//! the privacy role's journal key, the confirm citing the CDR's reference
//! and queueing the erasure, each recorded in the key's history. No
//! specification governs this: our own design.

use std::process::ExitCode;
use std::sync::Arc;

use ehds_logging::record::Outcome;
use ferrohealth_server::run::Failure;
use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr};
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_cdr::existence::{Existence, ExistenceAnswer, MAX_IDS};
use ferrotask_engine::cdr::EhrId;
use ferrotask_store::erasure::ERASURE_CATEGORY;
use ferrotask_store::history::{self, ArtefactKind, Body, Record};
use ferrotask_store::journal::SigningRole;
use ferrotask_store::privacy::{Decision, Journal, decide};
use ferrotask_store::reconcile::{self, CandidateView, Status, Subject};
use ferrotask_store::store::Store;

use crate::audit::cdr::Recorder;
use crate::audit::step::{self, Step};
use crate::config::Settings;
use crate::config::credentials::PrivacyCdr;
use crate::config::error::Error;
use crate::{cdr, connect, journal, journal_parts, settings, store_policy};

/// The event kind of the history record of a confirmed candidate.
pub const CONFIRMED_EVENT: &str = "candidate_confirmed";

/// The event kind of the history record of a dismissed candidate.
pub const DISMISSED_EVENT: &str = "candidate_dismissed";

/// What one reconciliation run did.
#[derive(Debug, Default)]
pub struct Tally {
    /// The EHRs the check answered for.
    pub checked: usize,
    /// The candidates raised, by id.
    pub raised: Vec<i64>,
    /// The EHRs whose check failed, which raise nothing.
    pub failed: usize,
    /// Whether the CDR has no existence check.
    pub unsupported: bool,
}

/// Returns the store-side status of the CDR's answer.
fn status(existence: Existence) -> Status {
    match existence {
        Existence::Exists => Status::Exists,
        Existence::Deleted {
            deleted_at,
            audit_reference,
        } => Status::Deleted {
            deleted_at,
            audit_reference,
        },
        Existence::Unknown => Status::Unknown,
    }
}

/// Prints `view`, which names no EHR id and no clinical value.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
fn print_view(view: &CandidateView) {
    println!(
        "ferrotask: candidate {} key {} status {} raised {} checked {} cdr_deleted_at {} cdr_audit_reference {} feed_erase_event {} executions {} running {}",
        view.candidate_id,
        view.key_id,
        view.existence,
        view.raised_at,
        view.checked_at.as_deref().unwrap_or("-"),
        view.cdr_deleted_at.as_deref().unwrap_or("-"),
        view.cdr_audit_reference.as_deref().unwrap_or("-"),
        if view.erase_event { "yes" } else { "no" },
        view.executions.len(),
        view.running(),
    );
    for execution in &view.executions {
        println!(
            "ferrotask:   execution {} definition {} status {}",
            execution.execution_id, execution.artefact, execution.status
        );
    }
}

/// Returns the CDR client at `base` acting for the privacy role's `identity`.
fn client(identity: PrivacyCdr, base: url::Url) -> Result<ItsRestCdr, Failure> {
    let tls = *identity.tls;
    let token = ServiceToken::new(identity.grant).map_err(|error| {
        Failure::from(error).with_context("the privacy role's CDR client does not build")
    })?;
    ItsRestCdr::new(&CdrConfig::new(tls), move || Some(base.clone()), token)
        .map_err(|error| Failure::from(error).with_context("the CDR client does not build"))
}

/// Asks the existence check about every subject, 100 a call, each call
/// recorded by `recorder`, and records each answer; a failed call raises
/// nothing for its ids.
///
/// # Errors
///
/// Returns a [`Failure`] when an answer does not record in the store; a
/// failed check is counted in [`Tally::failed`], never an error.
pub async fn check(
    cdr: &ItsRestCdr,
    recorder: &Recorder,
    store: &Store,
    subjects: &[Subject],
) -> Result<Tally, Failure> {
    let mut tally = Tally::default();
    for batch in subjects.chunks(MAX_IDS) {
        let ids: Vec<EhrId> = batch
            .iter()
            .map(|subject| EhrId::new(subject.ehr_id()))
            .collect();
        match recorder.ehr_existence(cdr, &ids).await {
            Ok(ExistenceAnswer::Unsupported) => {
                tally.unsupported = true;
                break;
            }
            Ok(ExistenceAnswer::Answered(answers)) => {
                for (subject, existence) in batch.iter().zip(answers) {
                    tally.checked = tally.checked.saturating_add(1);
                    let raised =
                        reconcile::record(store.pool(), subject.key_id(), &status(existence))
                            .await
                            .map_err(|error| {
                                Failure::from(error)
                                    .with_context("an existence answer does not record")
                            })?;
                    tally.raised.extend(raised);
                }
            }
            Err(error) => {
                tracing::warn!(%error, ids = ids.len(), "the existence check failed");
                tally.failed = tally.failed.saturating_add(ids.len());
            }
        }
    }
    Ok(tally)
}

/// Runs `erasure reconcile`.
///
/// # Errors
///
/// Returns a [`Failure`] when the key-encryption key, the privacy role's
/// CDR client or its store credential is not configured, a key does not
/// open, or the store refuses; a failed existence check is no error and
/// exits 1 once every other batch has run.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
pub async fn erasure_reconcile(settings: Settings) -> Result<ExitCode, Failure> {
    let Settings {
        store: stores,
        keys,
        credentials,
        audit,
        ..
    } = settings;
    let kek = keys.kek.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("keys.kek"),
        })
    })?;
    let identity = credentials.privacy_cdr.ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("credentials.privacy_cdr"),
        })
    })?;
    let job = crate::audit::job(audit.as_deref())?;
    let accessor = crate::audit::system(&identity.grant.client_id);
    let store = connect(stores.privacy.as_ref(), "store.privacy_url").await?;
    let ran = async {
        let rows =
            ferrotask_store::settings::current(store.pool(), ferrotask_store::page::Window::ALL)
                .await
                .map_err(|error| Failure::from(error).with_context("the settings do not read"))?;
        let snapshot = settings::snapshot::from_rows(&rows)
            .map_err(|error| Failure::from(error).with_context("the settings do not read"))?;
        let Some(base) = cdr::base_url(&snapshot) else {
            println!("ferrotask: no CDR is set; no candidate raised");
            return Ok::<_, Failure>(None);
        };
        let recorder = Recorder::new(job.log().clone(), accessor, {
            let base = base.clone();
            move || Some(base.clone())
        });
        let cdr = client(identity, base)?;
        let subjects = reconcile::subjects(store.pool(), &kek)
            .await
            .map_err(|error| Failure::from(error).with_context("the subject keys do not open"))?;
        let tally = check(&cdr, &recorder, &store, &subjects).await?;
        let open = reconcile::open_candidates(store.pool())
            .await
            .map_err(|error| Failure::from(error).with_context("the candidates do not read"))?;
        Ok(Some((tally, open)))
    }
    .await;
    store.close().await;
    crate::audit::finish_job(job, audit.as_deref()).await;
    let Some((tally, open)) = ran? else {
        return Ok(ExitCode::SUCCESS);
    };
    tracing::info!(
        checked = tally.checked,
        raised = tally.raised.len(),
        failed = tally.failed,
        unsupported = tally.unsupported,
        "erasure reconciliation ran"
    );
    if tally.unsupported {
        println!("ferrotask: the CDR has no existence check; no candidate raised");
    }
    println!(
        "ferrotask: {} EHRs checked, {} candidates raised, {} checks failed",
        tally.checked,
        tally.raised.len(),
        tally.failed
    );
    for view in &open {
        print_view(view);
    }
    Ok(if tally.failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The body of a decision's history record.
#[derive(serde::Serialize)]
struct DecisionBody {
    candidate_id: i64,
}

/// Returns the refusal of an empty value of `flag`.
fn require(flag: &'static str, value: &str) -> Result<(), Failure> {
    if value.trim().is_empty() {
        return Err(Failure::refused_configuration(Error::Value {
            key: flag.to_owned(),
            rule: "it must not be empty",
        }));
    }
    Ok(())
}

/// Stores in `place` the record of `decision` by `decided_by` on the
/// candidate of the subject key `key`, which committed when `key` is
/// known.
async fn decision_record(
    place: crate::audit::Place,
    decided_by: &str,
    decision: Decision<'_>,
    key: Option<String>,
) {
    let outcome = if key.is_some() {
        Outcome::Success
    } else {
        Outcome::SeriousFailure
    };
    let key = key.unwrap_or_default();
    let (taken, reason) = match decision {
        Decision::Confirmed { .. } => (Step::Confirm(&key), None),
        Decision::Dismissed { reason } => (Step::Dismiss(&key), Some(reason)),
    };
    step::settle(
        place,
        step::access(taken, step::named(decided_by, reason), outcome),
    )
    .await;
}

/// Runs `erasure confirm` or `erasure dismiss` on `candidate` for
/// `decided_by`.
///
/// # Errors
///
/// Returns a [`Failure`] for an empty `--by`, `--cdr-reference` or
/// `--reason`, a candidate that is not undecided, or a journal or store
/// that refuses the decision.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
pub async fn erasure_decide(
    settings: Settings,
    candidate: i64,
    decided_by: &str,
    decision: Decision<'_>,
) -> Result<ExitCode, Failure> {
    require("--by", decided_by)?;
    let event = match decision {
        Decision::Confirmed { cdr_reference } => {
            require("--cdr-reference", cdr_reference)?;
            CONFIRMED_EVENT
        }
        Decision::Dismissed { reason } => {
            require("--reason", reason)?;
            DISMISSED_EVENT
        }
    };
    let Settings {
        store: stores,
        keys,
        journal: journal_settings,
        audit,
        ..
    } = settings;
    let (key, sink) = journal_parts(keys.journal, journal_settings.sink)?;
    let job = crate::audit::job(audit.as_deref())?;
    let place = step::reserve(job.log()).await.map_err(|error| {
        Failure::from(error).with_context("the decision's access record has no place")
    })?;
    let store = connect(stores.privacy.as_ref(), "store.privacy_url").await?;
    let lane = journal::Lane::new(
        store.clone(),
        sink,
        Arc::new(key.into_role(SigningRole::Privacy)),
    );
    let ran = async {
        let policy = store_policy(&store).await?;
        lane.pass(policy).await.map_err(|error| {
            Failure::from(error).with_context("the journal sink or the store refuses the decision")
        })?;
        let mut tx = store.pool().begin().await?;
        let key_id: Option<sqlx::types::Uuid> = sqlx::query_scalar(
            "SELECT key_id FROM erasure_candidate WHERE candidate_id = $1 AND decision IS NULL",
        )
        .bind(candidate)
        .fetch_optional(&mut *tx)
        .await?;
        decide(
            &mut tx,
            Journal {
                signer: lane.signer(),
                view: lane.view(),
            },
            candidate,
            decided_by,
            decision,
        )
        .await
        .map_err(|error| Failure::from(error).with_context("the decision is refused"))?;
        if let Some(key_id) = key_id {
            history::append(
                &mut tx,
                key_id,
                &Record {
                    event_kind: event.to_owned(),
                    artefact_kind: ArtefactKind::Tp,
                    data_category: ERASURE_CATEGORY.to_owned(),
                    body: Body::Clear(serde_json::to_vec(&DecisionBody {
                        candidate_id: candidate,
                    })?),
                },
            )
            .await
            .map_err(|error| Failure::from(error).with_context("the decision is not recorded"))?;
        }
        tx.commit().await?;
        lane.pass(policy).await.map_err(|error| {
            Failure::from(error).with_context(
                "the decision is committed but its journal entry is not yet published; the next publisher run appends it",
            )
        })?;
        Ok::<_, Failure>(key_id.map(|id| id.to_string()))
    }
    .await;
    store.close().await;
    decision_record(
        place,
        decided_by,
        decision,
        ran.as_ref().ok().cloned().flatten(),
    )
    .await;
    crate::audit::finish_job(job, audit.as_deref()).await;
    ran?;
    tracing::info!(candidate, event, "erasure candidate decided");
    println!("ferrotask: candidate {candidate} {event}");
    Ok(ExitCode::SUCCESS)
}
