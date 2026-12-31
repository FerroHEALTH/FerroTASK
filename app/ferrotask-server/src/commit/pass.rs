// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A pass of the commit lane (`docs/architecture.md` section 9.4): points
//! claimed by lease in short transactions, up to the committer's bound in
//! flight, each attempted with no transaction open and recorded under its
//! lease. No specification governs this: our own design.

use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{AttemptError, Outcome};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_store::commit::erased::{Reached, journal};
use ferrotask_store::commit::lease::{self, Lease, Standing};
use ferrotask_store::commit::{self, Claimed, CommitPointError, Failure, Next, Opened, State};
use ferrotask_store::halt::in_force;
use http::StatusCode;
use serde_json::value::RawValue;
use uuid::Uuid;

use super::{
    ATTEMPTS_PER_PASS, AttemptRecord, Attempted, CommitError, Committer, Ended, Kept, RESTORED,
    UNAUTHORISED, committed_act,
};

impl<P: CdrPort<Error = CdrError> + Sync> Committer<P> {
    /// Attempts every due point in `intent` or `commit pending` once, at
    /// most [`ATTEMPTS_PER_PASS`], up to the committer's in-flight bound
    /// side by side, and returns what each attempt ended in.
    ///
    /// Whenever fewer points than the bound are in flight, a short
    /// transaction claims more by lease; each attempt calls the CDR with no
    /// transaction open and records its outcome in a transaction of its own
    /// that holds the lease. Each attempt asks the
    /// CDR for the key before it writes, so a point is reconciled before
    /// every new attempt. A failed point waits by the backoff; once its
    /// budget runs out it moves to `commit pending` and is attempted again
    /// after the backoff's cap, never dropped (`docs/architecture.md`
    /// section 25.8).
    ///
    /// # Errors
    ///
    /// Returns [`CommitError`] when the points cannot be claimed or
    /// opened, or an outcome cannot be recorded; the points it did not
    /// record stay for a later pass once their lease ends.
    pub async fn pass(&self) -> Result<Vec<Attempted>, CommitError> {
        let mut attempted: Vec<Attempted> = Vec::new();
        let mut ids: Vec<Uuid> = Vec::new();
        let mut running: Vec<Pin<Box<dyn Future<Output = Step> + Send + '_>>> = Vec::new();
        let (mut attempting, mut claiming, mut exhausted) = (0_usize, false, false);
        let mut failed = None;
        loop {
            let room = self
                .in_flight
                .saturating_sub(attempting)
                .min(ATTEMPTS_PER_PASS.saturating_sub(attempted.len() + attempting));
            if !claiming && !exhausted && failed.is_none() && room > 0 {
                claiming = true;
                let seen = ids.clone();
                running.push(Box::pin(async move {
                    Step::Claimed(room, self.claim(&seen, room).await)
                }));
            }
            let Some(step) = next(&mut running).await else {
                break;
            };
            match step {
                Step::Claimed(
                    room,
                    Ok(Batch {
                        ready,
                        taken,
                        until,
                    }),
                ) => {
                    claiming = false;
                    exhausted |= taken.len() < room;
                    ids.extend(taken);
                    for point in ready {
                        attempting += 1;
                        running.push(Box::pin(async move {
                            let lease = Lease {
                                claimant: &self.claimant,
                                until,
                            };
                            Step::Attempted(self.attempt(point, lease).await)
                        }));
                    }
                }
                Step::Claimed(_, Err(error)) => {
                    claiming = false;
                    failed.get_or_insert(error);
                }
                Step::Attempted(Ok(one)) => {
                    attempting -= 1;
                    attempted.push(one);
                }
                Step::Attempted(Err(error)) => {
                    attempting -= 1;
                    failed.get_or_insert(error);
                }
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(attempted),
        }
    }

    /// Claims up to `limit` points not in `attempted` by lease in one short
    /// transaction, opens each and reads whether a halt holds it and
    /// whether its write is authorised, and commits. A point that does not
    /// open is set aside in that transaction with its reason and never
    /// holds back the others.
    async fn claim(&self, attempted: &[Uuid], limit: usize) -> Result<Batch, CommitError> {
        let mut tx = self.store.pool().begin().await?;
        let halts = in_force(&mut tx).await?;
        let (points, until) = lease::claim(
            &mut tx,
            (&self.claimant, self.lease),
            limit,
            attempted,
            &halts,
        )
        .await?;
        let taken = points.iter().map(|point| point.commit_id).collect();
        let mut ready = Vec::with_capacity(points.len());
        for claimed in points {
            let read = match self.read(&mut tx, &claimed).await {
                Ok(read) => read,
                Err(error) => {
                    self.set_aside(&mut tx, &claimed, error).await?;
                    continue;
                }
            };
            let Read {
                opened,
                ehr,
                key,
                composition,
            } = read;
            let authorised = match claimed.decision {
                Some(_) => {
                    self.authorised(&mut tx, &claimed.artefact_hash, key.path())
                        .await?
                }
                None => true,
            };
            ready.push(Ready {
                halted: halts.halts(&claimed.artefact_hash),
                authorised,
                claimed,
                opened,
                ehr,
                key,
                composition,
            });
        }
        tx.commit().await?;
        Ok(Batch {
            ready,
            taken,
            until,
        })
    }

    /// Opens the claimed point and reads what its attempt needs.
    async fn read(
        &self,
        tx: &mut sqlx::PgConnection,
        claimed: &Claimed,
    ) -> Result<Read, CommitError> {
        let opened = claimed.open(tx, &self.kek).await?;
        let ehr = EhrId::new(
            std::str::from_utf8(&opened.ehr_id).map_err(|_not_text| CommitError::EhrId)?,
        );
        let key = CommitKey::parse(&claimed.key).map_err(CommitError::Key)?;
        // NOTE: no specification governs this: our own design (#891); the stored canonical JSON is the body.
        let composition = serde_json::from_slice(&opened.composition)?;
        Ok(Read {
            opened,
            ehr,
            key,
            composition,
        })
    }

    /// Sets the claimed point `commit_id` aside inside `tx` when `error` says
    /// that this point alone does not open, and returns any other error.
    ///
    /// A point whose key is destroyed, or whose values do not open under a
    /// key that is there, is held and stays held until an operator decides:
    /// the second belongs to a living patient. One whose key is wrapped under
    /// another key-encryption key waits in `commit pending`, and so does one
    /// whose key does not unwrap when the key-encryption
    /// key opens another subject's; when it opens none, that key is wrong,
    /// and the claim fails with nothing set aside. The operator's list of
    /// waiting points names each with its class (`docs/architecture.md` sections 8.5 and 25.8).
    async fn set_aside(
        &self,
        tx: &mut sqlx::PgConnection,
        claimed: &Claimed,
        error: CommitError,
    ) -> Result<(), CommitError> {
        let (class, held) = match error {
            CommitError::Store(CommitPointError::OtherKek(_)) => (OTHER_KEK, false),
            CommitError::Store(unopened @ CommitPointError::KeyUnopened { .. }) => {
                if !claimed.kek_opens_another(tx, &self.kek).await? {
                    return Err(CommitError::WrongKek(unopened));
                }
                (KEY_UNOPENED, false)
            }
            CommitError::Store(CommitPointError::KeyUnavailable(_)) => (KEY_DESTROYED, true),
            CommitError::Store(CommitPointError::Seal(_))
            | CommitError::EhrId
            | CommitError::Key(_)
            | CommitError::Json(_) => (UNREADABLE, true),
            other => return Err(other),
        };
        let commit_id = claimed.commit_id;
        tracing::error!(%commit_id, execution = ?claimed.execution, decision = ?claimed.decision, class, "a commit point does not open and is set aside; the other points go on");
        let failure = Failure {
            class: Some(class),
            ..Failure::default()
        };
        if held {
            commit::hold(tx, commit_id, &failure).await?;
        } else {
            commit::failed(tx, commit_id, &failure, Next::Pending(self.backoff.cap())).await?;
        }
        Ok(())
    }

    /// Says that the commit of the point `commit_id`, whose subject was erased
    /// while it was in flight, ended in `result`: in the log, and in the
    /// journal when the composition reached the CDR or may have. Nothing but
    /// the point's id is named.
    async fn erased_in_flight(&self, commit_id: Uuid, result: &Result<Ended, AttemptError>) {
        let reached = match result {
            Ok(Ended::Commit(_)) => Some(Reached::Yes),
            Ok(Ended::Held) => None,
            Err(AttemptError::Cdr(refused))
                if refused.status().is_some_and(|status| {
                    status.is_client_error()
                        && status != StatusCode::REQUEST_TIMEOUT
                        && status != StatusCode::CONFLICT
                }) =>
            {
                None
            }
            Err(_) => Some(Reached::Unknown),
        };
        tracing::warn!(
            %commit_id,
            reached_cdr = reached.map_or("no", Reached::as_str),
            "a commit point was erased while its commit was in flight; nothing of it is recorded or written again"
        );
        let (Some(reached), Some(lane)) = (reached, &self.journal) else {
            return;
        };
        match journal(
            self.store.pool(),
            lane.signer(),
            lane.view(),
            commit_id,
            reached,
        )
        .await
        {
            Ok(_) => lane.committed(),
            Err(error) => {
                tracing::error!(%commit_id, error = %error, "the journal does not hold the commit that ended after the erasure; this log line is its only record");
            }
        }
    }

    /// Attempts the claimed point `ready` against the CDR with no
    /// transaction open, then records what it ended in under `lease`.
    ///
    /// A point whose artefact a halt holds is only reconciled by key: a
    /// composition the CDR holds is recorded as committed, and otherwise the
    /// point moves to `held`. Nothing is written while the halt holds. So is
    /// a point of an execution older than a restore, until an operator
    /// releases it (`docs/architecture.md` section 9.4). A
    /// point whose lease ended before the record is left to the replica
    /// that claimed it again, which reconciles it by key; one whose subject was
    /// erased meanwhile is recorded nowhere and never written again.
    async fn attempt(&self, ready: Ready, lease: Lease<'_>) -> Result<Attempted, CommitError> {
        let (result, kept) = self.ended(&ready).await;
        let Ready {
            claimed, opened, ..
        } = ready;
        let made = u32::try_from(claimed.attempts)
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let mut tx = self.store.pool().begin().await?;
        let standing = lease::leased(&mut tx, claimed.commit_id, lease).await?;
        if standing != Standing::Leased {
            tx.rollback().await?;
            if standing == Standing::Erased {
                self.erased_in_flight(claimed.commit_id, &result).await;
            } else {
                tracing::warn!(commit_id = %claimed.commit_id, "a commit point's lease ended before its outcome was recorded; the next claim reconciles it");
            }
            return Ok(Attempted {
                commit_id: claimed.commit_id,
                result,
            });
        }
        let record = AttemptRecord {
            attempt: made,
            outcome: match &result {
                Ok(Ended::Commit(Outcome::Adopted(_))) => "adopted",
                Ok(Ended::Commit(Outcome::Committed { .. })) => "committed",
                Ok(Ended::Held) => "held",
                Err(_) => "failed",
            },
            status: kept.status,
            class: kept.class,
            request_id: kept.request_id.as_deref(),
        };
        commit::record_attempt(
            &mut tx,
            &opened.subject,
            &claimed,
            &serde_json::to_vec(&record)?,
        )
        .await?;
        match &result {
            Ok(Ended::Commit(outcome)) => {
                commit::committed(
                    &mut tx,
                    &opened.subject,
                    claimed.commit_id,
                    outcome.version().as_str(),
                )
                .await?;
                if let (Some(uid), Some(act)) = (claimed.decision, opened.act.as_deref()) {
                    // NOTE: CDS 3.0.0 draft master10, UNATTENDED_ACT_RECORD: a commit names the version it committed.
                    let (act_uid, body) = committed_act(act, outcome.version().as_str())?;
                    ferrotask_store::decision::append_act(
                        &mut tx,
                        (uid, act_uid),
                        &body,
                        &self.kek,
                    )
                    .await?;
                }
            }
            Ok(Ended::Held) => commit::hold(&mut tx, claimed.commit_id, &kept.as_failure()).await?,
            Err(_) => {
                let next = if claimed.state == State::CommitPending || self.backoff.exhausted(made)
                {
                    Next::Pending(self.backoff.cap())
                } else {
                    Next::Retry(self.backoff.delay(made, (self.draw)()))
                };
                commit::failed(&mut tx, claimed.commit_id, &kept.as_failure(), next).await?;
            }
        }
        tx.commit().await?;
        Ok(Attempted {
            commit_id: claimed.commit_id,
            result,
        })
    }

    /// Asks the CDR for the point `ready`, writes it where nothing holds it
    /// back, and returns what that ended in with what an operator is shown.
    async fn ended(&self, ready: &Ready) -> (Result<Ended, AttemptError>, Kept) {
        let Ready {
            claimed,
            opened: _,
            ehr,
            key,
            composition,
            halted,
            authorised,
        } = ready;
        if *halted {
            let (result, mut kept) = self.reconcile(ehr, key).await;
            if claimed.restored && matches!(result, Ok(Ended::Held)) && kept.class.is_none() {
                kept.class = Some(RESTORED);
            }
            (result, kept)
        } else if !*authorised {
            let (result, mut kept) = self.reconcile(ehr, key).await;
            if matches!(result, Ok(Ended::Held)) {
                kept.class = Some(UNAUTHORISED);
            }
            (result, kept)
        } else if claimed.restored {
            let result = self.ask(ehr, key).await;
            let kept = match &result {
                Ok(Ended::Held) => Kept {
                    class: Some(RESTORED),
                    ..Kept::default()
                },
                Ok(Ended::Commit(_)) => Kept::default(),
                Err(error) => Kept::of(error),
            };
            (result, kept)
        } else {
            let result = self
                .write(
                    ehr,
                    key,
                    composition.clone(),
                    claimed.description.as_deref(),
                )
                .await;
            let kept = result.as_ref().err().map_or_default(Kept::of);
            (result.map(Ended::Commit), kept)
        }
    }
}

/// The refusal class of a point whose subject key an erasure destroyed.
const KEY_DESTROYED: &str = "key_destroyed";

/// The refusal class of a point whose values do not open under a key that is
/// there: a living patient's.
const UNREADABLE: &str = "unreadable";

/// The refusal class of a point whose subject key is wrapped under another
/// key-encryption key than the configured one.
const OTHER_KEK: &str = "other_key_encryption_key";

/// The refusal class of a point whose subject key does not unwrap.
const KEY_UNOPENED: &str = "subject_key_unopened";

/// What one claim took: the points to attempt, the id of every point it
/// took, those set aside included, and the instant the lease ends.
struct Batch {
    ready: Vec<Ready>,
    taken: Vec<Uuid>,
    until: i64,
}

/// A claimed point's values, opened and read.
struct Read {
    opened: Opened,
    ehr: EhrId,
    key: CommitKey,
    composition: Box<RawValue>,
}

/// A point claimed by lease, opened, with what its attempt needs.
struct Ready {
    claimed: Claimed,
    opened: Opened,
    ehr: EhrId,
    key: CommitKey,
    composition: Box<RawValue>,
    halted: bool,
    authorised: bool,
}

/// One step of a pass: a claim of up to its room, or an attempt.
enum Step {
    Claimed(usize, Result<Batch, CommitError>),
    Attempted(Result<Attempted, CommitError>),
}

/// Polls `running` side by side on the caller's task until one ends,
/// removes it and returns its output; `None` once none runs.
async fn next<T>(running: &mut Vec<Pin<Box<dyn Future<Output = T> + Send + '_>>>) -> Option<T> {
    if running.is_empty() {
        return None;
    }
    std::future::poll_fn(|cx| {
        for index in 0..running.len() {
            if let Some(future) = running.get_mut(index)
                && let Poll::Ready(output) = future.as_mut().poll(cx)
            {
                drop(running.swap_remove(index));
                return Poll::Ready(Some(output));
            }
        }
        Poll::Pending
    })
    .await
}
