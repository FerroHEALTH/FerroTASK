// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Durable timers and subscriptions that take effect exactly once
//! (`docs/architecture.md` sections 7.5, 8.3, 25.3 and 25.4).
//!
//! A timer's due instant is computed once, when it is armed in a live scope
//! ([`arm`]), and stored with the local rule a clock time came from. Each
//! scheduler loop claims the earliest due timer with
//! `SELECT ... FOR UPDATE SKIP LOCKED` ([`claim_due`]), so replicas sharing
//! the store never claim one timer twice; the caller writes the timer's
//! effect, and [`mark_fired`] its firing record, in the claim's transaction,
//! which the schema checks at commit. [`fire_batch`] claims a batch in one
//! statement and fires it in one transaction, so a burst of due timers
//! fires at the rate of its effects rather than of its commits. A replica that dies mid-transaction
//! leaves the timer unclaimed for the next loop, and overdue timers come in
//! due order. In production a timer is due by PostgreSQL's
//! `clock_timestamp()` in the claiming statement ([`ClaimInstant::Database`]),
//! so replica skew cannot fire a timer early or twice; a test passes the
//! instant it drives. A disarmed timer is never claimed (`scope::leave`). No
//! specification governs this: our own design.

use jiff::Timestamp;
use jiff::civil::DateTime;
use serde_json::value::RawValue;
use sqlx::{AssertSqlSafe, PgConnection, PgPool};
use uuid::Uuid;

use crate::clock::NOW_MICROS;
use crate::halt::{self, HaltError};
use crate::scope::{ScopeId, SubscriptionId, TimerId, is_left_scope_refusal};
use crate::unit::Kept;

/// The local rule a clock-time timer came from (section 25.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRule {
    /// The IANA time zone the rule was read in, stored with the timer so a
    /// later zone change applies to new timers only.
    pub zone: String,
    /// The local time.
    pub local_time: DateTime,
    /// The recurrence, an ISO 8601 duration, when the local time repeats.
    pub recurrence: Option<String>,
}

/// A timer to arm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTimer<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The live scope the timer is armed in (section 7.5).
    pub scope: ScopeId,
    /// The kind of timer, as the engine names it.
    pub kind: &'a str,
    /// The due instant, computed once.
    pub due_at: Timestamp,
    /// The local rule of a clock time.
    pub rule: Option<LocalRule>,
    /// The key that makes arming the same timer twice arm it once.
    pub idempotency_key: &'a str,
}

/// When the claiming statement takes a timer to be due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimInstant {
    /// Due by PostgreSQL's `clock_timestamp()` in the claiming statement,
    /// the one clock every replica shares (section 25.4).
    Database,
    /// Due by the instant a test drives.
    At(Timestamp),
}

impl ClaimInstant {
    pub(crate) fn micros(self) -> Option<i64> {
        match self {
            Self::Database => None,
            Self::At(instant) => Some(instant.as_microsecond()),
        }
    }
}

/// A timer a scheduler claimed, to fire in the claim's transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueTimer {
    /// The timer's id.
    pub id: TimerId,
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The scope it is armed in.
    pub scope: ScopeId,
    /// The kind.
    pub kind: String,
    /// The original due instant, which the history records.
    pub due_at: Timestamp,
    /// The local rule of a clock time.
    pub rule: Option<LocalRule>,
    /// The idempotency key.
    pub idempotency_key: String,
}

/// A subscription to arm.
#[derive(Debug, Clone)]
pub struct NewSubscription<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The live scope the subscription is armed in (section 7.5).
    pub scope: ScopeId,
    /// The expressions each change re-evaluates, as JSON.
    pub expressions: &'a RawValue,
}

