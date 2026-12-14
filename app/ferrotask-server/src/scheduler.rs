// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scheduler loop of `serve` (`docs/architecture.md` sections 8.3, 8.5,
//! 25.1, 25.4 and 25.11).
//!
//! Each replica runs one loop. A tick runs the journal check of section
//! 8.5, then fires the timers due by the database clock in batches of up to [`BATCH`] claims per transaction under
//! `FOR UPDATE SKIP LOCKED`, so replicas sharing the store fire each timer
//! once; while a tick stops at its limit, the next follows at once. At rest
//! the loop sleeps until its next due instant, which one statement reads
//! (`timer::next`), and a statement that changes what it may do wakes it
//! through the store's `ferrotask_due` channel, so a replica runs no
//! transaction while nothing is due (#1000). No CDR call runs while a claim's transaction is open: an effect
//! reads the CDR through [`answers::Answers`]. The claim holds every timer while the store is in safe mode and
//! the timers of a halted artefact. A timer's effect is a [`TimerEffect`],
//! written in the claim's transaction; `serve` applies it through the store
//! with [`Applied`], which also ends each hold whose `hold_until` has
//! passed (PROC 2.0.0 draft, `HOLD`). On shutdown the loop finishes the
//! firing in hand and claims nothing more. No specification governs this:
//! our own design.

use std::collections::BTreeMap;
use std::future::Future;
use std::hash::{BuildHasher, RandomState};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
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
use ferrotask_store::subject::{self, ExecutionKey, Keyring, SubjectError};
use ferrotask_store::timer::{self, ClaimInstant, DueTimer, FireError};
use ferrotask_store::timing::{self, Fired};
use ferrotask_store::transition::Recording;
use ferrotask_store::unit::Kept;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use serde_json::value::RawValue;
use sqlx::PgConnection;
use tokio::sync::watch;
use uuid::Uuid;

use crate::audit;
use crate::journal::{Checked, Lane, LaneError};
use crate::scheduler::answers::Answers;
use crate::wake::Wake;

pub mod answers;
mod erased;

/// The scheduler tick: how long the loop waits before it looks again while
/// due work is held, and the period of the lanes that tick.
pub const TICK: Duration = Duration::from_secs(2);

/// The longest a scheduler at rest sleeps when nothing falls due sooner: a
/// bound on a wake-up no notification brings, such as a halt a fork
/// resolution supersedes.
const REST: Duration = Duration::from_secs(60);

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

/// The most timers one tick fires, so a backlog never starves the check
/// of the next tick.
pub const FIRINGS_PER_TICK: usize = 256;

/// The most timers one transaction claims and fires, each under a savepoint
/// of its own (`timer::fire_batch`).
pub const BATCH: usize = 64;

/// The batches one replica fires side by side, each a transaction and a
/// pooled connection of its own.
pub const PARALLEL_BATCHES: usize = 4;

/// The most times one tick fetches the CDR answers its effects wait for,
/// so an effect that keeps asking for new ones never holds the loop.
pub const FETCHES_PER_TICK: usize = 16;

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

