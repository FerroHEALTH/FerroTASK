// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers of one work plan execution recomputed from its state after a
//! restore (`docs/architecture.md` section 25.1, step 5, with sections 7.5
//! and 8.3).
//!
//! The restored `timer` rows are not trusted. [`execution()`] reads the
//! execution's definition, its live scopes, the task plan and item
//! executions they belong to, and the instant each item was reached from
//! its creation event, derives their timers with
//! [`ferrotask_engine::arm::rederive`], the computation activation arms
//! with, and puts them in place of every unfired, unclaimed timer of the
//! execution with [`timer::rearm`], beside the timer that ends each
//! deferred sequential repeat in the live scope enclosing its ended
//! iteration and the lapse timer of each claim on a task still
//! `available`. A record whose scope is left holds no timer, so none of a
//! scope left in the lost window is armed again, and the claim holds every
//! timer while the store is in safe mode. No specification governs this:
//! our own design.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_engine::arm::{self, ArmError, LiveItem, Slot, Timeline};
use ferrotask_engine::history as event_history;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::appointment::Booked;
use crate::artefact::ArtefactError;
use crate::execution::{self, ExecutionError};
use crate::history::{self, BODY_COLUMN};
use crate::keys::Keys;
use crate::scope::{self, ScopeError, ScopeId, ScopeKind};
use crate::seal::SealError;
use crate::timer::{self, NewTimer, TimerError};
use crate::unit::Unit;

/// The event kind whose `time` is the instant an item was reached.
const CREATED: &str = "RECORD_EVENT";

