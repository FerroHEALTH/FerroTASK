// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine moves a condition gives: decided at once or proposed by the
//! confirmation rule, a pending proposal withdrawn when its basis goes, and
//! the proposals of ended records withdrawn (PROC 2.0.0 draft, "Engine
//! moves and the never-list").

use ferrotask_engine::condition::armed::Basis;
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::confirmation::{self, Effect};
use ferrotask_engine::moves::proposal::{self, Candidate, Prior, Target, Withdrawal};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use sqlx::PgConnection;
use uuid::Uuid;

use super::open;
use crate::execution::{self, ExecutionError};
use crate::executor::{ExecutorError, minter};
use crate::moves as store_moves;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// One engine move a condition gives.
pub(super) struct Move<'a> {
    pub(super) target: &'a HierObjectId,
    pub(super) kind: ProposalKind,
    pub(super) source: String,
    pub(super) policy: &'a ConfirmationPolicy,
}

/// Decides the move `step` when the condition gives it (`gives`): returns
/// `true` when it takes effect at once, after proposing it when the
/// confirmation rule asks for that; withdraws a pending proposal of the
/// move when the condition no longer gives it.
pub(super) async fn decide(
    tx: &mut Unit<'_>,
    state: &State,
    step: Move<'_>,
    gives: bool,
    basis: &Basis,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<bool, ExecutorError> {
    if !gives {
        withdraw(
            tx,
            state,
            step.target,
            &step.kind,
            Withdrawal::BasisGone,
            now,
            recording,
        )
        .await?;
        return Ok(false);
    }
    let effect = confirmation::effect(step.policy, basis.origin)
        .map_err(|error| ExecutorError::Confirmation(Box::new(error)))?;
    match effect {
        Effect::AtOnce => Ok(true),
        Effect::Propose => {
            propose(
                tx,
                state,
                Proposing {
                    target: step.target,
                    kind: step.kind,
                    source: step.source,
                    transition: None,
                    branch_id: None,
                    priority: None,
                    arguments: None,
                    on: Target::Scope,
                    basis: &basis.variables,
                },
                now,
                recording,
            )
            .await?;
            Ok(false)
        }
    }
}

/// A proposal to make.
pub(crate) struct Proposing<'a> {
    pub(crate) target: &'a HierObjectId,
    pub(crate) kind: ProposalKind,
    pub(crate) source: String,
    pub(crate) transition: Option<TaskTransition>,
    pub(crate) branch_id: Option<String>,
    pub(crate) priority: Option<TerminologyCode>,
    pub(crate) arguments: Option<Vec<ParameterValue>>,
    /// The target as the engine checks the move against it.
    pub(crate) on: Target,
    pub(crate) basis: &'a [String],
}

