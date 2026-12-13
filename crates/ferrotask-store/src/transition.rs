// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task transition or allocation in one transaction (`docs/architecture.md`
//! section 8.2).
//!
//! [`apply`] reads the item execution, hands it to the caller's decision
//! (the verb against the transition table and the automation policy, or an
//! allocation operation, which the engine owns), writes the record as it
//! becomes with the row version compared, and appends the change's events
//! to the work plan execution's history, all in one transaction: a state
//! change is recorded by its `TASK_TRANSITION_EVENT` (the PROC 2.0.0
//! draft's rule H1). A concurrent change of the same task loses the version
//! comparison and is refused with [`TransitionError::Conflict`], so a
//! change is applied once and two replicas never both claim one task. No
//! specification governs this: our own design.

use ferrotask_engine::history::Pending;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgPool;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Stored, Write};
use crate::history::Head;
use crate::keys::Keys;
use crate::seal::SubjectKey;
use crate::subject::Keyring;

/// What the caller's decision writes: the item execution as it becomes and
/// the events that record the change, appended in order.
#[derive(Debug)]
pub struct Step {
    /// The item execution after the change.
    pub record: ItemExecution,
    /// The change's events, at least one; a state change among them as its
    /// `TASK_TRANSITION_EVENT`.
    pub events: Vec<Pending>,
}

/// How the history records a transition: the data category, the
/// subject's key that seals an event naming an EHR, and the service
/// identity a record FerroTASK creates on its own is attributed to.
#[derive(Clone, Copy)]
pub struct Recording<'a> {
    /// The data category the event's retention follows.
    pub data_category: &'a str,
    /// The subject's key.
    pub subject: Option<&'a SubjectKey>,
    /// The OAuth 2.0 `client_id` of FerroTASK's service identity, which
    /// names a record the engine creates on its own, such as a sequential
    /// repeat's next iteration; `None` when no service identity is
    /// configured, and a step that would create one is then refused.
    pub service: Option<&'a str>,
    /// The keyring that opens or makes a group execution's patient keys;
    /// `None` where every record is the subject's.
    pub keyring: Option<&'a Keyring>,
}

impl<'a> Recording<'a> {
    /// The keys a read in this operation opens sealed records with.
    #[must_use]
    pub fn keys(&self) -> Keys<'a> {
        Keys::new(self.subject, self.keyring)
    }
}

impl std::fmt::Debug for Recording<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("data_category", &self.data_category)
            .field("sealed", &self.subject.is_some())
            .field("service", &self.service)
            .field("keyring", &self.keyring.is_some())
            .finish()
    }
}

/// A transition that committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// The item execution row's new version.
    pub row_version: i64,
    /// The history head the last event made.
    pub head: Head,
    /// The sequence of the move's own `TASK_TRANSITION_EVENT`.
    pub event: i64,
}

/// A transition that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransitionError<E: std::error::Error + 'static> {
    /// The item execution does not exist.
    #[error("the item execution does not exist")]
    NotFound,
    /// The row version is not the one the transition expected: a
    /// concurrent transition committed first.
    #[error("the item execution changed under the transition")]
    Conflict {
        /// The row version the transition expected.
        expected: i64,
    },
    /// The caller's decision refused the transition.
    #[error("the transition was refused")]
    Refused(#[source] E),
    /// The change or its events could not be stored: no event, events that
    /// do not record the move, a record that cannot be sealed, or a failed
    /// history append.
    #[error("the transition was not stored")]
    Write(#[source] ExecutionError),
    /// A statement failed.
    #[error("a transition statement failed")]
    Store(#[source] sqlx::Error),
}

/// Applies a transition of the item execution `item` that expects the row
/// version `expected`, with the step `decide` returns for the record it
/// reads.
///
/// # Errors
///
/// Returns [`TransitionError::NotFound`] for no such item execution,
/// [`TransitionError::Conflict`] when the row version is not `expected` or
/// a concurrent transition commits first, [`TransitionError::Refused`]
/// with the decision's error, and [`TransitionError::Write`] or
/// [`TransitionError::Store`] when a read or write fails, among them a
/// step whose events do not record its move (rule H1). Nothing is stored
/// unless the transition commits.
pub async fn apply<E, F>(
    pool: &PgPool,
    item: Uuid,
    expected: i64,
    recording: Recording<'_>,
    decide: F,
) -> Result<Applied, TransitionError<E>>
where
    E: std::error::Error + 'static,
    F: FnOnce(&Stored<ItemExecution>) -> Result<Step, E>,
{
    let mut tx = pool.begin().await.map_err(TransitionError::Store)?;
    let stored = match execution::item(&mut tx, item, recording.keys()).await {
        Ok(stored) => stored,
        Err(ExecutionError::Unknown) => return Err(TransitionError::NotFound),
        Err(error) => return Err(TransitionError::Write(error)),
    };
    if stored.row_version != expected {
        return Err(TransitionError::Conflict { expected });
    }
    let step = decide(&stored).map_err(TransitionError::Refused)?;
    let change = Change {
        items: vec![Write::Changed {
            record: &step.record,
            row_version: expected,
        }],
        ..Change::default()
    };
    let head = match execution::write(
        &mut tx,
        stored.execution_id,
        &change,
        step.events,
        recording,
    )
    .await
    {
        Ok(head) => head,
        Err(ExecutionError::Conflict) => return Err(TransitionError::Conflict { expected }),
        Err(error) => return Err(TransitionError::Write(error)),
    };
    tx.commit().await.map_err(TransitionError::Store)?;
    Ok(Applied {
        row_version: expected.saturating_add(1),
        head,
        event: head.seq,
    })
}
