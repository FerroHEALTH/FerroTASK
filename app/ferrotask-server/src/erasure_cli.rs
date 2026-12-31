// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The erasure subcommands: an erasure, its replay after a restore, the
//! run that erases, and the rotation of the lookup keys.

use crate::{audit, connect, journal, journal_parts, reconcile};
use std::process::ExitCode;

use ferrohealth_server::run::Failure;

use crate::cli::ErasureCommand;
use crate::config::Settings;
use crate::config::error::Error;

/// Runs the privacy role's erasure job `command`.
pub(crate) async fn erasure(
    settings: Settings,
    command: ErasureCommand,
) -> Result<ExitCode, Failure> {
    match command {
        ErasureCommand::Run { ehr, pending } => {
            Box::pin(erasure_run(settings, ehr.as_deref(), pending)).await
        }
        ErasureCommand::Reconcile => Box::pin(reconcile::erasure_reconcile(settings)).await,
        ErasureCommand::Replay => Box::pin(erasure_replay(settings)).await,
        ErasureCommand::Confirm {
            candidate,
            cdr_reference,
            by,
        } => {
            Box::pin(reconcile::erasure_decide(
                settings,
                candidate,
                &by,
                ferrotask_store::privacy::Decision::Confirmed {
                    cdr_reference: &cdr_reference,
                },
            ))
            .await
        }
        ErasureCommand::Dismiss {
            candidate,
            reason,
            by,
        } => {
            Box::pin(reconcile::erasure_decide(
                settings,
                candidate,
                &by,
                ferrotask_store::privacy::Decision::Dismissed { reason: &reason },
            ))
            .await
        }
    }
}

