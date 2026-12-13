// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scheduler loop of `serve` (`docs/architecture.md` sections 8.3, 8.5,
//! 25.1, 25.4 and 25.11).
//!
//! Each replica runs one loop. Every [`TICK`] it rereads the runtime
//! settings, runs the journal check of section 8.5, and fires the timers
//! due by the database clock in batches of up to [`BATCH`] claims per
//! transaction under `FOR UPDATE SKIP LOCKED`, so replicas sharing the store
//! fire each timer once. The claim holds every timer while the store is in safe mode and
//! the timers of a halted artefact. A timer's effect is a [`TimerEffect`],
//! written in the claim's transaction; `serve` applies it through the store
//! with [`Applied`], which also ends each hold whose `hold_until` has
//! passed (PROC 2.0.0 draft, `HOLD`). On shutdown the loop finishes the
//! firing in hand and claims nothing more. No specification governs this:
//! our own design.

use std::future::Future;
use std::hash::{BuildHasher, RandomState};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::credentials::ServiceCdr;
use ferrotask_store::acknowledge::{self, AcknowledgeError};
use ferrotask_store::erasure::settle;
use ferrotask_store::execution::Stored;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::moves::{self, MoveError};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, Keyring, SubjectError};
use ferrotask_store::timer::{self, ClaimInstant, DueTimer, FireError};
use ferrotask_store::timing::{self, Fired};
use ferrotask_store::transition::Recording;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use serde_json::value::RawValue;
use sqlx::PgConnection;
use tokio::sync::watch;

use crate::audit;
use crate::journal::{Checked, Lane, LaneError};
use crate::priority::Priorities;
use crate::settings::snapshot::SettingsCache;

/// The scheduler tick: how often a replica rereads the settings, runs the
/// journal check and looks for due timers.
pub const TICK: Duration = Duration::from_secs(2);

/// Waits one [`TICK`] or until `stop` is set, and returns whether the
/// lane that waits should run again.
pub(crate) async fn next_tick(stop: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        () = tokio::time::sleep(TICK) => {}
        changed = stop.changed() => {
            if changed.is_err() {
                return false;
            }
        }
    }
    !*stop.borrow()
}

/// The most timers one tick fires, so a backlog never starves the settings
/// read and the check of the next tick.
pub const FIRINGS_PER_TICK: usize = 256;

/// The most timers one transaction claims and fires, each under a savepoint
/// of its own (`timer::fire_batch`).
pub const BATCH: usize = 64;

/// A timer effect that failed; the claim rolls back and the timer stays for
/// the next tick.
#[derive(Debug, thiserror::Error)]
#[error("the timer's effect failed")]
pub struct EffectError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// The future a [`TimerEffect`] returns.
pub type EffectFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Box<RawValue>, EffectError>> + Send + 'a>>;

/// The future of a hold's expiry, which [`TimerEffect::expire`] returns.
pub type ExpiryFuture<'a> = Pin<Box<dyn Future<Output = Result<(), EffectError>> + Send + 'a>>;

/// What a timer does when it fires, written in the claim's transaction;
/// the firing record it returns is stored with the timer.
pub trait TimerEffect: Send + Sync {
    /// Writes the effect of `due`, claimed as due at `at`, in `tx` and
    /// returns its firing record.
    fn fire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        due: &'a DueTimer,
        at: ClaimInstant,
    ) -> EffectFuture<'a>;

    /// Ends `hold`, read due at `at` under its lock in `tx`, by expiry and
    /// applies its outcome in `tx`. An effect that applies nothing ends no
    /// hold, so the hold stays open.
    fn expire<'a>(
        &'a self,
        _tx: &'a mut PgConnection,
        _hold: &'a Stored<Hold>,
        _at: ClaimInstant,
    ) -> ExpiryFuture<'a> {
        Box::pin(async { Err(EffectError(Box::new(AppliedError::NoServiceIdentity))) })
    }

    /// Runs the step after an erasure ended the group member `erased`, in
    /// `tx` at `at`, so its group's aggregate state follows
    /// (`docs/architecture.md` section 8.5). An effect that applies nothing
    /// leaves the member queued.
    fn settle<'a>(
        &'a self,
        _tx: &'a mut PgConnection,
        _erased: settle::Erased,
        _at: ClaimInstant,
    ) -> ExpiryFuture<'a> {
        Box::pin(async { Err(EffectError(Box::new(AppliedError::NoServiceIdentity))) })
    }
}

