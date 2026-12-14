// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The marks of the task executions due to be decided by the dispatch lane,
//! and what the lane records of a dispatch it does not send
//! (`docs/architecture.md` section 7.6).
//!
//! The store's own trigger marks each task execution that becomes
//! `available`, in the transaction that moves it. The lane takes the marks
//! ([`take`]), drops each it dispatched or that is no system request
//! ([`done`]), and holds one it proposed or refused ([`hold`]) until the
//! runtime settings move past the version it was held under or a context
//! value of its execution changes, which re-arms it. [`propose`] makes the
//! `dispatch` `PROPOSAL` with the arguments frozen (PROC 2.0.0 draft, rule
//! E30), [`confirming`] checks its confirmation before the lane sends it,
//! and [`refuse`] sets the task execution's `dispatch_refusal`. No
//! specification governs the marks: our own design.

use ferrotask_engine::history::{self, Attribution, Header};
use ferrotask_engine::lifecycle::{EngineMove, Item, Necessity};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::proposal::{self, Candidate, Decided, Prior, Target, Withdrawal};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::choice::Deciding;
use crate::dispatch::{CallInputs, Prepared};
use crate::execution::Stored;
use crate::executor::{ExecutorError, minter};
use crate::halt::{self, HaltError};
use crate::transition::Recording;
use crate::unit::Unit;

/// One mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// The task execution.
    pub task: Uuid,
    /// Its work plan execution.
    pub execution_id: Uuid,
    /// The execution's subject key, when its records are sealed.
    pub key_id: Option<Uuid>,
}

/// A mark step that failed; its transaction commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DueError {
    /// The halts in force could not be read.
    #[error(transparent)]
    Halts(#[from] HaltError),
    /// A statement failed.
    #[error("a dispatch mark statement failed")]
    Store(#[from] sqlx::Error),
}

/// Takes up to `limit` marks, oldest first, locked for the rest of `tx`.
///
/// No other replica takes a locked mark. It takes every mark not held, and
/// every held mark once the settings are past the version `settings` it was
/// held under.
///
/// A mark is left while the global halt or a halt of its execution's
/// artefact is set, and while its execution is suspended, as a due hold is
/// (`moves::due_holds`).
///
/// # Errors
///
/// Returns [`DueError::Halts`] when the halts cannot be read and
/// [`DueError::Store`] when the read fails.
pub async fn take(tx: &mut PgConnection, settings: i64, limit: i64) -> Result<Vec<Due>, DueError> {
    let halts = halt::in_force(&mut *tx).await?;
    if halts.all() {
        return Ok(Vec::new());
    }
    let halted: Vec<Vec<u8>> = halts.artefacts.iter().map(|hash| hash.to_vec()).collect();
    let rows: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT d.item_execution_id, i.execution_id, p.key_id FROM dispatch_due d \
         JOIN item_execution i ON i.item_execution_id = d.item_execution_id \
         JOIN work_plan_execution p ON p.execution_id = i.execution_id \
         WHERE (d.held_version IS NULL OR d.held_version < $1) \
           AND p.status <> 'suspended' AND NOT p.artefact_hash = ANY($2) \
         ORDER BY d.marked_at, d.item_execution_id LIMIT $3 FOR UPDATE OF d SKIP LOCKED",
    )
    .bind(settings)
    .bind(halted)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(task, execution_id, key_id)| Due {
            task,
            execution_id,
            key_id,
        })
        .collect())
}

/// Drops the mark of `task`, inside `tx`.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn done(tx: &mut PgConnection, task: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM dispatch_due WHERE item_execution_id = $1")
        .bind(task)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Holds the mark of `task` under the settings version `settings`, inside
/// `tx`.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn hold(tx: &mut PgConnection, task: Uuid, settings: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE dispatch_due SET held_version = $2 WHERE item_execution_id = $1")
        .bind(task)
        .bind(settings)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Proposes `prepared`'s dispatch with the arguments of `inputs` frozen,