/// The future of [`TimerEffect::fetch`].
pub type FetchFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// What a timer does when it fires, written in the claim's transaction;
/// the firing record it returns is stored with the timer.
///
/// An effect makes no CDR call while the claim's transaction is open: a
/// call it has no answer for counts in [`answers::missed`], the scheduler
/// rolls the effect back and releases the claim, makes the calls through
/// [`Self::fetch`] once the transaction has committed, and claims the timer
/// again.
pub trait TimerEffect: Send + Sync {
    /// Writes the effect of `due`, claimed as due at `at` in a batch whose
    /// executions are `batch`, in `tx`, starting from the states the batch's
    /// earlier timers left in `kept`, and returns its firing record.
    fn fire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        kept: &'a mut Kept,
        due: &'a DueTimer,
        batch: &'a [Uuid],
        at: ClaimInstant,
    ) -> EffectFuture<'a>;

    /// Ends `hold`, read due at `at` under its lock in `tx` in a batch whose
    /// executions are `batch`, by expiry and applies its outcome in `tx`.
    /// An effect that applies nothing ends no hold, so the hold stays open.
    fn expire<'a>(
        &'a self,
        _tx: &'a mut PgConnection,
        _hold: &'a Stored<Hold>,
        _batch: &'a [Uuid],
        _at: ClaimInstant,
    ) -> ExpiryFuture<'a> {
        Box::pin(async { Err(EffectError(Box::new(AppliedError::NoServiceIdentity))) })
    }

    /// Makes the CDR calls the effects wait for; the caller holds no
    /// transaction open.
    fn fetch(&self) -> FetchFuture<'_> {
        Box::pin(async {})
    }

    /// Forgets the subject keys and CDR answers the effects read, at the
    /// end of a tick.
    fn forget(&self) {}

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
        _kept: &'a mut Kept,
        due: &'a DueTimer,
        _batch: &'a [Uuid],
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
    answers: Option<Answers<audit::cdr::Recorded<ItsRestCdr>>>,
    keys: Mutex<BTreeMap<Uuid, ExecutionKey>>,
}