/// The effect that records the firing (the claimant, the timer's kind and
/// its original due instant) and writes nothing else.
#[derive(Debug, Clone)]
pub struct Recorded {
    claimant: String,
}

impl Recorded {
    /// The effect that records `claimant` as the timer's claimant.
    #[must_use]
    pub fn new(claimant: &str) -> Self {
        Self {
            claimant: claimant.to_owned(),
        }
    }
}

impl TimerEffect for Recorded {
    fn fire<'a>(
        &'a self,
        _tx: &'a mut PgConnection,
        due: &'a DueTimer,
        _at: ClaimInstant,
    ) -> EffectFuture<'a> {
        Box::pin(async move {
            let record = FiringRecord {
                claimant: &self.claimant,
                kind: &due.kind,
                due_at: due.due_at,
            };
            serde_json::value::to_raw_value(&record).map_err(|error| EffectError(Box::new(error)))
        })
    }
}

/// The effect `serve` fires timers with: the timer's effect applied
/// through the store (PROC 2.0.0 draft, "Timing and events").
///
/// Its records are opened with the subject's key under the key-encryption
/// key, and what the engine creates on its own is attributed to the service
/// identity.
pub struct Applied {
    claimant: String,
    keyring: Option<Keyring>,
    service: Option<Service>,
}

impl std::fmt::Debug for Applied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Applied")
            .field("claimant", &self.claimant)
            .field("keyring", &self.keyring.is_some())
            .field("service", &self.service)
            .finish()
    }
}

/// FerroTASK's service identity as a timer's effect acts under it.
///
/// It holds the `client_id` that names what the engine creates on its own,
/// and the CDR port acting for it, through which a reach resolves its
/// focus and parallel instances (`docs/architecture.md` section 9.4).
#[derive(Debug, Clone)]
pub struct Service {
    client_id: String,
    cdr: audit::cdr::Recorded<ItsRestCdr>,
}

impl Service {
    /// The service identity `client_id` with the CDR port `cdr` acting for
    /// it, each call that reaches patient data recorded by `recorder`
    /// (`docs/architecture.md` section 11.5).
    #[must_use]
    pub fn new(client_id: String, cdr: ServiceCdr, recorder: &audit::cdr::Recorder) -> Self {
        Self {
            cdr: recorder.wrap(cdr.into_cdr()),
            client_id,
        }
    }

    /// Returns the `client_id` that names what the engine creates on its
    /// own.
    #[must_use]
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// Returns the CDR port acting for the service identity, each call
    /// that reaches patient data recorded.
    #[must_use]
    pub fn cdr(&self) -> &audit::cdr::Recorded<ItsRestCdr> {
        &self.cdr
    }
}

impl Applied {
    /// The effect that applies each timer as `claimant`, opening and
    /// making sealed records' subject keys through `keyring` and acting as
    /// `service`; without one every timer is refused.
    #[must_use]
    pub fn new(claimant: &str, keyring: Option<Keyring>, service: Option<Service>) -> Self {
        Self {
            claimant: claimant.to_owned(),
            keyring,
            service,
        }
    }
}