/// A timer or subscription operation that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TimerError {
    /// The scope is left, or a transaction leaving it committed first.
    #[error("the scope is left")]
    ScopeLeft,
    /// A timer of the same idempotency key with another due instant, kind,
    /// scope or rule is armed already.
    #[error("another timer holds the idempotency key")]
    KeyTaken,
    /// The timer is not claimed by this transaction, or has fired.
    #[error("the timer is not claimed or has fired")]
    NotClaimed,
    /// The halts in force could not be read.
    #[error("the halts in force could not be read")]
    Halts(#[source] HaltError),
    /// A stored instant or local time is out of range.
    #[error("a stored instant is out of range")]
    Instant(#[source] jiff::Error),
    /// A statement failed.
    #[error("a timer statement failed")]
    Store(#[source] sqlx::Error),
}

/// The channel the store notifies when what the scheduler may do next
/// changes.
///
/// A statement that arms or moves a timer or a hold, adds a mark to drain,
/// changes an execution's status, a halt or safe mode notifies it once per
/// transaction (migration `0009_wake`).
pub const DUE_CHANNEL: &str = "ferrotask_due";

/// What the scheduler may do next, read in one statement by [`next`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    /// The earliest instant a timer of an execution that is not suspended,
    /// or an open hold, falls due; `None` when none is armed.
    pub due: Option<Timestamp>,
    /// The earliest instant a live watch's newest entry passes its
    /// currency; `None` when no watch has one.
    pub stale: Option<Timestamp>,
    /// Whether an erased member waits to be settled.
    pub erased: bool,
    /// Whether a module is marked for re-evaluation.
    pub reevaluation: bool,
    /// Whether a change marked a watch for a re-read.
    pub reread: bool,
    /// The database clock when it was read.
    pub now: Timestamp,
}

/// Reads what the scheduler may do next, in one statement.
///
/// # Errors
///
/// Returns [`TimerError::Store`] when the read fails and
/// [`TimerError::Instant`] for an instant out of range.
pub async fn next(pool: &PgPool) -> Result<Next, TimerError> {
    type Row = (Option<i64>, Option<i64>, bool, bool, bool, i64);
    let (due, stale, erased, reevaluation, reread, now): Row =
        sqlx::query_as(AssertSqlSafe(format!(
            "SELECT (extract(epoch FROM least( \
           (SELECT t.due_at FROM timer t \
            WHERE t.fired_at IS NULL AND t.claimed_at IS NULL AND t.disarmed_at IS NULL \
              AND NOT EXISTS (SELECT 1 FROM work_plan_execution p \
                WHERE p.execution_id = t.execution_id AND p.status = 'suspended') \
            ORDER BY t.due_at, t.timer_id LIMIT 1), \
           (SELECT min(hold_until) FROM hold WHERE hold_state = 'open' AND hold_until IS NOT NULL) \
         )) * 1000000)::bigint, \
         (extract(epoch FROM (SELECT min(stale_at) FROM watch \
           WHERE disarmed_at IS NULL AND stale_at IS NOT NULL)) * 1000000)::bigint, \
         EXISTS (SELECT 1 FROM erased_member), \
         EXISTS (SELECT 1 FROM reevaluation), \
         EXISTS (SELECT 1 FROM watch_reread), \
         {NOW_MICROS}"
        )))
        .fetch_one(pool)
        .await
        .map_err(TimerError::Store)?;
    let instant = |micros| Timestamp::from_microsecond(micros).map_err(TimerError::Instant);
    Ok(Next {
        due: due.map(instant).transpose()?,
        stale: stale.map(instant).transpose()?,
        erased,
        reevaluation,
        reread,
        now: instant(now)?,
    })
}

/// Arms `timer` in `tx`, and returns its id. Arming a timer whose
/// idempotency key, execution, scope, kind, due instant and rule equal an
/// armed one returns that timer, so a retried arm arms once.
///
/// # Errors
///
/// Returns [`TimerError::ScopeLeft`] when the scope is left,
/// [`TimerError::KeyTaken`] when the key names a different timer, and
/// [`TimerError::Store`] when a statement fails or the scope belongs to
/// another execution.
pub async fn arm(tx: &mut PgConnection, timer: &NewTimer<'_>) -> Result<TimerId, TimerError> {
    let (zone, local_time, recurrence) = match &timer.rule {
        Some(rule) => (
            Some(rule.zone.as_str()),
            Some(rule.local_time.to_string()),
            rule.recurrence.as_deref(),
        ),
        None => (None, None, None),
    };
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, zone, local_time, recurrence, idempotency_key) \
         VALUES (gen_random_uuid(), $1, $2, $3, timestamptz 'epoch' + $4 * interval '1 microsecond', $5, $6::timestamp, $7, $8) \
         ON CONFLICT (idempotency_key) WHERE disarmed_at IS NULL DO NOTHING RETURNING timer_id",
    )
    .bind(timer.execution_id)
    .bind(timer.scope.0)
    .bind(timer.kind)
    .bind(timer.due_at.as_microsecond())
    .bind(zone)
    .bind(local_time.as_deref())
    .bind(recurrence)
    .bind(timer.idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| {
        if is_left_scope_refusal(&error, "timer_in_live_scope") {
            TimerError::ScopeLeft
        } else {
            TimerError::Store(error)
        }
    })?;
    if let Some(id) = inserted {
        return Ok(TimerId(id));
    }
    let same: Option<Uuid> = sqlx::query_scalar(
        "SELECT timer_id FROM timer WHERE idempotency_key = $1 AND disarmed_at IS NULL \
         AND execution_id = $2 AND scope_id = $3 \
         AND kind = $4 AND due_at = timestamptz 'epoch' + $5 * interval '1 microsecond' \
         AND zone IS NOT DISTINCT FROM $6 AND local_time IS NOT DISTINCT FROM $7::timestamp \
         AND recurrence IS NOT DISTINCT FROM $8",
    )
    .bind(timer.idempotency_key)
    .bind(timer.execution_id)
    .bind(timer.scope.0)
    .bind(timer.kind)
    .bind(timer.due_at.as_microsecond())
    .bind(zone)
    .bind(local_time.as_deref())
    .bind(recurrence)
    .fetch_optional(&mut *tx)
    .await
    .map_err(TimerError::Store)?;
    same.map(TimerId).ok_or(TimerError::KeyTaken)
}