/// unless a proposal for it is pending or one was rejected and no variable
/// of its basis changed since.
///
/// # Errors
///
/// Returns the [`ExecutorError`] of a read or write that fails, or of a
/// proposal the engine refuses.
pub async fn propose(
    pool: &PgPool,
    prepared: &Prepared,
    inputs: &CallInputs,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(prepared.execution_id, recording.subject).await?;
    let task = &prepared.task;
    let basis: Vec<String> = inputs.arguments.basis.iter().cloned().collect();
    let prior = crate::timing::conditions::proposals::prior(
        &mut unit,
        prepared.execution_id,
        (&task.uid, &ProposalKind::Dispatch, None),
        &basis,
        recording,
    )
    .await?;
    if matches!(prior, Prior::Pending | Prior::RejectedBasisUnchanged) {
        return Ok(());
    }
    let (transition, engine) = if prepared.dispatchable.blocking() {
        (TaskTransition::Commence, EngineMove::BlockingDispatch)
    } else {
        (TaskTransition::Complete, EngineMove::NonBlockingDispatch)
    };
    let made = proposal::propose(
        Candidate {
            uid: minter()?(),
            work_plan_execution: state.work_plan.record.uid.clone(),
            target: task.uid.clone(),
            kind: ProposalKind::Dispatch,
            source: format!("{}/call", task.item_id),
            transition: Some(transition),
            branch_id: None,
            priority: None,
            arguments: Some(inputs.arguments.parameters.clone()),
            basis,
        },
        &Target::Task {
            item: Item::Task(state.facts(task)?),
            state: task.state.clone(),
            engine: Some(engine),
            necessity: Necessity::Optional,
        },
        prior,
        Stamp { sequence: 0, now },
    )
    .map_err(ExecutorError::Proposal)?;
    crate::moves::propose(
        &mut unit,
        prepared.execution_id,
        &made.proposal,
        recording,
        vec![made.event],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    tx.commit().await?;
    Ok(())
}

/// Checks `confirm_move` of a `dispatch` proposal, storing nothing: the
/// proposal as read and its confirmation, which the dispatch lane records
/// with the dispatch it sends ([`crate::dispatch::sent`]).
///
/// # Errors
///
/// As [`crate::choice::confirm`].
pub async fn confirming(
    pool: &PgPool,
    deciding: Deciding<'_>,
    recording: Recording<'_>,
) -> Result<(Stored<Proposal>, Decided), ExecutorError> {
    let mut tx = pool.begin().await?;
    let (stored, target, _) =
        crate::choice::read_proposal(&mut Unit::new(&mut tx), &deciding, recording).await?;
    let decided = proposal::confirm(
        &stored.record,
        deciding.decider,
        deciding.actor.clone(),
        &target,
        Stamp {
            sequence: 0,
            now: deciding.now,
        },
    )
    .map_err(ExecutorError::Proposal)?;
    Ok((stored, decided))
}

/// Sets `refusal` as the `dispatch_refusal` of `prepared`'s task.
///
/// The task's `RECORD_EVENT` is written unless the task already shows the
/// refusal, and a pending `dispatch` proposal of the task, whose move the
/// policy no longer gives, is withdrawn.
///
/// # Errors
///
/// Returns the [`ExecutorError`] of a write that fails or of a task that
/// changed since [`crate::dispatch::prepare`] read it.
pub async fn refuse(
    pool: &PgPool,
    prepared: &Prepared,
    refusal: DvCodedText,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let before = &prepared.task;
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(prepared.execution_id, recording.subject).await?;
    crate::timing::conditions::proposals::withdraw(
        &mut unit,
        &state,
        &before.uid,
        &ProposalKind::Dispatch,
        Withdrawal::BasisGone,
        now,
        recording,
    )
    .await?;
    if before.dispatch_refusal.as_deref() != Some(&refusal) {
        let mut after = before.clone();
        after.dispatch_refusal = Some(Box::new(refusal));
        let event = history::changed(Header::new(now, Attribution::system()), before, &after)?;
        crate::timing::write(
            &mut unit,
            prepared.execution_id,
            &[],
            &[(ItemExecution::from(after), Some(prepared.row_version))],
            vec![event],
            recording,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