/// A timer effect the store refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AppliedError {
    /// The execution's subject key could not be read.
    #[error("the execution's subject key could not be read")]
    Key(#[from] SubjectError),
    /// The execution is sealed and the server holds no key-encryption key.
    #[error("the execution is sealed and no key-encryption key is configured")]
    NoKek,
    /// The execution's subject key was erased.
    #[error("the execution's subject key was erased")]
    Erased,
    /// No service identity is configured, so no engine move is applied on
    /// FerroTASK's own account.
    #[error("no service identity is configured to apply a timer's effect under")]
    NoServiceIdentity,
    /// A statement failed.
    #[error("a timer effect statement failed")]
    Store(#[from] sqlx::Error),
    /// The database clock read no instant.
    #[error("the database clock read no instant")]
    Clock,
    /// The store refused the effect.
    #[error(transparent)]
    Executor(#[from] ExecutorError),
    /// The store refused a hold's expiry.
    #[error("the hold's expiry was not applied")]
    Expiry(#[from] AcknowledgeError),
    /// The firing record does not serialise.
    #[error("the firing record does not serialise")]
    Record(#[from] serde_json::Error),
}

/// The data category an engine move's events follow.
pub(crate) const DATA_CATEGORY: &str = "default";

impl Applied {
    /// The service identity a move is applied under.
    fn service(&self) -> Result<&Service, AppliedError> {
        self.service.as_ref().ok_or(AppliedError::NoServiceIdentity)
    }

    /// The subject key of `execution_id`, opened under the key-encryption
    /// key; `None` for an execution with no sealed records.
    async fn key(
        &self,
        tx: &mut PgConnection,
        execution_id: uuid::Uuid,
    ) -> Result<Option<SubjectKey>, AppliedError> {
        let key_id: Option<uuid::Uuid> =
            sqlx::query_scalar("SELECT key_id FROM work_plan_execution WHERE execution_id = $1")
                .bind(execution_id)
                .fetch_one(&mut *tx)
                .await?;
        let Some(key_id) = key_id else {
            return Ok(None);
        };
        let kek = self
            .keyring
            .as_ref()
            .map(Keyring::kek)
            .ok_or(AppliedError::NoKek)?;
        Ok(Some(
            subject::key_by_id(&mut *tx, key_id, kek)
                .await?
                .ok_or(AppliedError::Erased)?,
        ))
    }

    async fn apply(
        &self,
        tx: &mut PgConnection,
        due: &DueTimer,
        at: ClaimInstant,
    ) -> Result<Box<RawValue>, AppliedError> {
        let service = self.service()?;
        let key = self.key(tx, due.execution_id).await?;
        let now = claim_now(tx, at).await?;
        let fired = timing::fire(
            tx,
            &service.cdr,
            due,
            Recording {
                data_category: DATA_CATEGORY,
                subject: key.as_ref(),
                service: Some(&service.client_id),
                keyring: self.keyring.as_ref(),
            },
            &now,
        )
        .await?;
        let record = AppliedRecord {
            claimant: &self.claimant,
            kind: &due.kind,
            due_at: due.due_at,
            fired: &fired,
        };
        Ok(serde_json::value::to_raw_value(&record)?)
    }

    async fn end(
        &self,
        tx: &mut PgConnection,
        hold: &Stored<Hold>,
        at: ClaimInstant,
    ) -> Result<(), AppliedError> {
        let service = self.service()?;
        let key = self.key(tx, hold.execution_id).await?;
        let now = claim_now(tx, at).await?;
        acknowledge::expire_in(
            tx,
            &service.cdr,
            hold,
            &now,
            Recording {
                data_category: DATA_CATEGORY,
                subject: key.as_ref(),
                service: Some(&service.client_id),
                keyring: self.keyring.as_ref(),
            },
        )
        .await?;
        Ok(())
    }

    async fn step_after(
        &self,
        tx: &mut PgConnection,
        erased: settle::Erased,
        at: ClaimInstant,
    ) -> Result<(), AppliedError> {
        let service = self.service()?;
        let key = self.key(tx, erased.execution_id).await?;
        let now = claim_now(tx, at).await?;
        let recording = Recording {
            data_category: DATA_CATEGORY,
            subject: key.as_ref(),
            service: Some(&service.client_id),
            keyring: self.keyring.as_ref(),
        };
        settle::member(tx, &service.cdr, erased, &now, recording).await?;
        Ok(())
    }
}

/// The instant a claim at `at` acts at: the instant a test drives, or the
/// database clock's (`docs/architecture.md` section 25.4).
async fn claim_now(
    tx: &mut PgConnection,
    at: ClaimInstant,
) -> Result<jiff::ZonedDateTime, AppliedError> {
    let now = match at {
        ClaimInstant::At(instant) => instant,
        ClaimInstant::Database => {
            let micros: i64 = sqlx::query_scalar(
                "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint",
            )
            .fetch_one(&mut *tx)
            .await?;
            jiff::Timestamp::from_microsecond(micros).map_err(|_range| AppliedError::Clock)?
        }
    };
    // NOTE: docs/architecture.md section 25.4: an engine move's time is the database clock's.
    Ok(now.to_zoned_datetime(jiff::tz::TimeZone::UTC))
}

impl TimerEffect for Applied {
    fn fire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        due: &'a DueTimer,
        at: ClaimInstant,
    ) -> EffectFuture<'a> {
        Box::pin(async move {
            self.apply(tx, due, at)
                .await
                .map_err(|error| EffectError(Box::new(error)))
        })
    }

    fn expire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        hold: &'a Stored<Hold>,
        at: ClaimInstant,
    ) -> ExpiryFuture<'a> {
        Box::pin(async move {
            self.end(tx, hold, at)
                .await
                .map_err(|error| EffectError(Box::new(error)))
        })
    }

    fn settle<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        erased: settle::Erased,
        at: ClaimInstant,
    ) -> ExpiryFuture<'a> {
        Box::pin(async move {
            self.step_after(tx, erased, at)
                .await
                .map_err(|error| EffectError(Box::new(error)))
        })
    }
}