/// A recomputation that failed; its transaction commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RearmError {
    /// A statement failed.
    #[error("a rearm statement failed")]
    Store(#[from] sqlx::Error),
    /// An execution record could not be read.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    /// The scopes could not be read.
    #[error(transparent)]
    Scope(#[from] ScopeError),
    /// The definition the execution runs does not read.
    #[error("the definition of execution {0} does not read")]
    Definition(Uuid, #[source] ArtefactError),
    /// A creation event does not read.
    #[error("a creation event of execution {0} does not read")]
    Event(Uuid, #[source] serde_json::Error),
    /// A sealed creation event names another key than the execution's.
    #[error("a creation event of execution {0} is sealed under another key")]
    Unsealed(Uuid),
    /// A sealed creation event does not open.
    #[error("a creation event does not open")]
    Seal(#[from] SealError),
    /// A live item execution has no creation event to give its reach.
    #[error("the live item execution {0} has no creation event")]
    Unreached(Uuid),
    /// A timer could not be computed.
    #[error("a timer of execution {0} could not be computed")]
    Arm(Uuid, #[source] ArmError),
    /// A timer could not be armed.
    #[error(transparent)]
    Timer(#[from] TimerError),
    /// The execution's state, or a timer that ends a deferred sequential
    /// repeat, could not be read.
    #[error("the state of execution {0} could not be read")]
    State(Uuid, #[source] Box<crate::executor::ExecutorError>),
    /// The lapse timers of the execution's claims could not be read.
    #[error("the claim lapse timers of execution {0} could not be read")]
    Lapse(Uuid, #[source] Box<crate::executor::ExecutorError>),
    /// The scope of an event choice group's branch could not be found or
    /// opened.
    #[error("the scope of an event choice branch could not be opened")]
    Branch(#[source] Box<crate::executor::ExecutorError>),
}

/// What a derivation does with a timer whose key a claimed or fired timer
/// holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The derivation is refused, as a restore refuses it.
    Refused,
    /// The claimed or fired timer is kept and the derived one dropped, as
    /// an appointment that moved or was cancelled keeps it (PROC 2.0.0
    /// draft, rule E21).
    Kept,
}

/// Recomputes the timers of `execution_id` and returns how many it armed.
///
/// They are derived from its state in `tx`, its sealed records opened with
/// `key`; a timer whose key a claimed or fired one holds is refused or
/// dropped as `held` says.
///
/// # Errors
///
/// Returns [`RearmError`] when a read fails, a record or event does not
/// open or read, a live item has no creation event, a timer does not
/// compute, or a scope is left before the arm commits.
pub async fn execution(
    tx: &mut PgConnection,
    execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
    held: Held,
) -> Result<usize, RearmError> {
    let keys = keys.into();
    let tx = &mut Unit::new(tx);
    let read = |error| RearmError::State(execution_id, Box::new(error));
    let live = live_scopes(tx, execution_id).await?;
    let deferrals = crate::timing::deferral_timers(tx, execution_id, keys)
        .await
        .map_err(read)?;
    let mut rows: Vec<(ScopeId, String, jiff::Timestamp, String)> = deferrals
        .iter()
        .map(|(scope, record, timer)| {
            (*scope, timer.slot.to_string(), timer.due, timer.key(record))
        })
        .collect();
    let state = tx.state(execution_id, keys).await.map_err(read)?;
    let mut plans = Vec::new();
    for stored in &state.plans {
        if live.contains_key(&execution::uuid(&stored.record.uid)?) {
            plans.push(stored.record.clone());
        }
    }
    let mut items = Vec::new();
    let mut claimed = Vec::new();
    for stored in &state.items {
        let uid = execution::uuid(item_uid(&stored.record))?;
        if live.contains_key(&uid) {
            if let ItemExecution::TaskExecution(task) = &stored.record
                && task.state == TaskState::Available
                && task.owner.is_some()
            {
                claimed.push(uid);
            }
            items.push(&stored.record);
        }
    }
    rows.extend(
        crate::allocation::live_lapses(tx, execution_id, &claimed)
            .await
            .map_err(|error| RearmError::Lapse(execution_id, Box::new(error)))?,
    );
    if plans.is_empty() && items.is_empty() {
        return put(tx, execution_id, rows, held).await;
    }
    let reached = reached(tx, execution_id, keys).await?;
    let live_items = items
        .iter()
        .map(|&record| {
            let uid = execution::uuid(item_uid(record))?;
            let reached = *reached.get(&uid).ok_or(RearmError::Unreached(uid))?;
            Ok(LiveItem { record, reached })
        })
        .collect::<Result<Vec<_>, RearmError>>()?;
    let timeline = Timeline::of(&state.work_plan.record)
        .map_err(|error| RearmError::Arm(execution_id, error))?;
    let booked = Booked::read(tx, execution_id, &state.definition, keys.subject()).await?;
    let armed = arm::rederive(&state.definition, &plans, &live_items, &timeline, &booked)
        .map_err(|error| RearmError::Arm(execution_id, error))?;
    for record in &armed {
        let uid = execution::uuid(&record.record)?;
        let own = *live.get(&uid).ok_or(ExecutionError::Inconsistent)?;
        for timer in &record.timers {
            let scope = match timer.slot {
                Slot::Branch(_) => crate::arming::timer_scope(tx, execution_id, record, timer)
                    .await
                    .map_err(|error| RearmError::Branch(Box::new(error)))?,
                _ => own,
            };
            rows.push((
                scope,
                timer.slot.to_string(),
                timer.due,
                timer.key(&record.record),
            ));
        }
    }
    put(tx, execution_id, rows, held).await
}

/// Puts the timers `rows` in place of every unfired, unclaimed timer of
/// `execution_id`, dropping, when `held` keeps them, each one whose key a
/// claimed or fired timer holds.
async fn put(
    tx: &mut PgConnection,
    execution_id: Uuid,
    mut rows: Vec<(ScopeId, String, jiff::Timestamp, String)>,
    held: Held,
) -> Result<usize, RearmError> {
    if held == Held::Kept {
        let taken: Vec<String> = sqlx::query_scalar(
            "SELECT idempotency_key FROM timer WHERE execution_id = $1 AND disarmed_at IS NULL \
             AND (fired_at IS NOT NULL OR claimed_at IS NOT NULL)",
        )
        .bind(execution_id)
        .fetch_all(&mut *tx)
        .await?;
        rows.retain(|(_, _, _, key)| !taken.contains(key));
    }
    Ok(
        timer::rearm(tx, execution_id, &new_timers(execution_id, &rows))
            .await?
            .len(),
    )
}

/// The timers `rows` name, each by its scope, kind, due instant and key.
fn new_timers(
    execution_id: Uuid,
    rows: &[(ScopeId, String, jiff::Timestamp, String)],
) -> Vec<NewTimer<'_>> {
    rows.iter()
        .map(|(scope, kind, due_at, idempotency_key)| NewTimer {
            execution_id,
            scope: *scope,
            kind,
            due_at: *due_at,
            rule: None,
            idempotency_key,
        })
        .collect()
}

/// The live scope of each task plan, group and task execution of
/// `execution_id`, by the record's uid.
async fn live_scopes(
    tx: &mut PgConnection,
    execution_id: Uuid,
) -> Result<BTreeMap<Uuid, ScopeId>, ScopeError> {
    Ok(scope::scopes(tx, execution_id)
        .await?
        .into_iter()
        .filter(|row| {
            row.left_at_seq.is_none()
                && matches!(
                    row.kind,
                    ScopeKind::TaskPlan | ScopeKind::Group | ScopeKind::TaskExecution
                )
        })
        .map(|row| (row.record, row.id))
        .collect())
}

fn item_uid(item: &ItemExecution) -> &HierObjectId {
    match item {
        ItemExecution::GroupExecution(group) => &group.uid,
        ItemExecution::TaskExecution(task) => &task.uid,
    }
}

/// The definition `execution_id` runs, parsed once per content hash.
pub(crate) async fn definition(
    tx: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Arc<WorkPlan>, RearmError> {
    crate::library::work_plan_of(tx, execution_id)
        .await
        .map_err(|error| RearmError::Definition(execution_id, error))?
        .map(|(_, plan)| plan)
        .ok_or(RearmError::Execution(ExecutionError::Unknown))
}

/// The instant each item execution of `execution_id` was reached, by uid.
pub(crate) async fn reached(
    tx: &mut PgConnection,
    execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
) -> Result<BTreeMap<Uuid, jiff::Timestamp>, RearmError> {
    let rows: Vec<(Option<Uuid>, Option<String>, Vec<u8>)> = sqlx::query_as(
        "SELECT key_id, seal_algorithm, body FROM history \
         WHERE instance_id = $1 AND event_kind = $2 ORDER BY seq",
    )
    .bind(execution_id)
    .bind(CREATED)
    .fetch_all(&mut *tx)
    .await?;
    let sealed: Vec<Uuid> = rows.iter().filter_map(|(key_id, _, _)| *key_id).collect();
    let opened = keys.into().open(tx, sealed.iter().copied()).await?;
    let erased = crate::subject::erased(&mut *tx, &sealed)
        .await
        .map_err(ExecutionError::from)?;
    let mut reached = BTreeMap::new();
    for (key_id, algorithm, body) in rows {
        let event = match (key_id, algorithm) {
            // NOTE: docs/architecture.md section 8.5: an erased subject's item is a tombstone, which is never live, so its reach is not needed.
            (Some(key_id), Some(_)) if erased.contains(&key_id) => continue,
            (Some(key_id), Some(algorithm)) => {
                let key = opened
                    .get(Some(key_id))
                    .ok_or(RearmError::Unsealed(execution_id))?;
                history::decode(CREATED, &key.open(BODY_COLUMN, &algorithm, &body)?)
            }
            _ => history::decode(CREATED, &body),
        }
        .map_err(|error| RearmError::Event(execution_id, error))?;
        // NOTE: PROC 2.0.0 draft, "History model", rule 5: an item execution is created by the event whose change carries every attribute, its plan_execution among them.
        if let Some(event) = event
            && let Some(target) = event_history::read::target(&event)
            && event_history::read::change(&event).is_some_and(|change| {
                change.contains_key("plan_execution") && change.contains_key("item_id")
            })
        {
            let at = arm::instant(event_history::read::time(&event))
                .map_err(|error| RearmError::Arm(execution_id, error))?;
            reached.entry(execution::uuid(target)?).or_insert(at);
        }
    }
    Ok(reached)
}
