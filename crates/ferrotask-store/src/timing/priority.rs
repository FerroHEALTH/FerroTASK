// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task's priority as the plan's own expression, evaluated at run time
//! (PROC 2.0.0 draft, "Task priority", rule E29).
//!
//! [`evaluate`] reads, for every open task of an active execution whose
//! item or task definition states a priority, the expression over the
//! values in the task's scope, when the execution settles and when a
//! variable it reads changes. A pinned task is left alone. A value from
//! workflow facts applies at once; a value from a patient-derived variable
//! applies only under a grant on the work plan definition that covers the
//! task, with the `[automation] unattended_clinical` switch on (the
//! governance profile, "Grants on plans"), and is otherwise a `PROPOSAL` of
//! kind `priority`. [`confirmed`] applies a confirmed one. No specification
//! governs the store: our own design.

use ferrotask_engine::automation::class::A2bAction;
use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_engine::lifecycle::{Item, Necessity};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::proposal::{self, Candidate, Prior, Target, Withdrawal};
use ferrotask_engine::priority::{self, Decision};
use jiff::ZonedDateTime;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ended, read_by, task_definitions};
use crate::artefact;
use crate::execution::{self, ExecutionError};
use crate::executor::{ExecutorError, minter};
use crate::moves as store_moves;
use crate::settings as stored_settings;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// Evaluates the priority of every open task of `execution_id` whose
/// expression reads `variable`, or of every one when `variable` is `None`.
///
/// # Errors
///
/// Returns [`ExecutorError::Priority`] for an expression that cannot be
/// evaluated, and another [`ExecutorError`] for a step the engine refuses
/// or a read or write that fails; the caller rolls `tx` back.
pub(crate) async fn evaluate(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    if state.work_plan.record.status != ExecutionStatus::Active || !any_priority(&state) {
        return Ok(());
    }
    let definitions = task_definitions(tx, &[&state.definition]).await?;
    let stored = execution::values(tx, execution_id, recording.subject).await?;
    let mut tasks = Vec::new();
    for (task, row_version) in state.tasks() {
        if ended(&task.state)? || task.priority_pinned == Some(true) {
            continue;
        }
        let Some(item) = ferrotask_engine::phase::plan_item(&state.definition, &task.item_id)
        else {
            continue;
        };
        let Some(expression) = priority::expression(item, &definitions) else {
            continue;
        };
        if let Some(variable) = variable
            && !priority::reads(&state.definition, expression, variable)
                .map_err(|error| ExecutorError::Priority(Box::new(error)))?
        {
            continue;
        }
        let values = read_by(&state, task.parent.as_ref(), &stored);
        let evaluated = priority::evaluate(&state.definition, expression, &values)
            .map_err(|error| ExecutorError::Priority(Box::new(error)))?;
        tasks.push((task.clone(), row_version, evaluated));
    }
    for (task, row_version, evaluated) in tasks {
        let authorisation = match (&evaluated.code, evaluated.basis.origin) {
            (Some(_), Origin::Patient) => authorisation(tx, execution_id, &task.item_id).await?,
            _ => None,
        };
        match priority::decide(&task, &evaluated, authorisation.as_deref()) {
            Decision::Keep => {
                if evaluated.code.is_none() || evaluated.code.as_ref() == task.priority.as_deref() {
                    withdraw(tx, &state, &task, now, recording).await?;
                }
            }
            Decision::Apply {
                code,
                authorisation,
            } => {
                let header = Header::new(now, Attribution::system());
                let header = match authorisation {
                    Some(authorisation) => header.with_authorisation(authorisation),
                    None => header,
                };
                write(
                    tx,
                    execution_id,
                    (&task, row_version),
                    header,
                    Some(code),
                    recording,
                )
                .await?;
                withdraw(tx, &state, &task, now, recording).await?;
            }
            Decision::Propose(code) => {
                propose(
                    tx,
                    &state,
                    &task,
                    code,
                    &evaluated.basis.variables,
                    now,
                    recording,
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// Applies the confirmed `proposal` of kind `priority` as the act of the
/// person `attribution` names: the task takes the proposed priority,
/// unpinned, so its expression keeps applying.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] for a proposal whose target is
/// no task of its execution or that carries no priority, and another
/// [`ExecutorError`] when a write fails.
pub(crate) async fn confirmed(
    tx: &mut Unit<'_>,
    proposal: &Proposal,
    attribution: Attribution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = execution::uuid(&proposal.work_plan_execution)?;
    let state = tx.state(execution_id, recording.keys()).await?;
    let (task, row_version) = state
        .task(&proposal.target)
        .map(|(task, row_version)| (task.clone(), row_version))
        .ok_or(ExecutionError::Inconsistent)?;
    let code = proposal
        .priority
        .as_deref()
        .cloned()
        .ok_or(ExecutionError::Inconsistent)?;
    if task.priority.as_deref() == Some(&code) {
        return Ok(());
    }
    write(
        tx,
        execution_id,
        (&task, row_version),
        Header::new(now, attribution),
        Some(code),
        recording,
    )
    .await
}

/// Whether a task of the execution's plan states a priority or refines a
/// task definition, which may state one, so an execution with neither is
/// not read for it.
fn any_priority(state: &State) -> bool {
    super::conditions::any_plan_item(&state.definition, |item| {
        priority::expression(item, &[]).is_some()
            || ferrotask_engine::perform::definition_ref(item).is_some()
    })
}

/// The identifier of the grant on the execution's work plan definition
/// that authorises a patient-derived priority of the item `item_id`, while
/// the `[automation] unattended_clinical` switch is on; `None` otherwise.
async fn authorisation(
    tx: &mut PgConnection,
    execution_id: Uuid,
    item_id: &str,
) -> Result<Option<String>, ExecutorError> {
    if !switch(tx).await? {
        return Ok(None);
    }
    let artefact: Vec<u8> =
        sqlx::query_scalar("SELECT artefact_hash FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_one(&mut *tx)
            .await?;
    let artefact = <[u8; 32]>::try_from(artefact).map_err(|_bytes| ExecutorError::ContentHash)?;
    let templates = artefact::approved_templates(tx, &artefact)
        .await
        .map_err(|error| ExecutorError::Grant(Box::new(error)))?;
    let held = artefact::grant(tx, &artefact, &templates, None)
        .await
        .map_err(|error| ExecutorError::Grant(Box::new(error)))?;
    // NOTE: the governance profile, "Grants on plans": the grant names the definition's identifier and digest and the tasks it covers.
    Ok(held
        .filter(|grant| {
            grant
                .actions
                .iter()
                .any(|action| action == A2bAction::Priority.name())
                && grant.tasks.iter().any(|task| task == item_id)
        })
        .map(|grant| format!("ferrotask.eu::automation_grant.{}", grant.id)))
}

/// Whether the deployment-wide switch `[automation] unattended_clinical` is
/// on, read inside `tx`; off when no setting is approved.
async fn switch(tx: &mut PgConnection) -> Result<bool, ExecutorError> {
    #[derive(serde::Deserialize)]
    struct Automation {
        #[serde(default)]
        unattended_clinical: bool,
    }
    let row = stored_settings::current_in(tx, "automation")
        .await
        .map_err(|error| ExecutorError::Setting(Box::new(error)))?;
    Ok(match row {
        Some(row) => {
            serde_json::from_str::<Automation>(&row.value)
                .map_err(ExecutorError::SettingValue)?
                .unattended_clinical
        }
        None => false,
    })
}

/// Writes `code` as the priority of `task` at row version `row_version`
/// with its `RECORD_EVENT` under `header`.
async fn write(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    (task, row_version): (&TaskExecution, i64),
    header: Header,
    code: Option<TerminologyCode>,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let (after, event) = priority::set(header, task, code, false)?;
    super::write(
        tx,
        execution_id,
        &[],
        &[(ItemExecution::from(after), Some(row_version))],
        vec![event],
        recording,
    )
    .await?;
    Ok(())
}

/// Proposes `code` as the priority of `task` unless a proposal is pending
/// or one was rejected and no variable of `basis` changed since.
async fn propose(
    tx: &mut Unit<'_>,
    state: &State,
    task: &TaskExecution,
    code: TerminologyCode,
    basis: &[String],
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let prior = super::conditions::proposals::prior(
        tx,
        execution_id,
        (&task.uid, &ProposalKind::Priority, None),
        basis,
        recording,
    )
    .await?;
    if matches!(prior, Prior::Pending | Prior::RejectedBasisUnchanged) {
        return Ok(());
    }
    let made = proposal::propose(
        Candidate {
            uid: minter()?(),
            work_plan_execution: state.work_plan.record.uid.clone(),
            target: task.uid.clone(),
            kind: ProposalKind::Priority,
            source: format!("{}/priority", task.item_id),
            transition: None,
            branch_id: None,
            priority: Some(code),
            arguments: None,
            basis: basis.to_vec(),
        },
        &Target::Task {
            item: Item::Task(state.facts(task)?),
            state: task.state.clone(),
            engine: None,
            necessity: Necessity::Optional,
        },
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

/// Withdraws a pending `priority` proposal on `task`, whose value no longer
/// differs from the task's priority.
async fn withdraw(
    tx: &mut Unit<'_>,
    state: &State,
    task: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    super::conditions::proposals::withdraw(
        tx,
        state,
        &task.uid,
        &ProposalKind::Priority,
        Withdrawal::BasisGone,
        now,
        recording,
    )
    .await
}
