// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check the start and every tick run (`docs/architecture.md` 8.5).
//!
//! It compares the store's cluster identity with the one `journal_head`
//! recorded, and `journal_head` with the sink's highest sequence. The
//! caller reads the sink first and the check reads `journal_head` after it
//! in a statement of its own, with no lock, so a change published between
//! the two is already visible in the store and never looks lost. It also
//! checks that the store holds every chain head of the newest published
//! head checkpoint: the row at each leaf's sequence with the leaf's chain
//! hash, or an anchor that covers it, so a store that lost the newest end
//! of a chain after the checkpoint was published is a restore too. A
//! checkpoint a restore epoch supersedes is no longer compared, and a
//! published restore epoch is compared by its restored heads.
//! No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::anchor::Leaf;
use crate::journal::safe_mode::{SafeMode, safe_mode};
use crate::journal::{ClusterIdentity, JournalError, SinkHead, read_head};
use crate::sink::record::{HeadKind, HeadRecord};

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
    /// The sink is empty or an older copy: it lacks an entry the store
    /// published. A snapshot of the store restored beside another sink looks
    /// like this too, and nothing then says which erasures were made since.
    JournalLost {
        /// The highest entry the store published.
        published: i64,
        /// The sink's highest sequence, `None` for an empty sink.
        sink: Option<i64>,
    },
    /// The store holds no checkpoint or restore epoch with the root of the
    /// newest published head.
    CheckpointMissing,
    /// The store lacks a chain head of the newest published checkpoint, or
    /// holds it with another chain hash.
    HeadsMissing {
        /// The checkpoint, or the restore epoch whose heads are compared.
        checkpoint_id: i64,
        /// How many of its chain heads the store lacks.
        missing: usize,
    },
}

/// Whether the store holds the chain heads of a published checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heads {
    /// Every chain head is held, or covered by an anchor.
    Held,
    /// A restore epoch supersedes the checkpoint, so it is not compared.
    Superseded,
    /// No stored checkpoint or restore epoch has the published root.
    CheckpointMissing,
    /// Chain heads are missing or changed.
    Missing {
        /// The checkpoint, or the restore epoch whose heads are compared.
        checkpoint_id: i64,
        /// How many.
        missing: usize,
    },
}

impl Heads {
    /// Returns the restore this answer is, when it is one.
    #[must_use]
    pub fn restore(self) -> Option<Restore> {
        match self {
            Self::Held | Self::Superseded => None,
            Self::CheckpointMissing => Some(Restore::CheckpointMissing),
            Self::Missing {
                checkpoint_id,
                missing,
            } => Some(Restore::HeadsMissing {
                checkpoint_id,
                missing,
            }),
        }
    }
}

/// Compares the store with `published`, the newest head the sink holds: a
/// head checkpoint by its leaves, and a restore epoch or its lost-instance
/// record by the epoch's restored heads.
///
/// # Errors
///
/// Returns [`JournalError::Store`] when a read fails.
pub async fn published_heads(
    connection: &mut PgConnection,
    published: &HeadRecord,
) -> Result<Heads, JournalError> {
    let root = published.merkle_root.as_slice();
    let stored: Option<(i64, sqlx::types::Json<Vec<Leaf>>)> = match published.head_kind {
        HeadKind::Checkpoint => {
            let superseded: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM restore_epoch e WHERE $1 = ANY(e.superseded_roots))",
            )
            .bind(root)
            .fetch_one(&mut *connection)
            .await?;
            if superseded {
                return Ok(Heads::Superseded);
            }
            sqlx::query_as(
                "SELECT checkpoint_id, leaves FROM head_checkpoint WHERE merkle_root = $1 \
                 ORDER BY checkpoint_id DESC LIMIT 1",
            )
            .bind(root)
            .fetch_optional(&mut *connection)
            .await?
        }
        HeadKind::RestoreEpoch => {
            sqlx::query_as(
                "SELECT e.epoch_id, e.restored_leaves FROM restore_epoch e \
             WHERE e.record_kind = 'epoch' AND e.epoch_id <= ( \
               SELECT max(r.epoch_id) FROM restore_epoch r WHERE r.merkle_root = $1) \
             ORDER BY e.epoch_id DESC LIMIT 1",
            )
            .bind(root)
            .fetch_optional(&mut *connection)
            .await?
        }
    };
    let Some((checkpoint_id, leaves)) = stored else {
        return Ok(Heads::CheckpointMissing);
    };
    let mut missing = 0_usize;
    for leaf in leaves.0 {
        // NOTE: no specification governs this: our own design; a leaf that does not read is a missing head, never a skipped one.
        let held = match (
            leaf.instance_id.parse::<Uuid>(),
            hex::decode(&leaf.chain_hash),
        ) {
            (Ok(instance), Ok(hash)) => held(connection, instance, leaf.seq, &hash).await?,
            _ => false,
        };
        if !held {
            missing = missing.saturating_add(1);
        }
    }
    Ok(if missing == 0 {
        Heads::Held
    } else {
        Heads::Missing {
            checkpoint_id,
            missing,
        }
    })
}