/// Runs `erasure replay` as the privacy role and reports what it did; each
/// erasure entry whose subject key the restored store lacks is named.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn erasure_replay(settings: Settings) -> Result<ExitCode, Failure> {
    use ferrotask_store::privacy::Journal;
    let Settings {
        store: stores,
        keys,
        journal: journal_settings,
        ..
    } = settings;
    let certificates =
        crate::required(keys.journal_certificates, "keys.journal_certificates_file")?;
    let (key, sink) = journal_parts(keys.journal, journal_settings.sink)?;
    let (store, lane) = journal::privacy_lane(stores.privacy.as_ref(), key, sink).await?;
    let ran = async {
        let policy = journal::passed(&store, &lane, "replay").await?;
        let named = ferrotask_store::journal::lift::erasures_of(lane.sink(), &certificates)
            .await
            .map_err(|error| Failure::from(error).with_context("the erasure replay failed"))?;
        let journal = Journal {
            signer: lane.signer(),
            view: lane.view(),
        };
        let replayed = ferrotask_store::erasure_replay::erasure_replay(store.pool(), journal, &named)
            .await
            .map_err(|error| Failure::from(error).with_context("the erasure replay failed"))?;
        lane.pass(policy).await.map_err(|error| {
            Failure::from(error).with_context(
                "the erasure replay is complete but its journal entry is not yet published; the next publisher run appends it",
            )
        })?;
        Ok::<_, Failure>(replayed)
    }
    .await;
    store.close().await;
    let replayed = ran?;
    println!(
        "ferrotask: erasure replay complete at entry {}: {} erasures queued again, {} dismissals applied, {} subjects erased",
        replayed.completion,
        replayed.requeued,
        replayed.dismissed,
        replayed.erased.len()
    );
    for (seq, key_id) in &replayed.missing {
        println!(
            "ferrotask: erasure entry {seq} names subject key {key_id}, which the restored store does not hold; make the request again by EHR id"
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Runs `erasure run --ehr` or `--pending` and reports each outcome; a run
/// that finds no subject key exits 1, never as a success.
///
/// The job reads the sink first and refuses while it cannot be read, so the
/// privacy-role request is checked against it; it commits the request under
/// the privacy journal key and publishes before it exits.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
async fn erasure_run(
    settings: Settings,
    ehr: Option<&str>,
    pending: bool,
) -> Result<ExitCode, Failure> {
    use ferrotask_store::erasure::{self, Erasure};
    use ferrotask_store::privacy::Journal;
    let Settings {
        store: stores,
        keys,
        journal: journal_settings,
        audit,
        ..
    } = settings;
    let (key, sink) = journal_parts(keys.journal, journal_settings.sink)?;
    let job = audit::job(audit.as_deref())?;
    let place = audit::step::reserve(job.log()).await.map_err(|error| {
        Failure::from(error).with_context("the erasure's access record has no place")
    })?;
    let (store, lane) = journal::privacy_lane(stores.privacy.as_ref(), key, sink).await?;
    let ran = async {
        let policy = journal::passed(&store, &lane, "erasure").await?;
        let journal = Journal {
            signer: lane.signer(),
            view: lane.view(),
        };
        let outcomes = match (ehr, pending) {
            (Some(ehr), false) => erasure::erase_ehr(store.pool(), ehr, &keys.lookup, journal)
                .await
                .map(|outcome| vec![outcome]),
            _ => erasure::erase_pending(store.pool())
                .await
                .map(|outcomes| outcomes.into_iter().map(|(_, outcome)| outcome).collect()),
        }
        .map_err(|error| Failure::from(error).with_context("the erasure failed"))?;
        lane.pass(policy).await.map_err(|error| {
            Failure::from(error).with_context(
                "the erasure is committed but its journal entry is not yet published; the next publisher run appends it",
            )
        })?;
        Ok::<_, Failure>(outcomes)
    }
    .await;
    store.close().await;
    erasure_records(job.log(), place, ran.as_ref().map(Vec::as_slice)).await;
    audit::finish_job(job, audit.as_deref()).await;
    let outcomes = ran?;
    let mut found = true;
    for outcome in &outcomes {
        match outcome {
            Erasure::Erased {
                key_id,
                abandoned,
                executions,
            } => {
                tracing::info!(%key_id, abandoned = abandoned.len(), executions = executions.len(), "subject erased");
                println!(
                    "ferrotask: subject key {key_id} destroyed, {} executions abandoned, the operational rows of {} executions deleted",
                    abandoned.len(),
                    executions.len()
                );
            }
            Erasure::NoSubjectKey => {
                tracing::warn!("erasure found no subject key");
                println!("ferrotask: no_subject_key");
                found = false;
            }
        }
    }
    if outcomes.is_empty() {
        println!("ferrotask: the erasure queue is empty");
    }
    Ok(if found || pending {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The accessor an erasure run is recorded under: the privacy role's
/// process, since `erasure run` names no person; the person who confirmed
/// each erasure is named in the confirmation's own record.
const ERASURE_ACCESSOR: &str = "ferrotask:privacy";

/// Records each subject key `ran` destroyed, the first in `place`, and a
/// failed run once, naming no key.
async fn erasure_records(
    log: &audit::AccessLog,
    place: audit::Place,
    ran: Result<&[ferrotask_store::erasure::Erasure], &Failure>,
) {
    use ehds_logging::record::Outcome;
    use ferrotask_store::erasure::Erasure;
    let Ok(outcomes) = ran else {
        let access = audit::step::access(
            audit::step::Step::EraseFailed,
            audit::system(ERASURE_ACCESSOR),
            Outcome::SeriousFailure,
        );
        audit::step::settle(place, access).await;
        return;
    };
    let keys: Vec<String> = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Erasure::Erased { key_id, .. } => Some(key_id.to_string()),
            Erasure::NoSubjectKey => None,
        })
        .collect();
    let mut place = Some(place);
    for key in &keys {
        let access = audit::step::access(
            audit::step::Step::Erase(key),
            audit::system(ERASURE_ACCESSOR),
            Outcome::Success,
        );
        match place.take() {
            Some(reserved) => audit::step::settle(reserved, access).await,
            None => {
                if let Err(error) = log.store(access).await {
                    tracing::error!(error = %error, "the access record of an erasure could not be stored");
                }
            }
        }
    }
}

/// Runs `keys rotate-lookup --to`.
#[expect(
    clippy::print_stdout,
    reason = "the job's report goes to standard output"
)]
pub(crate) async fn rotate_lookup(settings: Settings, to: &str) -> Result<ExitCode, Failure> {
    let kek = settings.keys.kek.as_ref().ok_or_else(|| {
        Failure::refused_configuration(Error::Missing {
            key: String::from("keys.kek"),
        })
    })?;
    let store = connect(Some(&settings.store.application), "store.url").await?;
    let rewritten =
        ferrotask_store::subject::rotate_lookup(store.pool(), &settings.keys.lookup, to, kek).await;
    store.close().await;
    let rewritten = rewritten
        .map_err(|error| Failure::from(error).with_context("the lookup-key rotation failed"))?;
    println!("ferrotask: {rewritten} subject keys re-indexed under lookup key {to}");
    Ok(ExitCode::SUCCESS)
}
