// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task transition or allocation in one transaction (`docs/architecture.md`
//! section 8.2).
//!
//! [`apply`] reads the task row, hands it to the caller's decision (the
//! verb against the transition table and the automation policy, or an
//! allocation operation, which the engine owns), writes the new state and
//! owner with the row version compared, and appends the change's events to
//! the work plan execution's history, all in one transaction: a state
//! change is recorded by its `TASK_TRANSITION_EVENT` (the PROC 2.0.0
//! draft's rule H1). A concurrent change of the same task loses the version
//! comparison and is refused with [`TransitionError::Conflict`], so a
//! change is applied once and two replicas never both claim one task. No
//! specification governs this: our own design.

use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgPool;
use uuid::Uuid;

use crate::history::{self, EventTarget, Head, HistoryError};
use crate::seal::SubjectKey;

/// A task of one instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskKey<'a> {
    /// The plan instance.
    pub instance_id: Uuid,
    /// The task's path in the plan.
    pub task_path: &'a str,
}

/// A task row as the transition reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskRow {
    /// The lifecycle state.
    pub lifecycle_state: String,
    /// The party that claimed or was assigned the task.
    pub owner: Option<PartyProxy>,
    /// The row version.
    pub row_version: i64,
}

/// Builds one history event for the sequence number the history gives it.
pub type Build = Box<dyn FnOnce(i64) -> ExecutionEvent + Send>;

/// What the caller's decision writes: the new state and owner and the
/// builders of their history events, appended in order.
pub struct Step {
    /// The lifecycle state the change reaches.
    pub lifecycle_state: String,
    /// The task's owner after the change.
    pub owner: Option<PartyProxy>,
    /// The change's events, at least one; a state change among them as its
    /// `TASK_TRANSITION_EVENT`.
    pub events: Vec<Build>,
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Step")
            .field("lifecycle_state", &self.lifecycle_state)
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

/// How the history records a transition: the data category and the
/// subject's key that seals an event naming an EHR.
#[derive(Clone, Copy)]
pub struct Recording<'a> {
    /// The data category the event's retention follows.
    pub data_category: &'a str,
    /// The subject's key.
    pub subject: Option<&'a SubjectKey>,
}

impl std::fmt::Debug for Recording<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("data_category", &self.data_category)
            .field("sealed", &self.subject.is_some())
            .finish()
    }
}

/// A transition that committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// The task row's new version.
    pub row_version: i64,
    /// The history head the last event made.
    pub head: Head,
}