/// Disarms every timer of `execution_id` that has neither fired nor been
/// claimed, then arms `armed` in their place, in `tx`, and returns the new
/// timers' ids in the order given.
///
/// A recovery that recomputes an execution's due instants (section 8.5,
/// restore) calls it with the set it recomputed: each idempotency key a
/// disarmed timer held is free again, so the recomputed timer of the same
/// key arms anew. A claimed timer stays: its claim fires it.
///
/// # Errors
///
/// Returns [`TimerError::ScopeLeft`] for a timer whose scope is left,
/// [`TimerError::KeyTaken`] for a key that a fired or claimed timer of
/// another due instant holds, and [`TimerError::Store`] when a statement
/// fails.
pub async fn rearm(
    tx: &mut PgConnection,
    execution_id: Uuid,
    armed: &[NewTimer<'_>],
) -> Result<Vec<TimerId>, TimerError> {
    sqlx::query(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE execution_id = $1 AND fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL",
    )
    .bind(execution_id)
    .execute(&mut *tx)
    .await
    .map_err(TimerError::Store)?;
    let mut ids = Vec::with_capacity(armed.len());
    for timer in armed {
        ids.push(arm(tx, timer).await?);
    }
    Ok(ids)
}

/// Claims the earliest due timer that no other transaction holds, for
/// `claimant`, in `tx`, or returns `None` when no timer is due.
///
/// A timer is held, and not claimed, while the store is in safe mode
/// (section 25.1) and while the global halt or a halt of its execution's
/// artefact is set (section 25.10), as `halt::in_force` reads them in the
/// claim's transaction. The caller writes the timer's effect and calls [`mark_fired`] before
/// committing `tx`; the schema refuses a commit that leaves a claimed timer
/// unfired. Ties in the due instant fall to the timer id.
///
/// # Errors
///
/// Returns [`TimerError::Store`] when a statement fails,
/// [`TimerError::Halts`] when the halts cannot be read, and
/// [`TimerError::Instant`] for a stored instant out of range.
pub async fn claim_due(
    tx: &mut PgConnection,
    claimant: &str,
    at: ClaimInstant,
) -> Result<Option<DueTimer>, TimerError> {
    let Some(halted) = halted(tx).await? else {
        return Ok(None);
    };
    Ok(claim_up_to(tx, claimant, at, &halted, 1).await?.pop())
}

/// The artefacts whose timers are held, or `None` while every timer is
/// held (safe mode or the global halt), as `halt::in_force` reads them in
/// `tx`.
async fn halted(tx: &mut PgConnection) -> Result<Option<Vec<Vec<u8>>>, TimerError> {
    let halts = halt::in_force(&mut *tx).await.map_err(TimerError::Halts)?;
    if halts.all() {
        return Ok(None);
    }
    Ok(Some(
        halts.artefacts.iter().map(|hash| hash.to_vec()).collect(),
    ))
}

/// Claims up to `limit` of the earliest due timers no other transaction
/// holds and no halt in `halted` holds, for `claimant`, in `tx`, in one
/// statement, and returns them in due order. A timer of a suspended
/// execution stays due until it resumes (PROC 2.0.0 draft, "Aggregate
/// state", Suspending an execution).
async fn claim_up_to(
    tx: &mut PgConnection,
    claimant: &str,
    at: ClaimInstant,
    halted: &[Vec<u8>],
    limit: i64,
) -> Result<Vec<DueTimer>, TimerError> {
    let rows: Vec<StoredTimer> = sqlx::query_as(
        "UPDATE timer SET claimed_by = $1, claimed_at = clock_timestamp() \
         WHERE timer_id IN ( \
           SELECT t.timer_id FROM timer t \
           WHERE t.fired_at IS NULL AND t.claimed_at IS NULL AND t.disarmed_at IS NULL \
             AND t.due_at <= coalesce(timestamptz 'epoch' + $2 * interval '1 microsecond', clock_timestamp()) \
             AND NOT EXISTS ( \
               SELECT 1 FROM work_plan_execution p \
               WHERE p.execution_id = t.execution_id \
                 AND (p.artefact_hash = ANY($3) OR p.status = 'suspended')) \
           ORDER BY t.due_at, t.timer_id LIMIT $4 FOR UPDATE OF t SKIP LOCKED) \
         RETURNING timer_id, execution_id, scope_id, kind, \
           (extract(epoch FROM due_at) * 1000000)::bigint, zone, \
           to_char(local_time, 'YYYY-MM-DD\"T\"HH24:MI:SS.US'), recurrence, idempotency_key",
    )
    .bind(claimant)
    .bind(at.micros())
    .bind(halted.to_vec())
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(TimerError::Store)?;
    let mut claimed = rows
        .into_iter()
        .map(due_timer)
        .collect::<Result<Vec<_>, _>>()?;
    claimed.sort_by_key(|timer| (timer.due_at, timer.id));
    Ok(claimed)
}

/// Releases the claims `tx` holds on `timers`, so they stay for the next
/// loop.
async fn unclaim(tx: &mut PgConnection, timers: &[DueTimer]) -> Result<(), TimerError> {
    let ids: Vec<Uuid> = timers.iter().map(|timer| timer.id.0).collect();
    sqlx::query(
        "UPDATE timer SET claimed_by = NULL, claimed_at = NULL \
         WHERE timer_id = ANY($1) AND fired_at IS NULL",
    )
    .bind(&ids)
    .execute(&mut *tx)
    .await
    .map_err(TimerError::Store)?;
    Ok(())
}

/// Writes the firing record `firing` and the `fired_at` mark of `timer`,
/// which `tx` claimed.
///
/// # Errors
///
/// Returns [`TimerError::NotClaimed`] when `tx` did not claim the timer or
/// it has fired, and [`TimerError::Store`] when a statement fails.
pub async fn mark_fired(
    tx: &mut PgConnection,
    timer: &DueTimer,
    firing: &RawValue,
) -> Result<(), TimerError> {
    let updated = sqlx::query(
        "UPDATE timer SET fired_at = clock_timestamp(), firing = $1::jsonb \
         WHERE timer_id = $2 AND claimed_at IS NOT NULL AND fired_at IS NULL",
    )
    .bind(firing.get())
    .bind(timer.id.0)
    .execute(&mut *tx)
    .await
    .map_err(TimerError::Store)?;
    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(TimerError::NotClaimed)
    }
}