impl std::fmt::Debug for Applied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Applied")
            .field("claimant", &self.claimant)
            .field("keyring", &self.keyring.is_some())
            .field("service", &self.service)
            .field("answers", &self.answers)
            .finish_non_exhaustive()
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
            answers: service
                .as_ref()
                .map(|service| Answers::new(service.cdr.clone())),
            keys: Mutex::new(BTreeMap::new()),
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
    /// The service identity and the CDR answers a move reads.
    fn acting(
        &self,
    ) -> Result<(&Service, &Answers<audit::cdr::Recorded<ItsRestCdr>>), AppliedError> {
        match (&self.service, &self.answers) {
            (Some(service), Some(answers)) => Ok((service, answers)),
            _ => Err(AppliedError::NoServiceIdentity),
        }
    }

    /// The subject key of `execution_id`, opened under the key-encryption
    /// key; `None` for an execution with no sealed records. The first
    /// execution of `batch` whose key is not open yet opens the keys of
    /// every execution of the batch in one statement.
    async fn key(
        &self,
        tx: &mut PgConnection,
        execution_id: Uuid,
        batch: &[Uuid],
    ) -> Result<Option<Arc<SubjectKey>>, AppliedError> {
        let wanted: Vec<Uuid> = {
            let keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
            if keys.contains_key(&execution_id) {
                Vec::new()
            } else {
                let mut wanted: Vec<Uuid> = batch
                    .iter()
                    .copied()
                    .filter(|execution| !keys.contains_key(execution))
                    .collect();
                wanted.push(execution_id);
                wanted.sort_unstable();
                wanted.dedup();
                wanted
            }
        };
        if !wanted.is_empty() {
            let opened = subject::keys_of_executions(
                &mut *tx,
                &wanted,
                self.keyring.as_ref().map(|keyring| &**keyring.kek()),
            )
            .await?;
            self.keys
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(opened);
        }
        match self
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&execution_id)
        {
            None => Err(AppliedError::Store(sqlx::Error::RowNotFound)),
            Some(ExecutionKey::Open(key)) => Ok(Some(Arc::clone(key))),
            Some(ExecutionKey::Locked) => Err(AppliedError::NoKek),
            Some(ExecutionKey::Erased) => Err(AppliedError::Erased),
            Some(_) => Ok(None),
        }
    }

    async fn apply(
        &self,
        tx: &mut PgConnection,
        kept: &mut Kept,
        due: &DueTimer,
        batch: &[Uuid],
        at: ClaimInstant,
    ) -> Result<Box<RawValue>, AppliedError> {
        let (service, answers) = self.acting()?;
        let key = self.key(tx, due.execution_id, batch).await?;
        let now = claim_now(tx, at).await?;
        let fired = timing::fire::fire(
            tx,
            kept,
            answers,
            due,
            Recording {
                data_category: DATA_CATEGORY,
                subject: key.as_deref(),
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
        batch: &[Uuid],
        at: ClaimInstant,
    ) -> Result<(), AppliedError> {
        let (service, answers) = self.acting()?;
        let key = self.key(tx, hold.execution_id, batch).await?;
        let now = claim_now(tx, at).await?;
        acknowledge::expire_in(
            tx,
            answers,
            hold,
            &now,
            Recording {
                data_category: DATA_CATEGORY,
                subject: key.as_deref(),
                service: Some(&service.client_id),
                keyring: self.keyring.as_ref(),
            },
        )
        .await?;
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
        kept: &'a mut Kept,
        due: &'a DueTimer,
        batch: &'a [Uuid],
        at: ClaimInstant,
    ) -> EffectFuture<'a> {
        Box::pin(async move {
            self.apply(tx, kept, due, batch, at)
                .await
                .map_err(|error| EffectError(Box::new(error)))
        })
    }

    fn expire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        hold: &'a Stored<Hold>,
        batch: &'a [Uuid],
        at: ClaimInstant,
    ) -> ExpiryFuture<'a> {
        Box::pin(async move {
            self.end(tx, hold, batch, at)
                .await
                .map_err(|error| EffectError(Box::new(error)))
        })
    }

    fn fetch(&self) -> FetchFuture<'_> {
        Box::pin(async move {
            if let Some(answers) = &self.answers {
                answers.fetch().await;
            }
        })
    }

    fn forget(&self) {
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        if let Some(answers) = &self.answers {
            answers.clear();
        }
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

/// One batch of up to `limit` timers due at `at`, fired with `effect` as
/// `claimant`: a timer whose effect missed a CDR answer is deferred.
async fn fire_one(
    pool: sqlx::PgPool,
    claimant: String,
    effect: Arc<dyn TimerEffect>,
    at: ClaimInstant,
    limit: usize,
) -> Result<timer::Batch<EffectError>, FireError<EffectError>> {
    timer::fire_batch(&pool, &claimant, at, limit, |tx, kept, due, claimed| {
        let effect = Arc::clone(&effect);
        Box::pin(async move {
            let batch: Vec<Uuid> = claimed.iter().map(|timer| timer.execution_id).collect();
            let missed = answers::missed();
            let firing = effect.fire(tx, kept, due, &batch, at).await;
            if answers::missed() > missed {
                return Ok(None);
            }
            firing.map(Some)
        })
    })
    .await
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
    /// Whether the tick ran out of due timers and holds; `false` when it
    /// stopped at its limit, at a failure or at the stop.
    pub drained: bool,
    /// The timer batches that claimed at least one timer, each opening
    /// the subject keys of its timers once.
    pub batches: usize,
}

/// What one transaction of hold expiries committed.
#[derive(Debug)]
struct Expiries {
    /// The uids of the holds it ended.
    ended: Vec<String>,
    /// How many holds wait for a CDR answer, released for the next batch.
    deferred: usize,
    /// The failure that ended the batch early.
    stopped: Option<ExpiryError>,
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
    lane: Arc<Lane>,
    claimant: String,
    effect: Arc<dyn TimerEffect>,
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
        lane: Arc<Lane>,
        claimant: String,
        effect: Arc<dyn TimerEffect>,
    ) -> Self {
        Self {
            store,
            lane,
            claimant,
            effect,
            reevaluator: None,
            rereader: None,
        }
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
        lane: Arc<Lane>,
        keyring: Option<Keyring>,
        service: Option<Service>,
    ) -> Self {
        let claimant = claimant();
        let effect = Arc::new(Applied::new(&claimant, keyring, service));
        Self::new(store, lane, claimant, effect)
    }

    /// The claimant name this scheduler's claims record.
    #[must_use]
    pub fn claimant(&self) -> &str {
        &self.claimant
    }

    /// Runs one tick: runs the journal check, then fires timers due at
    /// `at`, a batch of up to [`BATCH`] per
    /// transaction, until none is due, [`FIRINGS_PER_TICK`] have fired, a
    /// firing fails or `stop` is set; then ends the holds due at `at` the
    /// same way. A timer or hold whose effect waits for a CDR answer is
    /// released, the answers are fetched with no transaction open, and the
    /// next batch claims it again, at most [`FETCHES_PER_TICK`] times a
    /// tick.
    pub async fn tick(&self, at: ClaimInstant, stop: &watch::Receiver<bool>) -> Tick {
        let check = self.lane.check().await;
        if let Err(error) = &check {
            tracing::warn!(error = %error, "the scheduler tick's journal check failed");
        }
        let mut fetches = 0;
        let mut batches = 0;
        let (fired, stopped, timers_drained) =
            self.fire(at, stop, (&mut fetches, &mut batches)).await;
        let (expired, expiry_stopped, holds_drained) = self.expire(at, stop, &mut fetches).await;
        self.settle_erased(at, stop, &mut fetches).await;
        self.effect.forget();
        if self.reevaluator.is_some() || self.rereader.is_some() {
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
            drained: timers_drained && holds_drained,
            batches,
        }
    }

    /// Makes the CDR calls the effects wait for, once the batch that needed
    /// them has committed; `false` when the tick has fetched
    /// [`FETCHES_PER_TICK`] times.
    async fn fetched(&self, fetches: &mut usize) -> bool {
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
    async fn fire(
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
    async fn expire(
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
    /// re-evaluation of the marked modules.
    async fn a2b(&self, now: &jiff::ZonedDateTime) {
        if let Some(rereader) = &self.rereader
            && let Err(error) = Box::pin(rereader.drain(now)).await
        {
            tracing::warn!(error = %error, "the re-reads failed; they stay for the next tick");
        }
        if let Some(reevaluator) = &self.reevaluator
            && let Err(error) = reevaluator.drain(now).await
        {
            tracing::warn!(error = %error, "the A2b re-evaluation failed; its marks stay for the next tick");
        }
    }

    /// Ticks by the database clock until `stop` is set, then returns once
    /// the firing in hand has committed or rolled back. A tick that stops
    /// at its limit is followed by the next at once; once a tick has
    /// drained the due timers and holds, the loop sleeps until the next due
    /// instant, at most [`REST`], and wakes early when the store notifies
    /// a change.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let wake = Wake::follow(&self.store, timer::DUE_CHANNEL, TICK);
        loop {
            loop {
                if *stop.borrow() {
                    return;
                }
                let tick = self.tick(ClaimInstant::Database, &stop).await;
                if tick.drained || tick.stopped.is_some() || tick.expiry_stopped.is_some() {
                    break;
                }
            }
            let rest = self.rest().await;
            tokio::select! {
                () = tokio::time::sleep(rest) => {}
                () = wake.woken() => {}
                changed = stop.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// How long the loop may sleep after a drained tick: until the earliest
    /// instant something it does falls due, [`TICK`] while due work is held
    /// (a halt, safe mode, a lease), and at most [`REST`].
    async fn rest(&self) -> Duration {
        let next = match timer::next(self.store.pool()).await {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(error = %error, "the scheduler's next due instant could not be read");
                return TICK;
            }
        };
        let mut due = next.due;
        let mut marked = next.erased;
        if self.rereader.is_some() {
            due = due.into_iter().chain(next.stale).min();
            marked |= next.reread;
        }
        if self.reevaluator.is_some() {
            marked |= next.reevaluation;
        }
        match due.map(|due| due.duration_since(next.now)) {
            _ if marked => TICK,
            None => REST,
            Some(left) => Duration::try_from(left)
                .ok()
                .filter(|left| !left.is_zero())
                .map_or(TICK, |left| left.min(REST)),
        }
    }
}