/// Whether the store holds the row of `instance` at `seq` with `hash`, or
/// an anchor whose range covers it, ending there with that head hash.
async fn held(
    connection: &mut PgConnection,
    instance: Uuid,
    seq: i64,
    hash: &[u8],
) -> Result<bool, JournalError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM history WHERE instance_id = $1 AND seq = $2 AND chain_hash = $3) \
         OR EXISTS (SELECT FROM history_anchor WHERE instance_id = $1 \
           AND $2 BETWEEN first_seq AND last_seq AND (last_seq <> $2 OR head_hash = $3))",
    )
    .bind(instance)
    .bind(seq)
    .bind(hash)
    .fetch_one(&mut *connection)
    .await?)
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

/// Returns the highest live entry the store published. A caller reads it
/// before the sink, so an entry another process publishes between the two
/// never looks lost.
///
/// # Errors
///
/// Returns [`JournalError::Store`] when the read fails.
pub async fn published(pool: &PgPool) -> Result<Option<i64>, JournalError> {
    Ok(sqlx::query_scalar(
        "SELECT max(seq) FROM journal_outbox \
         WHERE published_at IS NOT NULL AND superseded_by IS NULL",
    )
    .fetch_one(pool)
    .await?)
}

/// Returns the restore it is when `sink`, the sink's highest entry, is below
/// `published`, read before it with [`published`].
#[must_use]
pub fn lost(published: Option<i64>, sink: Option<SinkHead>) -> Option<Restore> {
    let published = published?;
    let sink = sink.map(|sink| sink.seq);
    (sink < Some(published)).then_some(Restore::JournalLost { published, sink })
}

/// Compares the store with `sink`, the sink's highest entry, and `newest`,
/// the newest head checkpoint the sink holds, both read just before.
///
/// # Errors
///
/// Returns [`JournalError::Store`] when a read fails.
pub async fn check(
    pool: &PgPool,
    sink: Option<SinkHead>,
    newest: Option<&HeadRecord>,
) -> Result<Finding, JournalError> {
    let mut tx = pool.begin().await?;
    let finding = read(&mut tx, sink, newest).await?;
    tx.commit().await?;
    Ok(finding)
}

/// The finding of [`check`], read in one transaction, so a pass at rest
/// runs one.
async fn read(
    connection: &mut PgConnection,
    sink: Option<SinkHead>,
    newest: Option<&HeadRecord>,
) -> Result<Finding, JournalError> {
    if let Some(mode) = safe_mode(&mut *connection).await? {
        return Ok(Finding::SafeMode(mode));
    }
    let head = read_head(&mut *connection).await?;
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
    if let Some(newest) = newest
        && let Some(restore) = published_heads(connection, newest).await?.restore()
    {
        return Ok(Finding::Restore(restore));
    }
    Ok(Finding::Consistent)
}