/// The future of one timer's effect in [`fire_batch`]: the firing record,
/// or `None` when the effect defers the timer.
pub type BatchEffect<'a, E> =
    std::pin::Pin<Box<dyn Future<Output = Result<Option<Box<RawValue>>, E>> + Send + 'a>>;

/// What [`fire_batch`] committed.
#[derive(Debug)]
pub struct Batch<E: std::error::Error + 'static> {
    /// The timers fired and committed, in firing order.
    pub fired: Vec<DueTimer>,
    /// The timers whose effect deferred them, released for a later claim.
    pub deferred: Vec<DueTimer>,
    /// The failure that ended the batch before it ran out of due timers or
    /// reached its limit, if one did; the timer it names stays unclaimed.
    pub stopped: Option<FireError<E>>,
}

/// Claims up to `limit` due timers for `claimant` in one statement of one
/// transaction, writes each one's effect, marks them all fired with their
/// firing records in one statement, and commits them together.
///
/// Each effect is given the timer and every timer the batch claimed. An
/// effect that answers `None` defers its timer: what it wrote is rolled
/// back, its claim is released at the commit and the batch goes on, so the
/// caller can do outside the transaction what the effect waits for and
/// claim the timer again. The halts are read once, at the batch's start.
/// When an effect fails or defers, the whole batch is rolled back and fired
/// again with each timer's effect and mark under a savepoint of its own: a
/// failing timer is rolled back to its savepoint and ends the batch, its
/// claim and the claims of the timers after it are released, and the
/// timers fired before it commit. Every claim is held under
/// `FOR UPDATE SKIP LOCKED` until the commit, so replicas firing batches
/// side by side never claim one timer twice, and a replica that dies
/// mid-batch leaves the whole batch unclaimed for the next loop.
///
/// # Errors
///
/// Returns [`FireError::Timer`] when the transaction cannot begin, the
/// halts cannot be read, a claim or a savepoint fails, or the commit
/// fails; nothing of the batch is then stored.
pub async fn fire_batch<E, F>(
    pool: &PgPool,
    claimant: &str,
    at: ClaimInstant,
    limit: usize,
    effect: F,
) -> Result<Batch<E>, FireError<E>>
where
    E: std::error::Error + 'static,
    F: BatchFn<E>,
{
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let (tx, claimed) = claim_batch(pool, claimant, at, limit).await?;
    if let Some(fired) = fire_whole(tx, claimed, &effect).await? {
        return Ok(Batch {
            fired,
            deferred: Vec::new(),
            stopped: None,
        });
    }
    let (tx, claimed) = claim_batch(pool, claimant, at, limit).await?;
    fire_guarded(tx, claimed, &effect).await
}

