// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points, from intent to outcome
//! (`docs/architecture.md` section 9.4).
//!
//! [`intend`] builds a composition through its commit template, stamped
//! with the key, and writes the intent before any CDR call. [`Committer`]
//! claims each point in `intent` in a transaction of its own, asks the CDR
//! for the key, adopts a composition the CDR holds or writes once, and
//! records the outcome, or the failed attempt with the CDR status, the
//! refusal class and the request id, in that transaction. A process killed
//! during an attempt rolls its claim back, and the next claim asks the CDR
//! for the key before it writes. Every engine commit runs under the
//! service identity (section 9.5). No specification governs this: our own
//! design.

use std::sync::atomic::{AtomicBool, Ordering};

use ferrotask_cdr::commit::compose::{CommitTemplate, ComposeError, FlatDocument, Origin};
use ferrotask_cdr::commit::key::{CommitKey, KeyError};
use ferrotask_cdr::commit::point::{self, Attempt, AttemptError, Outcome};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::{CdrPort, EhrId, EngineAudit};
use ferrotask_store::commit::{self as store, CommitPointError, Failure, NewPoint};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use jiff::Timestamp;
use openehr_rm::v1_2::common::generic::party_identified::{PartyIdentified, PartyIdentifiedData};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::composition::composition::Composition;
use uuid::Uuid;

/// The most points one pass attempts, so a backlog never starves the tick.
pub const ATTEMPTS_PER_PASS: usize = 64;

/// The name the contribution's audit gives the committer; the CDR names
/// the service identity's own party in its place (section 9.5).
const SERVICE_NAME: &str = "FerroTASK";