/// A transition that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransitionError<E: std::error::Error + 'static> {
    /// The task does not exist.
    #[error("the task does not exist")]
    NotFound,
    /// The task's row version is not the one the transition expected: a
    /// concurrent transition committed first.
    #[error("the task changed under the transition")]
    Conflict {
        /// The row version the transition expected.
        expected: i64,
    },
    /// The caller's decision refused the transition.
    #[error("the transition was refused")]
    Refused(#[source] E),
    /// The decision returned no history event.
    #[error("the transition has no history event")]
    Unrecorded,
    /// The stored owner is no `PARTY_PROXY`, or the new one cannot be
    /// encoded.
    #[error("the task's owner is not a PARTY_PROXY")]
    Owner(#[source] serde_json::Error),
    /// The history append failed.
    #[error("the transition's history record was not written")]
    History(#[source] HistoryError),
    /// A state change has no `TASK_TRANSITION_EVENT` from the row's state to
    /// the step's, or an unchanged state has one.
    #[error("the transition's events do not record the move")]
    Mismatch,
    /// A statement failed.
    #[error("a transition statement failed")]
    Store(#[source] sqlx::Error),
}

/// Applies a transition of `task` that expects the row version `expected`,
/// with the step `decide` returns for the row it reads.
///
/// # Errors
///
/// Returns [`TransitionError::NotFound`] for no such task,
/// [`TransitionError::Unrecorded`] for a step with no event,
/// [`TransitionError::Owner`] for an owner that is no `PARTY_PROXY`,
/// [`TransitionError::Mismatch`] when the events do not record the move,
/// [`TransitionError::Conflict`] when the row version is not `expected` or
/// a concurrent transition commits first, [`TransitionError::Refused`]
/// with the decision's error, and [`TransitionError::History`] or
/// [`TransitionError::Store`] when a write fails. Nothing is stored unless
/// the transition commits.
pub async fn apply<E, F>(
    pool: &PgPool,
    task: TaskKey<'_>,
    expected: i64,
    recording: Recording<'_>,
    decide: F,
) -> Result<Applied, TransitionError<E>>
where
    E: std::error::Error + 'static,
    F: FnOnce(&TaskRow) -> Result<Step, E>,
{
    let mut tx = pool.begin().await.map_err(TransitionError::Store)?;
    let row: Option<(String, Option<String>, i64)> = sqlx::query_as(
        "SELECT lifecycle_state, owner::text, row_version FROM task_state \
         WHERE instance_id = $1 AND task_path = $2",
    )
    .bind(task.instance_id)
    .bind(task.task_path)
    .fetch_optional(&mut *tx)
    .await
    .map_err(TransitionError::Store)?;
    let Some((lifecycle_state, owner, row_version)) = row else {
        return Err(TransitionError::NotFound);
    };
    if row_version != expected {
        return Err(TransitionError::Conflict { expected });
    }
    let owner = owner
        .map(|owner| serde_json::from_str(&owner))
        .transpose()
        .map_err(TransitionError::Owner)?;
    let row = TaskRow {
        lifecycle_state,
        owner,
        row_version,
    };
    let step = decide(&row).map_err(TransitionError::Refused)?;
    let owner = step
        .owner
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(TransitionError::Owner)?;
    let next = expected
        .checked_add(1)
        .ok_or(TransitionError::Conflict { expected })?;
    let updated = sqlx::query(
        "UPDATE task_state SET lifecycle_state = $1, owner = $6::jsonb, row_version = $2 \
         WHERE instance_id = $3 AND task_path = $4 AND row_version = $5",
    )
    .bind(&step.lifecycle_state)
    .bind(next)
    .bind(task.instance_id)
    .bind(task.task_path)
    .bind(expected)
    .bind(owner)
    .execute(&mut *tx)
    .await
    .map_err(TransitionError::Store)?;
    if updated.rows_affected() != 1 {
        return Err(TransitionError::Conflict { expected });
    }
    let target = EventTarget {
        instance_id: task.instance_id,
        data_category: recording.data_category,
        subject: recording.subject,
    };
    let mut head = None;
    let mut moves = 0usize;
    for build in step.events {
        let (appended, event) = history::append_event(&mut tx, target, build)
            .await
            .map_err(TransitionError::History)?;
        match records(&event, &row.lifecycle_state, &step.lifecycle_state) {
            Recorded::Move => moves = moves.saturating_add(1),
            Recorded::Other => {}
            Recorded::OtherMove => return Err(TransitionError::Mismatch),
        }
        head = Some(appended);
    }
    let head = head.ok_or(TransitionError::Unrecorded)?;
    let changed = row.lifecycle_state != step.lifecycle_state;
    if moves != usize::from(changed) {
        return Err(TransitionError::Mismatch);
    }
    tx.commit().await.map_err(TransitionError::Store)?;
    Ok(Applied {
        row_version: next,
        head,
    })
}

/// What an appended event records of the step's move.
enum Recorded {
    /// The `TASK_TRANSITION_EVENT` of the move from the row's state to the
    /// step's.
    Move,
    /// A `TASK_TRANSITION_EVENT` of another move.
    OtherMove,
    /// An event of another class.
    Other,
}

/// Classifies `event` against the move from `from` to `to`.
fn records(event: &ExecutionEvent, from: &str, to: &str) -> Recorded {
    let ExecutionEvent::TaskTransitionEvent(transition) = event else {
        return Recorded::Other;
    };
    let TaskTransitionEvent::TaskTransitionEvent(data) = transition.as_ref() else {
        return Recorded::OtherMove;
    };
    let same = data.from_state.as_ref().map(TaskState::as_str) == Some(from)
        && data.to_state.as_str() == to
        && from != to;
    if same {
        Recorded::Move
    } else {
        Recorded::OtherMove
    }
}