/// A timer's effect in [`fire_batch`].
///
/// Given the claim's transaction, the states the batch's earlier timers
/// kept in it, the timer and every timer of its batch, it returns the
/// firing record, or `None` to defer the timer.
pub trait BatchFn<E>:
    for<'a> Fn(&'a mut PgConnection, &'a mut Kept, &'a DueTimer, &'a [DueTimer]) -> BatchEffect<'a, E>
{
}

impl<E, F> BatchFn<E> for F where
    F: for<'a> Fn(
        &'a mut PgConnection,
        &'a mut Kept,
        &'a DueTimer,
        &'a [DueTimer],
    ) -> BatchEffect<'a, E>
{
}

/// Begins a transaction and claims up to `limit` due timers in it for
/// `claimant`; none while every timer is held.
async fn claim_batch<E: std::error::Error + 'static>(
    pool: &PgPool,
    claimant: &str,
    at: ClaimInstant,
    limit: i64,
) -> Result<(sqlx::Transaction<'static, sqlx::Postgres>, Vec<DueTimer>), FireError<E>> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| FireError::Timer(TimerError::Store(error)))?;
    let Some(halted) = halted(&mut tx).await.map_err(FireError::Timer)? else {
        return Ok((tx, Vec::new()));
    };
    let claimed = claim_up_to(&mut tx, claimant, at, &halted, limit)
        .await
        .map_err(FireError::Timer)?;
    Ok((tx, claimed))
}

