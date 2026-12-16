// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The facts a restore epoch records: the sink heads, the restore point and
//! the transaction it is written in.

use super::{RestoreError, SinkHeads};
use crate::anchor::{self, SIGNER_LOCK};
use crate::journal::{self, SinkHead};
use crate::signed_time::SignedTime;
use crate::sink::record::{HeadKind, HeadRecord};
use sqlx::{PgConnection, PgPool};

/// Reads which published heads the store still holds.
pub(super) async fn sink_heads(
    connection: &mut PgConnection,
    heads: &[HeadRecord],
) -> Result<SinkHeads, RestoreError> {
    let mut behind: Option<(usize, i64, [u8; 32])> = None;
    for (index, head) in heads.iter().enumerate().rev() {
        if head.head_kind != HeadKind::Checkpoint {
            continue;
        }
        let stored: Option<i64> = sqlx::query_scalar(
            "SELECT checkpoint_id FROM head_checkpoint WHERE merkle_root = $1 \
             ORDER BY checkpoint_id DESC LIMIT 1",
        )
        .bind(head.merkle_root.as_slice())
        .fetch_optional(&mut *connection)
        .await?;
        if let Some(id) = stored {
            behind = Some((index, id, head.merkle_root));
            break;
        }
    }
    let after = behind.map_or(0, |(index, ..)| index.saturating_add(1));
    let mut superseded = Vec::new();
    for head in heads.get(after..).unwrap_or_default() {
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM head_checkpoint WHERE merkle_root = $1) \
             OR EXISTS (SELECT FROM restore_epoch WHERE merkle_root = $1)",
        )
        .bind(head.merkle_root.as_slice())
        .fetch_one(&mut *connection)
        .await?;
        if !held {
            superseded.push(head.merkle_root);
        }
    }
    Ok(SinkHeads {
        behind: behind.map(|(_, id, root)| (id, root)),
        superseded,
        newest: heads.last().map(|head| head.merkle_root),
    })
}

/// Returns the newest instant the restored store holds: its restore point.
pub(super) async fn restore_point(
    connection: &mut PgConnection,
    at: SignedTime,
) -> Result<SignedTime, RestoreError> {
    let newest: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM max(t)) * 1000000)::bigint FROM ( \
           SELECT max(recorded_at) AS t FROM history \
           UNION ALL SELECT max(signed_at) FROM head_checkpoint \
           UNION ALL SELECT max(signed_at) FROM restore_epoch \
           UNION ALL SELECT max(recorded_at) FROM safe_mode \
           UNION ALL SELECT max(recorded_at) FROM setting) instants",
    )
    .fetch_one(&mut *connection)
    .await?;
    match newest {
        Some(newest) => Ok(anchor::stored(newest)?.min(at)),
        None => Ok(at),
    }
}

/// Returns the sink's highest journal entry.
pub(super) fn highest(records: &crate::sink::Records) -> Option<SinkHead> {
    records
        .journal()
        .max_by_key(|journal| journal.seq)
        .map(|journal| SinkHead {
            seq: journal.seq,
            entry_hash: journal.entry_hash,
        })
}

/// Opens the signer's transaction: the signer lock, then the journal head
/// under the sequence lock.
pub(super) async fn begin(
    pool: &PgPool,
) -> Result<(sqlx::Transaction<'static, sqlx::Postgres>, journal::Head), RestoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SIGNER_LOCK)
        .execute(&mut *tx)
        .await?;
    let head = journal::head(&mut tx).await?;
    Ok((tx, head))
}