/// Proposes a move unless one is pending or the same move was rejected and
/// no variable of its basis changed since, with the results its basis
/// was set from: the one path every proposal is made by.
///
/// # Errors
///
/// Returns the [`ExecutorError`] of a read or write that fails, or of a
/// proposal the engine refuses.
pub(crate) async fn propose(
    tx: &mut PgConnection,
    state: &State,
    proposing: Proposing<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let prior = prior(
        tx,
        execution_id,
        (
            proposing.target,
            &proposing.kind,
            proposing.branch_id.as_deref(),
        ),
        proposing.basis,
        recording,
    )
    .await?;
    if matches!(prior, Prior::Pending | Prior::RejectedBasisUnchanged) {
        return Ok(());
    }
    let values = execution::values(tx, execution_id, recording.subject).await?;
    let made = proposal::propose(
        Candidate {
            uid: minter()?(),
            work_plan_execution: state.work_plan.record.uid.clone(),
            target: proposing.target.clone(),
            kind: proposing.kind,
            source: proposing.source,
            transition: proposing.transition,
            branch_id: proposing.branch_id,
            priority: proposing.priority,
            arguments: proposing.arguments,
            basis: proposing.basis.to_vec(),
            results: proposal::results(
                &state.definition,
                &state.task_definitions,
                proposing.basis,
                &values,
            ),
        },
        &proposing.on,
        prior,
        Stamp { sequence: 0, now },
    )
    .map_err(ExecutorError::Proposal)?;
    store_moves::propose(
        tx,
        execution_id,
        &made.proposal,
        recording,
        vec![made.event],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(())
}

/// The latest earlier proposal of `kind` on `target`, for the branch
/// `branch` of a choice: pending, rejected with a variable of its `basis`
/// changed since, or rejected with none changed.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when a read fails.
pub(crate) async fn prior(
    tx: &mut PgConnection,
    execution_id: Uuid,
    (target, kind, branch): (&HierObjectId, &ProposalKind, Option<&str>),
    basis: &[String],
    recording: Recording<'_>,
) -> Result<Prior, ExecutorError> {
    let latest: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT proposal_state, record -> 'decided_time' ->> 'value' FROM proposal \
         WHERE execution_id = $1 AND target = $2 AND record ->> 'kind' = $3 \
         AND ($4::text IS NULL OR record ->> 'branch_id' = $4) \
         ORDER BY record -> 'created_time' ->> 'value' DESC, proposal_id DESC LIMIT 1",
    )
    .bind(execution_id)
    .bind(target.value())
    .bind(kind.as_str())
    .bind(branch)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((proposal_state, decided)) = latest else {
        return Ok(Prior::None);
    };
    match proposal_state.as_str() {
        "pending" => Ok(Prior::Pending),
        "rejected" => {
            let decided = decided.unwrap_or_default();
            let values = execution::values(tx, execution_id, recording.subject).await?;
            // NOTE: PROC 2.0.0 draft, PROPOSAL: a rejected proposal is not made again until a variable of its basis changes.
            let changed = values.iter().any(|value| {
                basis.contains(&value.variable) && value.as_of.value.as_str() > decided.as_str()
            });
            Ok(if changed {
                Prior::RejectedBasisChanged
            } else {
                Prior::RejectedBasisUnchanged
            })
        }
        _ => Ok(Prior::None),
    }
}

/// Withdraws each pending proposal of `kind` on `target` for `why`.
pub(crate) async fn withdraw(
    tx: &mut Unit<'_>,
    state: &State,
    target: &HierObjectId,
    kind: &ProposalKind,
    why: Withdrawal,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let pending = store_moves::pending(tx, state.work_plan.execution_id, target.value())
        .await
        .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    for stored in pending {
        if &stored.record.kind != kind {
            continue;
        }
        end(tx, &stored.record, stored.row_version, why, now, recording).await?;
    }
    Ok(())
}

/// Withdraws `proposal` at row version `expected` for `why`.
async fn end(
    tx: &mut Unit<'_>,
    proposal: &Proposal,
    expected: i64,
    why: Withdrawal,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let withdrawn = proposal::withdraw(proposal, why, Stamp { sequence: 0, now })
        .map_err(ExecutorError::Proposal)?;
    store_moves::decide(
        tx,
        &withdrawn.proposal,
        expected,
        recording,
        vec![withdrawn.event],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(())
}

/// Withdraws every pending proposal of `execution_id` whose target ended
/// (`PROPOSAL`: "or when its target ends").
pub(super) async fn withdraw_ended(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let targets: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT target FROM proposal \
         WHERE execution_id = $1 AND proposal_state = 'pending' ORDER BY target",
    )
    .bind(execution_id)
    .fetch_all(&mut **tx)
    .await?;
    if targets.is_empty() {
        return Ok(());
    }
    let state = tx.state(execution_id, recording.keys()).await?;
    for target in targets {
        let uid: Uuid = target.parse().map_err(|source| ExecutionError::Uid {
            uid: target.clone(),
            source,
        })?;
        let gone = match state.record(uid) {
            None => true,
            Some(record) => !open(&record)?,
        };
        if !gone {
            continue;
        }
        let pending = store_moves::pending(tx, execution_id, &target)
            .await
            .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
        for stored in pending {
            end(
                tx,
                &stored.record,
                stored.row_version,
                Withdrawal::TargetEnded,
                now,
                recording,
            )
            .await?;
        }
    }
    Ok(())
}
