// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The two history measures of the signer and retention jobs (#453): the
//! signer's head checkpoint over every active chain, and the retention
//! role's delete of one whole expired, anchored segment. Each calls the
//! store's own job, `anchor::checkpoint`, `anchor::anchors` and
//! `retention::purge`, under the role that runs it in production, and
//! implements no second copy of either.

use std::time::Instant;

use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::keys::{AnchorKey, JournalKey};
use ferrotask_store::anchor;
use ferrotask_store::chain::{self, Link};
use ferrotask_store::journal::SinkView;
use ferrotask_store::retention;
use ferrotask_store::seal::random_id;
use ferrotask_store::settings::{self, NewRow, State};
use ferrotask_store::store::Store;
use serde::Serialize;
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::history::BenchError;

/// The signer's head checkpoint over every active chain.
#[derive(Debug, Serialize)]
pub(crate) struct Checkpoint {
    chains: i64,
    millis: u128,
}

/// The retention role's delete of one whole expired, anchored segment.
#[derive(Debug, Serialize)]
pub(crate) struct SegmentDelete {
    records: u64,
    millis: u128,
}

/// The stores of the roles the segment measure runs as.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Roles<'a> {
    /// The schema owner, which writes the synthetic chain and the setting.
    pub(crate) owner: &'a Store,
    /// The signer role, which anchors the segment.
    pub(crate) signer: &'a Store,
    /// The retention role, which deletes it.
    pub(crate) retention: &'a Store,
}

/// The rows each insert of the expired chain writes.
const BATCH: usize = 5_000;

/// The age of every row of the expired chain, past the three-year default.
const AGE_DAYS: i64 = 4 * 366;

/// A key for the run, which the anchor and journal keys are read from.
fn key(user_id: &str) -> Result<Key, BenchError> {
    Ok(Key::generate(&[user_id])?)
}

/// Times one head checkpoint by the signer role over the chains the store
/// holds.
///
/// # Errors
///
/// Returns [`BenchError`] when the checkpoint or its read fails.
pub(crate) async fn checkpoint(
    owner: &Store,
    signer: &Store,
    signer_key: &AnchorKey,
) -> Result<Checkpoint, BenchError> {
    let started = Instant::now();
    let id = anchor::checkpoint(signer.pool(), signer_key).await?;
    let millis = started.elapsed().as_millis();
    let chains: i64 = sqlx::query_scalar(
        "SELECT leaf_count::bigint FROM head_checkpoint WHERE checkpoint_id = $1",
    )
    .bind(id)
    .fetch_one(owner.pool())
    .await?;
    println!("checkpoint: {chains} chains in {millis} ms");
    Ok(Checkpoint { chains, millis })
}

/// Writes one chain of `records` rows, every row recorded [`AGE_DAYS`] ago,
/// as the owner, with the store's own chain hash.
async fn expired_chain(owner: &Store, instance: Uuid, records: usize) -> Result<(), BenchError> {
    let now: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM date_trunc('microseconds', clock_timestamp())) * 1000000)::bigint",
    )
    .fetch_one(owner.pool())
    .await?;
    let recorded = now - AGE_DAYS * 86_400_000_000;
    let mut prev: Option<[u8; 32]> = None;
    let mut seq: i64 = chain::ORIGIN;
    let total = i64::try_from(records)?;
    while seq <= total {
        let mut seqs = Vec::with_capacity(BATCH);
        let mut prevs: Vec<Option<Vec<u8>>> = Vec::with_capacity(BATCH);
        let mut hashes: Vec<Vec<u8>> = Vec::with_capacity(BATCH);
        while seq <= total && seqs.len() < BATCH {
            let hash = chain::hash(&Link {
                hash_algorithm: "sha-256",
                instance_id: *instance.as_bytes(),
                seq,
                prev_hash: prev,
                event_kind: "task_event",
                recorded_at_micros: recorded,
                artefact_kind: "tp",
                data_category: "default",
                key_id: None,
                seal_algorithm: None,
                body: b"{}",
            })?;
            seqs.push(seq);
            prevs.push(prev.map(|p| p.to_vec()));
            hashes.push(hash.to_vec());
            prev = Some(hash);
            seq += 1;
        }
        sqlx::query(
            "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
             data_category, body, prev_hash, chain_hash, hash_algorithm) \
             SELECT $1, s, 'task_event', 'epoch'::timestamptz + $2 * interval '1 microsecond', \
             'tp', 'default', '\\x7b7d', p, h, 'sha-256' \
             FROM unnest($3::bigint[], $4::bytea[], $5::bytea[]) AS t(s, p, h)",
        )
        .bind(instance)
        .bind(recorded)
        .bind(&seqs)
        .bind(&prevs)
        .bind(&hashes)
        .execute(owner.pool())
        .await?;
    }
    Ok(())
}

/// Approves the three-year default retention, as the privacy officer does.
async fn approve_retention(owner: &Store) -> Result<(), BenchError> {
    let journal =
        JournalKey::from_key(&key("FerroTASK bench journal <journal@ferrotask.invalid>")?)?;
    let value = RawValue::from_string(r#"{"default_days":1095}"#.to_owned())?;
    let entry = RawValue::from_string(
        r#"{"type":"setting","step":"approved","group":"retention"}"#.to_owned(),
    )?;
    let mut tx = owner.pool().begin().await?;
    settings::insert(
        &mut tx,
        NewRow {
            group: "retention",
            schema_version: 1,
            value: &value,
            state: State::Approved,
            replaces: None,
            proposal: None,
            proposer: "administrator",
            approver: Some("privacy-officer"),
            refuser: None,
        },
        &entry,
        &journal,
        SinkView {
            highest: None,
            writable: true,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Builds one expired chain of `records` rows, anchors it through the
/// signer's job, and times the retention role's purge of the whole segment.
///
/// # Errors
///
/// Returns [`BenchError`] when a step fails, or when the purge deletes
/// another count than the segment holds.
pub(crate) async fn segment_delete(
    roles: &Roles<'_>,
    signer_key: &AnchorKey,
    records: usize,
) -> Result<SegmentDelete, BenchError> {
    let Roles {
        owner,
        signer,
        retention: retention_role,
    } = *roles;
    expired_chain(owner, random_id()?, records).await?;
    approve_retention(owner).await?;
    let anchors = anchor::anchors(signer.pool(), signer_key).await?;
    if anchors.len() != 1 {
        return Err(BenchError::Anchored(anchors.len()));
    }
    let started = Instant::now();
    let deleted = retention::purge(retention_role.pool()).await?;
    let millis = started.elapsed().as_millis();
    if deleted != u64::try_from(records)? {
        return Err(BenchError::Purged {
            got: deleted,
            want: records,
        });
    }
    println!("segment delete: {deleted} records in {millis} ms");
    Ok(SegmentDelete {
        records: deleted,
        millis,
    })
}

/// Returns the run's anchor key.
///
/// # Errors
///
/// Returns [`BenchError::Generate`] or [`BenchError::Unlock`] when the key
/// is not made.
pub(crate) fn anchor_key() -> Result<AnchorKey, BenchError> {
    Ok(AnchorKey::from_key(&key(
        "FerroTASK bench anchor <anchor@ferrotask.invalid>",
    )?)?)
}