/// Fires a batch with no savepoints and one mark for all its timers, and
/// commits it; `None` when an effect failed or deferred, after rolling the
/// whole batch back, so the caller fires it again timer by timer.
async fn fire_whole<E, F>(
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    claimed: Vec<DueTimer>,
    effect: &F,
) -> Result<Option<Vec<DueTimer>>, FireError<E>>
where
    E: std::error::Error + 'static,
    F: BatchFn<E>,
{
    let store = |error| FireError::Timer(TimerError::Store(error));
    let mut records = Vec::with_capacity(claimed.len());
    let mut kept = Kept::default();
    for timer in &claimed {
        let Ok(Some(firing)) = effect(&mut tx, &mut kept, timer, &claimed).await else {
            // NOTE: no specification governs this: our own design; the
            // guarded pass names the failing timer and fires the others.
            tx.rollback().await.map_err(store)?;
            return Ok(None);
        };
        records.push(firing);
    }
    if let Err(error) = mark_all(&mut tx, &claimed, &records).await {
        // A dropped transaction rolls back only when its connection is next
        // used, so the claims are rolled back here to free the timers at once.
        tx.rollback().await.map_err(store)?;
        return Err(FireError::Timer(error));
    }
    tx.commit().await.map_err(store)?;
    Ok(Some(claimed))
}

/// Writes the firing record and the `fired_at` mark of every timer of
/// `timers`, which `tx` claimed, in one statement.
async fn mark_all(
    tx: &mut PgConnection,
    timers: &[DueTimer],
    records: &[Box<RawValue>],
) -> Result<(), TimerError> {
    let ids: Vec<Uuid> = timers.iter().map(|timer| timer.id.0).collect();
    let firings: Vec<&str> = records.iter().map(|record| record.get()).collect();
    let updated = sqlx::query(
        "UPDATE timer SET fired_at = clock_timestamp(), firing = f.firing::jsonb \
         FROM unnest($1::uuid[], $2::text[]) AS f(id, firing) \
         WHERE timer.timer_id = f.id AND timer.claimed_at IS NOT NULL AND timer.fired_at IS NULL",
    )
    .bind(&ids)
    .bind(&firings)
    .execute(&mut *tx)
    .await
    .map_err(TimerError::Store)?;
    if updated.rows_affected() == u64::try_from(ids.len()).unwrap_or(u64::MAX) {
        Ok(())
    } else {
        Err(TimerError::NotClaimed)
    }
}

