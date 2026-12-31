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
use ferrotask_store::commit::lease::{self, Lease};
use ferrotask_store::commit::{self, Claimed, Next, Opened, State};
use ferrotask_store::halt::in_force;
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
                Step::Claimed(room, Ok((ready, until))) => {
                    claiming = false;
                    exhausted |= ready.len() < room;
                    ids.extend(ready.iter().map(|point| point.claimed.commit_id));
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
    /// whether its write is authorised, and commits; returns the points and
    /// the instant their lease ends.
    async fn claim(
        &self,
        attempted: &[Uuid],
        limit: usize,
    ) -> Result<(Vec<Ready>, i64), CommitError> {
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
        let mut ready = Vec::with_capacity(points.len());
        for claimed in points {
            let opened = claimed.open(&mut tx, &self.kek).await?;
            let ehr = EhrId::new(
                std::str::from_utf8(&opened.ehr_id).map_err(|_not_text| CommitError::EhrId)?,
            );
            let key = CommitKey::parse(&claimed.key).map_err(CommitError::Key)?;
            let authorised = match claimed.decision {
                Some(_) => {
                    self.authorised(&mut tx, &claimed.artefact_hash, key.path())
                        .await?
                }
                None => true,
            };
            let restored = lease::restored(&mut tx, claimed.commit_id).await?;
            ready.push(Ready {
                halted: halts.halts(&claimed.artefact_hash),
                authorised,
                restored,
                claimed,
                opened,
                ehr,
                key,
            });
        }
        tx.commit().await?;
        Ok((ready, until))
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
    /// that claimed it again, which reconciles it by key.
    async fn attempt(&self, ready: Ready, lease: Lease<'_>) -> Result<Attempted, CommitError> {
        let (result, kept) = self.ended(&ready).await?;
        let Ready {
            claimed, opened, ..
        } = ready;
        let made = u32::try_from(claimed.attempts)
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let mut tx = self.store.pool().begin().await?;
        if !lease::leased(&mut tx, claimed.commit_id, lease).await? {
            tracing::warn!(commit_id = %claimed.commit_id, "a commit point's lease ended before its outcome was recorded; the next claim reconciles it");
            tx.rollback().await?;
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
    async fn ended(
        &self,
        ready: &Ready,
    ) -> Result<(Result<Ended, AttemptError>, Kept), CommitError> {
        let Ready {
            claimed,
            opened,
            ehr,
            key,
            halted,
            authorised,
            restored,
        } = ready;
        let ended = if *halted {
            let (result, mut kept) = self.reconcile(ehr, key).await;
            if *restored && matches!(result, Ok(Ended::Held)) && kept.class.is_none() {
                kept.class = Some(RESTORED);
            }
            (result, kept)
        } else if !*authorised {
            let (result, mut kept) = self.reconcile(ehr, key).await;
            if matches!(result, Ok(Ended::Held)) {
                kept.class = Some(UNAUTHORISED);
            }
            (result, kept)
        } else if *restored {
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
            // NOTE: no specification governs this: our own design (#891); the stored canonical JSON is the body.
            let composition: Box<RawValue> = serde_json::from_slice(&opened.composition)?;
            let result = self
                .write(ehr, key, composition, claimed.description.as_deref())
                .await;
            let kept = result.as_ref().err().map_or_default(Kept::of);
            (result.map(Ended::Commit), kept)
        };
        Ok(ended)
    }
}

/// A point claimed by lease, opened, with what its attempt needs.
struct Ready {
    claimed: Claimed,
    opened: Opened,
    ehr: EhrId,
    key: CommitKey,
    halted: bool,
    authorised: bool,
    /// Whether the CDR's silence on the key proves nothing, since the
    /// execution is older than a restore ([`lease::restored`]).
    restored: bool,
}

/// One step of a pass: a claim of up to its room, or an attempt.
enum Step {
    Claimed(usize, Result<(Vec<Ready>, i64), CommitError>),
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