/// The firing record [`Applied`] stores.
#[derive(serde::Serialize)]
struct AppliedRecord<'a> {
    claimant: &'a str,
    kind: &'a str,
    due_at: jiff::Timestamp,
    fired: &'a Fired,
}

/// The firing record [`Recorded`] stores.
#[derive(serde::Serialize)]
struct FiringRecord<'a> {
    claimant: &'a str,
    kind: &'a str,
    due_at: jiff::Timestamp,
}

/// What one tick did.
#[derive(Debug)]
pub struct Tick {
    /// The journal check's result.
    pub check: Result<Checked, LaneError>,
    /// The timers the tick fired, in firing order.
    pub fired: Vec<DueTimer>,
    /// Why the tick stopped firing before it ran out of due timers, if it
    /// did.
    pub stopped: Option<FireError<EffectError>>,
    /// The uids of the holds the tick ended by expiry, in their order.
    pub expired: Vec<String>,
    /// Why the tick stopped ending holds before it ran out of due ones, if
    /// it did.
    pub expiry_stopped: Option<ExpiryError>,
}

/// A hold's expiry that was not committed; the hold stays open for the
/// next tick.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExpiryError {
    /// The due holds could not be read.
    #[error("the due holds could not be read")]
    Due(#[source] MoveError),
    /// A transaction, savepoint or commit failed.
    #[error("a hold expiry statement failed")]
    Store(#[source] sqlx::Error),
    /// The expiry's effect failed.
    #[error("the hold's expiry failed")]
    Effect(#[source] EffectError),
}

/// The database clock's instant, the one clock of section 25.4.
async fn database_now(store: &Store) -> Result<jiff::ZonedDateTime, AppliedError> {
    let micros: i64 =
        sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
            .fetch_one(store.pool())
            .await?;
    let at = jiff::Timestamp::from_microsecond(micros).map_err(|_range| AppliedError::Clock)?;
    Ok(at.to_zoned_datetime(jiff::tz::TimeZone::UTC))
}

/// One replica's scheduler.
pub struct Scheduler {
    store: Store,
    settings: Arc<SettingsCache>,
    lane: Arc<Lane>,
    claimant: String,
    effect: Arc<dyn TimerEffect>,
    priorities: Option<Priorities>,
    reevaluator: Option<crate::reevaluate::Reevaluator>,
    rereader: Option<Box<crate::watch::rereads::Rereader>>,
}

impl std::fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scheduler")
            .field("claimant", &self.claimant)
            .finish_non_exhaustive()
    }
}

/// A claimant name unique to this process, which the timer row records.
#[must_use]
pub fn claimant() -> String {
    format!(
        "ferrotask-{}-{:016x}",
        std::process::id(),
        RandomState::new().hash_one(std::process::id())
    )
}

impl Scheduler {
    /// A scheduler over `store` that fires timers with `effect` as
    /// `claimant`.
    #[must_use]
    pub fn new(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        claimant: String,
        effect: Arc<dyn TimerEffect>,
    ) -> Self {
        Self {
            store,
            settings,
            lane,
            claimant,
            effect,
            priorities: None,
            reevaluator: None,
            rereader: None,
        }
    }

