// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The bulk operations of the PROC 2.0.0 draft, `bulk_transition` and
//! `bulk_assign` ("Worklist operations", rule W3).
//!
//! A bulk operation names a list of task executions, each with the row
//! version its caller read, after a `CHANGE_SET_MEMBER`'s `target` and
//! `preceding_version`. [`members`] refuses an empty list and a list that
//! names one task twice, and [`admit`] refuses a task that is no
//! coordination task, since a task that commits to an EHR needs its
//! performer's own act for each patient (the draft's ground for W3). The
//! store applies each member as the single operation, all or none.

use crate::lifecycle::Commits;
use crate::perform::Work;

/// One member of a bulk operation: the task execution it names by `T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member<T> {
    /// The task execution.
    pub task: T,
    /// The row version the caller read it at, its entity tag.
    pub preceding_version: i64,
}

/// Why a bulk operation is refused before any member is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BulkRefusal {
    /// The list names no task.
    #[error("a bulk operation names at least one task")]
    Empty,
    /// The member at this position names a task an earlier member names.
    #[error("member {0} of a bulk operation names a task twice")]
    Twice(usize),
    /// The task commits to an EHR, so it is no coordination task.
    #[error("a bulk operation acts on coordination tasks only")]
    NotCoordination,
}

/// Checks the list of a bulk operation: at least one member, and no task
/// named twice.
///
/// # Errors
///
/// Returns [`BulkRefusal::Empty`] for an empty list and
/// [`BulkRefusal::Twice`] with the position of a member that names a task
/// twice.
pub fn members<T: Ord>(members: &[Member<T>]) -> Result<(), BulkRefusal> {
    if members.is_empty() {
        return Err(BulkRefusal::Empty);
    }
    let mut seen = std::collections::BTreeSet::new();
    for (index, member) in members.iter().enumerate() {
        if !seen.insert(&member.task) {
            return Err(BulkRefusal::Twice(index));
        }
    }
    Ok(())
}

/// Checks that a bulk operation admits the task whose definition reads as
/// `work`: a coordination task, one that commits nothing to an EHR
/// (`TASK.is_coordination ()`).
///
/// # Errors
///
/// Returns [`BulkRefusal::NotCoordination`] for a task that commits to an
/// EHR.
pub fn admit(work: &Work) -> Result<(), BulkRefusal> {
    // NOTE: PROC 2.0.0 draft, "Worklist operations", rule W3: bulk operations act on coordination tasks only.
    match work.task.commits {
        Commits::NotToEhr => Ok(()),
        Commits::ToEhr => Err(BulkRefusal::NotCoordination),
    }
}
