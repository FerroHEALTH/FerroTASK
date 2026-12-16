// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A tick's steps: the due timers fired in batches, the expiries applied,
//! and the fetches and the A2B check it runs between them.

use super::{
    BATCH, EffectError, Expiries, ExpiryError, FETCHES_PER_TICK, FIRINGS_PER_TICK,
    PARALLEL_BATCHES, Scheduler, answers, fire_one,
};
use ferrotask_store::moves::{self};
use ferrotask_store::timer::{ClaimInstant, DueTimer, FireError};
use std::sync::Arc;
use tokio::sync::watch;
use uuid::Uuid;

impl Scheduler {
    /// Makes the CDR calls the effects wait for, once the batch that needed
    /// them has committed; `false` when the tick has fetched
    /// [`FETCHES_PER_TICK`] times.
    pub(super) async fn fetched(&self, fetches: &mut usize) -> bool {
        if *fetches >= FETCHES_PER_TICK {
            return false;
        }
        *fetches += 1;
        self.effect.fetch().await;
        true
    }

    /// The timer step of [`Self::tick`]: up to [`PARALLEL_BATCHES`] batches
    /// side by side, each its own transaction and count of missed CDR
    /// answers, round after round. Returns the timers fired, why it stopped
    /// early, and whether it ran out of due timers.
    pub(super) async fn fire(
        &self,
        at: ClaimInstant,
        stop: &watch::Receiver<bool>,
        (fetches, batches): (&mut usize, &mut usize),
    ) -> (Vec<DueTimer>, Option<FireError<EffectError>>, bool) {
        let mut fired = Vec::new();
        while fired.len() < FIRINGS_PER_TICK && !*stop.borrow() {
            let mut room = FIRINGS_PER_TICK - fired.len();
            let mut round = tokio::task::JoinSet::new();
            while room > 0 && round.len() < PARALLEL_BATCHES {
                let limit = BATCH.min(room);
                room -= limit;
                let (pool, claimant, effect) = (
                    self.store.pool().clone(),
                    self.claimant.clone(),
                    Arc::clone(&self.effect),
                );
                round.spawn(async move {
                    let batch =
                        answers::counting(fire_one(pool, claimant, effect, at, limit)).await;
                    (limit, batch)
                });
            }
            let mut drained = true;
            let mut deferred = false;
            let mut stopped = None;
            while let Some(joined) = round.join_next().await {
                match joined {
                    Ok((limit, Ok(batch))) => {
                        if !batch.fired.is_empty() || !batch.deferred.is_empty() {
                            *batches += 1;
                        }
                        drained &= batch.fired.len() + batch.deferred.len() < limit;
                        deferred |= !batch.deferred.is_empty();
                        fired.extend(batch.fired);
                        if let Some(error) = batch.stopped {
                            tracing::warn!(error = %error, "a timer did not fire; it stays for the next tick");
                            stopped = Some(error);
                        }
                    }
                    Ok((_, Err(error))) => {
                        tracing::warn!(error = %error, "a timer batch did not commit; its timers stay for the next tick");
                        stopped = Some(error);
                    }
                    Err(error) => {
                        tracing::warn!(error = %error, "a timer batch did not finish; its timers stay for the next tick");
                        drained = false;
                    }
                }
            }
            fired.sort_by_key(|timer| (timer.due_at, timer.id));
            if stopped.is_some() {
                return (fired, stopped, false);
            }
            if deferred {
                if self.fetched(fetches).await {
                    continue;
                }
                return (fired, None, false);
            }
            if drained {
                return (fired, None, true);
            }
        }
        (fired, None, false)
    }