    /// The scheduler with every tick also reverting each A2b priority whose
    /// authorisation has ended, through `priorities`
    /// (`docs/architecture.md` section 10.1).
    #[must_use]
    pub fn with_priorities(mut self, priorities: Priorities) -> Self {
        self.priorities = Some(priorities);
        self
    }

    /// The scheduler with every tick also evaluating again, under the
    /// service identity, the deployed modules the store marked for new
    /// inputs, through `reevaluator` (`docs/architecture.md` section 10.1).
    #[must_use]
    pub fn with_reevaluation(mut self, reevaluator: crate::reevaluate::Reevaluator) -> Self {
        self.reevaluator = Some(reevaluator);
        self
    }

    /// The scheduler with every tick also reading again, under the service
    /// identity, each watched variable a change or its currency made due,
    /// through `rereader` (PROC 2.0.0 draft, "Data requirements and change
    /// detection").
    #[must_use]
    pub fn with_rereads(mut self, rereader: crate::watch::rereads::Rereader) -> Self {
        self.rereader = Some(Box::new(rereader));
        self
    }

    /// A scheduler whose timers apply their effect through the store, as
    /// `serve` runs it, opening sealed records through `keyring` and acting as the
    /// service identity `service`.
    #[must_use]
    pub fn applying(
        store: Store,
        settings: Arc<SettingsCache>,
        lane: Arc<Lane>,
        keyring: Option<Keyring>,
        service: Option<Service>,
    ) -> Self {
        let claimant = claimant();
        let effect = Arc::new(Applied::new(&claimant, keyring, service));
        Self::new(store, settings, lane, claimant, effect)
    }

    /// The claimant name this scheduler's claims record.
    #[must_use]
    pub fn claimant(&self) -> &str {
        &self.claimant
    }

    /// Runs one tick: rereads the settings, runs the journal check, and
    /// fires timers due at `at`, a batch of up to [`BATCH`] per
    /// transaction, until none is due, [`FIRINGS_PER_TICK`] have fired, a
    /// firing fails or `stop` is set.
    pub async fn tick(&self, at: ClaimInstant, stop: &watch::Receiver<bool>) -> Tick {
        self.settings.refresh().await;
        let check = self.lane.check().await;
        if let Err(error) = &check {
            tracing::warn!(error = %error, "the scheduler tick's journal check failed");
        }
        let mut fired = Vec::new();
        let mut stopped = None;
        while fired.len() < FIRINGS_PER_TICK && !*stop.borrow() {
            let effect = Arc::clone(&self.effect);
            let limit = BATCH.min(FIRINGS_PER_TICK - fired.len());
            match timer::fire_batch(self.store.pool(), &self.claimant, at, limit, |tx, due| {
                let effect = Arc::clone(&effect);
                Box::pin(async move { effect.fire(tx, due, at).await })
            })
            .await
            {
                Ok(batch) => {
                    let drained = batch.fired.len() < limit;
                    fired.extend(batch.fired);
                    if let Some(error) = batch.stopped {
                        tracing::warn!(error = %error, "a timer did not fire; it stays for the next tick");
                        stopped = Some(error);
                        break;
                    }
                    if drained {
                        break;
                    }
                }
                Err(error) => {
                    tracing::warn!(error = %error, "a timer batch did not commit; its timers stay for the next tick");
                    stopped = Some(error);
                    break;
                }
            }
        }
        let (expired, expiry_stopped) = self.expire(at, stop).await;
        self.settle_erased(at, stop).await;
        if self.priorities.is_some() || self.reevaluator.is_some() || self.rereader.is_some() {
            match database_now(&self.store).await {
                Ok(now) => self.a2b(&now).await,
                Err(error) => {
                    tracing::warn!(error = %error, "the database clock could not be read for the A2b steps");
                }
            }
        }
        Tick {
            check,
            fired,
            stopped,
            expired,
            expiry_stopped,
        }
    }