/// Fires a batch with each timer's effect and mark under a savepoint of
/// its own, passing over each one its effect defers and stopping at the
/// first that fails.
async fn fire_guarded<E, F>(
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    claimed: Vec<DueTimer>,
    effect: &F,
) -> Result<Batch<E>, FireError<E>>
where
    E: std::error::Error + 'static,
    F: BatchFn<E>,
{
    let store = |error| FireError::Timer(TimerError::Store(error));
    let mut batch = Batch {
        fired: Vec::new(),
        deferred: Vec::new(),
        stopped: None,
    };
    let mut left = claimed.iter();
    let mut kept = Kept::default();
    while let Some(timer) = left.next() {
        let mut savepoint = sqlx::Acquire::begin(&mut *tx).await.map_err(store)?;
        let marked = match effect(&mut savepoint, &mut kept, timer, &claimed).await {
            Ok(Some(firing)) => mark_fired(&mut savepoint, timer, &firing)
                .await
                .map(|()| true)
                .map_err(FireError::Timer),
            Ok(None) => Ok(false),
            Err(error) => Err(FireError::Effect(error)),
        };
        match marked {
            Ok(true) => {
                savepoint.commit().await.map_err(store)?;
                batch.fired.push(timer.clone());
            }
            Ok(false) => {
                savepoint.rollback().await.map_err(store)?;
                kept.clear();
                unclaim(&mut tx, std::slice::from_ref(timer))
                    .await
                    .map_err(FireError::Timer)?;
                batch.deferred.push(timer.clone());
            }
            Err(error) => {
                savepoint.rollback().await.map_err(store)?;
                kept.clear();
                let rest: Vec<DueTimer> = std::iter::once(timer).chain(left).cloned().collect();
                unclaim(&mut tx, &rest).await.map_err(FireError::Timer)?;
                batch.stopped = Some(error);
                break;
            }
        }
    }
    tx.commit().await.map_err(store)?;
    Ok(batch)
}

/// A firing that was not committed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FireError<E: std::error::Error + 'static> {
    /// The timer's effect failed.
    #[error("the timer's effect failed")]
    Effect(#[source] E),
    /// The claim, the mark or the commit failed.
    #[error(transparent)]
    Timer(TimerError),
}

/// Arms `subscription` in `tx`, and returns its id.
///
/// # Errors
///
/// Returns [`TimerError::ScopeLeft`] when the scope is left, and
/// [`TimerError::Store`] when a statement fails or the scope belongs to
/// another execution.
pub async fn arm_subscription(
    tx: &mut PgConnection,
    subscription: &NewSubscription<'_>,
) -> Result<SubscriptionId, TimerError> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO subscription (subscription_id, execution_id, scope_id, expressions) \
         VALUES (gen_random_uuid(), $1, $2, $3::jsonb) RETURNING subscription_id",
    )
    .bind(subscription.execution_id)
    .bind(subscription.scope.0)
    .bind(subscription.expressions.get())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if is_left_scope_refusal(&error, "subscription_in_live_scope") {
            TimerError::ScopeLeft
        } else {
            TimerError::Store(error)
        }
    })?;
    Ok(SubscriptionId(id))
}

/// A `timer` row as the claim returns it.
type StoredTimer = (
    Uuid,
    Uuid,
    Uuid,
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

/// The [`DueTimer`] of a claimed row.
fn due_timer(stored: StoredTimer) -> Result<DueTimer, TimerError> {
    let (id, execution_id, scope, kind, due_micros, zone, local_time, recurrence, idempotency_key) =
        stored;
    let due_at = Timestamp::from_microsecond(due_micros).map_err(TimerError::Instant)?;
    let rule = match (zone, local_time) {
        (Some(zone), Some(local_time)) => Some(LocalRule {
            zone,
            local_time: local_time.parse().map_err(TimerError::Instant)?,
            recurrence,
        }),
        _ => None,
    };
    Ok(DueTimer {
        id: TimerId(id),
        execution_id,
        scope: ScopeId(scope),
        kind,
        due_at,
        rule,
        idempotency_key,
    })
}