    /// The hold step of [`Self::tick`]: ends the holds due at `at` by
    /// expiry, a batch of up to [`BATCH`] per transaction with each under a
    /// savepoint of its own, until none is due, [`FIRINGS_PER_TICK`] have
    /// ended, one fails or `stop` is set. The halts and safe mode hold a
    /// hold as they hold a timer (`moves::due_holds`), and its lock keeps a
    /// second replica off it. Returns the holds ended, why it stopped early
    /// and whether it ran out of due holds.
    pub(super) async fn expire(
        &self,
        at: ClaimInstant,
        stop: &watch::Receiver<bool>,
        fetches: &mut usize,
    ) -> (Vec<String>, Option<ExpiryError>, bool) {
        let mut expired = Vec::new();
        while expired.len() < FIRINGS_PER_TICK && !*stop.borrow() {
            let limit = BATCH.min(FIRINGS_PER_TICK - expired.len());
            let ended = match answers::counting(self.expire_batch(at, limit)).await {
                Ok(ended) => ended,
                Err((ended, error)) => {
                    tracing::warn!(error = %error, "a hold did not expire; it stays for the next tick");
                    expired.extend(ended);
                    return (expired, Some(error), false);
                }
            };
            let drained = ended.ended.len() + ended.deferred < limit;
            expired.extend(ended.ended);
            if let Some(error) = ended.stopped {
                tracing::warn!(error = %error, "a hold did not expire; it stays for the next tick");
                return (expired, Some(error), false);
            }
            if ended.deferred > 0 {
                if self.fetched(fetches).await {
                    continue;
                }
                return (expired, None, false);
            }
            if drained {
                return (expired, None, true);
            }
        }
        (expired, None, false)
    }

    /// One transaction of [`Self::expire`]: the holds it ended, and the
    /// failure that ended it early.
    async fn expire_batch(
        &self,
        at: ClaimInstant,
        limit: usize,
    ) -> Result<Expiries, (Vec<String>, ExpiryError)> {
        let fail = |error| (Vec::new(), ExpiryError::Store(error));
        let mut tx = self.store.pool().begin().await.map_err(fail)?;
        let due = moves::due_holds(&mut tx, at, i64::try_from(limit).unwrap_or(i64::MAX))
            .await
            .map_err(|error| (Vec::new(), ExpiryError::Due(error)))?;
        let batch: Vec<Uuid> = due.iter().map(|hold| hold.execution_id).collect();
        let mut done = Expiries {
            ended: Vec::with_capacity(due.len()),
            deferred: 0,
            stopped: None,
        };
        for hold in &due {
            let mut savepoint = sqlx::Acquire::begin(&mut *tx).await.map_err(fail)?;
            let missed = answers::missed();
            let ended = self.effect.expire(&mut savepoint, hold, &batch, at).await;
            if answers::missed() > missed {
                savepoint.rollback().await.map_err(fail)?;
                done.deferred += 1;
                continue;
            }
            match ended {
                Ok(()) => {
                    savepoint.commit().await.map_err(fail)?;
                    done.ended.push(hold.record.uid.value().to_owned());
                }
                Err(error) => {
                    savepoint.rollback().await.map_err(fail)?;
                    done.stopped = Some(ExpiryError::Effect(error));
                    break;
                }
            }
        }
        tx.commit().await.map_err(fail)?;
        Ok(done)
    }

    /// The steps of a tick at `now` that read the database clock: the
    /// re-reads of the watched variables a change made due, then the
    /// re-evaluation of the marked modules. Returns whether either took a
    /// full batch, so the next tick follows at once.
    pub(super) async fn a2b(&self, now: &jiff::ZonedDateTime) -> bool {
        let mut more = false;
        if let Some(rereader) = &self.rereader {
            match Box::pin(rereader.drain(now)).await {
                Ok(drained) => more |= drained.full,
                Err(error) => {
                    tracing::warn!(error = %error, "the re-reads failed; they stay for the next tick");
                }
            }
        }
        if let Some(reevaluator) = &self.reevaluator {
            match reevaluator.drain(now).await {
                Ok(drained) => more |= drained.full,
                Err(error) => {
                    tracing::warn!(error = %error, "the A2b re-evaluation failed; its marks stay for the next tick");
                }
            }
        }
        more
    }
}