/// A commit point that could not be written or attempted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommitError {
    /// The composition is refused before the CDR sees it.
    #[error(transparent)]
    Compose(#[from] ComposeError),
    /// The store refused a statement or a sealed value.
    #[error(transparent)]
    Store(#[from] CommitPointError),
    /// A transaction could not begin or commit.
    #[error("a commit point transaction failed")]
    Transaction(#[from] sqlx::Error),
    /// A composition could not be written as canonical JSON or read back.
    #[error("a commit point's composition is no canonical JSON")]
    Json(#[from] serde_json::Error),
    /// A stored commit key does not read.
    #[error("a stored commit key does not read")]
    Key(#[source] KeyError),
    /// A sealed EHR id is no text.
    #[error("a commit point's EHR id is no text")]
    EhrId,
    /// The key query could not be registered on the CDR.
    #[error("the commit key query could not be registered")]
    Register(#[source] CdrError),
}

/// An engine commit to make.
#[derive(Clone, Copy)]
pub struct Intent<'a> {
    /// The work plan execution it belongs to.
    pub execution: Uuid,
    /// The key every entry carries.
    pub key: &'a CommitKey,
    /// What produced the content.
    pub origin: &'a Origin,
    /// The EHR it goes to.
    pub ehr: &'a EhrId,
    /// The template the composition is built through.
    pub template: &'a CommitTemplate,
    /// The content, as a FLAT document of the template.
    pub flat: &'a FlatDocument,
    /// What the commit's audit description names (section 9.5).
    pub audit: &'a EngineAudit,
}

impl std::fmt::Debug for Intent<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Intent")
            .field("execution", &self.execution)
            .field("key", self.key)
            .finish_non_exhaustive()
    }
}

/// Builds the composition of `intent` at `now`, checks it and writes its
/// intent under `subject`, the EHR's key, and returns the point's id.
///
/// # Errors
///
/// Returns [`CommitError::Compose`] for a composition refused before the
/// CDR sees it, with its path, and [`CommitError`] when the intent cannot
/// be written.
pub async fn intend(
    store: &Store,
    subject: &SubjectKey,
    intent: &Intent<'_>,
    now: Timestamp,
) -> Result<Uuid, CommitError> {
    let composition = intent
        .template
        .compose(intent.flat, intent.key, intent.origin, now)?;
    let json = serde_json::to_vec(&composition)?;
    let mut tx = store.pool().begin().await?;
    let id = store::record(
        &mut tx,
        subject,
        &NewPoint {
            execution: intent.execution,
            key: &intent.key.value(),
            ehr_id: intent.ehr.as_str(),
            composition: &json,
            description: Some(&intent.audit.description()),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// What one attempt at a point ended in.
#[derive(Debug)]
pub struct Attempted {
    /// The point.
    pub commit_id: Uuid,
    /// The outcome, or why the attempt failed.
    pub result: Result<Outcome, AttemptError>,
}

/// Makes the attempts of the engine's commit points against the CDR under
/// the service identity.
pub struct Committer<P> {
    store: Store,
    cdr: P,
    kek: Kek,
    registered: AtomicBool,
}

impl<P> std::fmt::Debug for Committer<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Committer").finish_non_exhaustive()
    }
}

impl<P: CdrPort<Error = CdrError> + Sync> Committer<P> {
    /// Takes the store, the CDR adapter acting for the service identity and
    /// the key-encryption key the points' keys are wrapped under.
    #[must_use]
    pub fn new(store: Store, cdr: P, kek: Kek) -> Self {
        Self {
            store,
            cdr,
            kek,
            registered: AtomicBool::new(false),
        }
    }

    /// Attempts every point in `intent` once, oldest first, at most
    /// [`ATTEMPTS_PER_PASS`], each in a transaction of its own, and returns
    /// what each attempt ended in.
    ///
    /// # Errors
    ///
    /// Returns [`CommitError::Register`] when the key query cannot be
    /// registered, and [`CommitError`] when a point cannot be claimed,
    /// opened or recorded; that point's transaction rolls back and it stays
    /// for the next pass.
    pub async fn pass(&self) -> Result<Vec<Attempted>, CommitError> {
        self.register().await?;
        let mut attempted: Vec<Attempted> = Vec::new();
        let mut ids: Vec<Uuid> = Vec::new();
        while attempted.len() < ATTEMPTS_PER_PASS {
            let Some(one) = self.attempt_next(&ids).await? else {
                break;
            };
            ids.push(one.commit_id);
            attempted.push(one);
        }
        Ok(attempted)
    }

    /// Registers the key query once per process.
    async fn register(&self) -> Result<(), CommitError> {
        if self.registered.load(Ordering::Acquire) {
            return Ok(());
        }
        self.cdr
            .register_query(&point::key_query())
            .await
            .map_err(CommitError::Register)?;
        self.registered.store(true, Ordering::Release);
        Ok(())
    }

    /// Claims the next point and attempts it; `None` when none is waiting.
    async fn attempt_next(&self, attempted: &[Uuid]) -> Result<Option<Attempted>, CommitError> {
        let mut tx = self.store.pool().begin().await?;
        let Some(claimed) = store::claim(&mut tx, attempted).await? else {
            return Ok(None);
        };
        let opened = claimed.open(&mut tx, &self.kek).await?;
        let ehr = EhrId::new(
            std::str::from_utf8(&opened.ehr_id).map_err(|_not_text| CommitError::EhrId)?,
        );
        let composition: Composition = serde_json::from_slice(&opened.composition)?;
        let key = claimed.key.clone();
        let result = point::attempt(
            &self.cdr,
            Attempt {
                ehr: &ehr,
                key: &CommitKey::parse(&key).map_err(CommitError::Key)?,
                composition: &composition,
                committer: &service(),
                description: claimed.description.as_deref(),
            },
        )
        .await;
        match &result {
            Ok(outcome) => {
                store::committed(
                    &mut tx,
                    &opened.subject,
                    claimed.commit_id,
                    outcome.version().as_str(),
                )
                .await?;
            }
            Err(error) => store::failed(&mut tx, claimed.commit_id, &failure(error)).await?,
        }
        tx.commit().await?;
        Ok(Some(Attempted {
            commit_id: claimed.commit_id,
            result,
        }))
    }
}

/// Returns what a failed attempt keeps.
fn failure(error: &AttemptError) -> Failure<'_> {
    match error {
        AttemptError::Cdr(cdr) => Failure {
            status: cdr.status().map(|status| status.as_u16()),
            class: cdr.class().map(ferrotask_cdr::error::Refusal::as_str),
            request_id: cdr
                .request_id()
                .map(ferrotask_cdr::error::RequestId::as_str),
        },
        _ => Failure::default(),
    }
}

/// Returns the committer an engine commit's audit names.
fn service() -> PartyProxy {
    PartyProxy::from(PartyIdentified::from(PartyIdentifiedData {
        external_ref: None,
        name: Some(SERVICE_NAME.to_owned()),
        identifiers: None,
    }))
}
