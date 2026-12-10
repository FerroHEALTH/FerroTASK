// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check the start and every tick run (`docs/architecture.md` 8.5).
//!
//! It compares the store's cluster identity with the one `journal_head`
//! recorded, and `journal_head` with the sink's highest sequence. The
//! caller reads the sink first and the check reads `journal_head` after it
//! in a statement of its own, with no lock, so a change published between
//! the two is already visible in the store and never looks lost.
//! No specification governs this: our own design.

use sqlx::PgPool;

use crate::journal::{ClusterIdentity, JournalError, SafeMode, SinkHead, read_head, safe_mode};

/// What a restore looks like to the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restore {
    /// Another cluster: a dump and restore into another cluster.
    NewCluster {
        /// The identity `journal_head` recorded.
        recorded: ClusterIdentity,
        /// The store's identity now.
        current: ClusterIdentity,
    },
    /// Another timeline of the same cluster: a point-in-time recovery or a
    /// promoted standby.
    NewTimeline {
        /// The identity `journal_head` recorded.
        recorded: ClusterIdentity,
        /// The store's identity now.
        current: ClusterIdentity,
    },
    /// The store lacks an entry the sink holds: a file-system snapshot or a
    /// base backup recovered without archive recovery.
    Behind {
        /// The store's `journal_head`.
        store: i64,
        /// The sink's highest sequence.
        sink: i64,
    },
}

/// What the check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finding {
    /// The same identity, the store at or ahead of the sink: no change was
    /// lost.
    Consistent,
    /// The store is in safe mode already.
    SafeMode(SafeMode),
    /// A restore, which enters safe mode.
    Restore(Restore),
}

/// Compares the store with `sink`, the sink's highest entry read just
/// before.
///
/// # Errors
///
/// Returns [`JournalError::Store`] when a read fails.
// TODO(#155): also check that the store holds every chain head of the newest published checkpoint.
pub async fn check(pool: &PgPool, sink: Option<SinkHead>) -> Result<Finding, JournalError> {
    let mut connection = pool.acquire().await?;
    if let Some(mode) = safe_mode(&mut connection).await? {
        return Ok(Finding::SafeMode(mode));
    }
    let head = read_head(&mut connection).await?;
    if let Some(recorded) = head.recorded
        && recorded != head.current
    {
        let restore = if recorded.system_identifier == head.current.system_identifier {
            Restore::NewTimeline {
                recorded,
                current: head.current,
            }
        } else {
            Restore::NewCluster {
                recorded,
                current: head.current,
            }
        };
        return Ok(Finding::Restore(restore));
    }
    if let Some(sink) = sink
        && sink.seq > head.seq
    {
        return Ok(Finding::Restore(Restore::Behind {
            store: head.seq,
            sink: sink.seq,
        }));
    }
    Ok(Finding::Consistent)
}