    /// Ends the holds due at `at` by expiry, a batch of up to [`BATCH`] per
    /// transaction with each under a savepoint of its own, until none is
    /// due, [`FIRINGS_PER_TICK`] have ended, one fails or `stop` is set.
    /// The halts and safe mode hold a hold as they hold a timer
    /// (`moves::due_holds`), and its lock keeps a second replica off it.
    async fn expire(
        &self,
        at: ClaimInstant,
        stop: &watch::Receiver<bool>,
    ) -> (Vec<String>, Option<ExpiryError>) {
        let mut expired = Vec::new();
        while expired.len() < FIRINGS_PER_TICK && !*stop.borrow() {
            let limit = BATCH.min(FIRINGS_PER_TICK - expired.len());
            match self.expire_batch(at, limit).await {
                Ok((ended, None)) => {
                    let drained = ended.len() < limit;
                    expired.extend(ended);
                    if drained {
                        break;
                    }
                }
                Ok((ended, Some(error))) | Err((ended, error)) => {
                    tracing::warn!(error = %error, "a hold did not expire; it stays for the next tick");
                    expired.extend(ended);
                    return (expired, Some(error));
                }
            }
        }
        (expired, None)
    }

    /// Runs the step after each group member an erasure ended, one
    /// transaction each, until none is queued, [`BATCH`] have run, one
    /// fails or `stop` is set; a member whose step fails stays queued.
    async fn settle_erased(&self, at: ClaimInstant, stop: &watch::Receiver<bool>) {
        for _ in 0..BATCH {
            if *stop.borrow() {
                return;
            }
            match self.settle_one(at).await {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    tracing::warn!(error = %error, "an erased member's step failed; it stays for the next tick");
                    return;
                }
            }
        }
    }

    /// One transaction of [`Self::settle_erased`]; `false` when none is
    /// queued.
    async fn settle_one(
        &self,
        at: ClaimInstant,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let mut tx = self.store.pool().begin().await?;
        let Some(erased) = settle::due(&mut tx, 1).await?.pop() else {
            return Ok(false);
        };
        self.effect.settle(&mut tx, erased, at).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// One transaction of [`Self::expire`]: the holds it ended, and the
    /// failure that ended it early.
    async fn expire_batch(
        &self,
        at: ClaimInstant,
        limit: usize,
    ) -> Result<(Vec<String>, Option<ExpiryError>), (Vec<String>, ExpiryError)> {
        let fail = |error| (Vec::new(), ExpiryError::Store(error));
        let mut tx = self.store.pool().begin().await.map_err(fail)?;
        let due = moves::due_holds(&mut tx, at, i64::try_from(limit).unwrap_or(i64::MAX))
            .await
            .map_err(|error| (Vec::new(), ExpiryError::Due(error)))?;
        let mut ended = Vec::with_capacity(due.len());
        let mut stopped = None;
        for hold in &due {
            let mut savepoint = sqlx::Acquire::begin(&mut *tx).await.map_err(fail)?;
            match self.effect.expire(&mut savepoint, hold, at).await {
                Ok(()) => {
                    savepoint.commit().await.map_err(fail)?;
                    ended.push(hold.record.uid.value().to_owned());
                }
                Err(error) => {
                    savepoint.rollback().await.map_err(fail)?;
                    stopped = Some(ExpiryError::Effect(error));
                    break;
                }
            }
        }
        tx.commit().await.map_err(fail)?;
        Ok((ended, stopped))
    }

    /// The steps of a tick at `now` that read the database clock: the
    /// re-reads of the watched variables a change made due, the sweep of
    /// the priorities whose authorisation ended, then the re-evaluation of
    /// the marked modules.
    async fn a2b(&self, now: &jiff::ZonedDateTime) {
        if let Some(rereader) = &self.rereader
            && let Err(error) = Box::pin(rereader.drain(now)).await
        {
            tracing::warn!(error = %error, "the re-reads failed; they stay for the next tick");
        }
        if let Some(priorities) = &self.priorities
            && let Err(error) = priorities.sweep(now).await
        {
            tracing::warn!(error = %error, "the A2b priority sweep failed; it runs again next tick");
        }
        if let Some(reevaluator) = &self.reevaluator
            && let Err(error) = reevaluator.drain(now).await
        {
            tracing::warn!(error = %error, "the A2b re-evaluation failed; its marks stay for the next tick");
        }
    }

    /// Ticks every [`TICK`] by the database clock until `stop` is set, then
    /// returns once the firing in hand has committed or rolled back.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
            if *stop.borrow() {
                return;
            }
            let _tick = self.tick(ClaimInstant::Database, &stop).await;
        }
    }
}
