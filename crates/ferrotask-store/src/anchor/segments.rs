// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The anchor of each chain's segment since its last anchor
//! (`docs/architecture.md` section 8.5).

use super::{AnchorError, AnchorFrame, HASH_ALGORITHM, RecordSigner, SIGNATURE_ALGORITHM, now};
use sqlx::{Postgres, Transaction};

/// Writes one anchor per instance whose oldest rows are past their
/// retention, over the longest such run, unless an anchor already covers
/// it.
pub(super) async fn anchor_segments(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn RecordSigner,
) -> Result<Vec<i64>, AnchorError> {
    // NOTE: no specification governs this: our own design; history_expired is the predicate the purge and anchor policies test.
    // NOTE: PROC 2.0.0 draft, "History model, Rules" rule 2: an execution's history goes as whole segments once it ended.
    let segments: Vec<(String, i64, i64, Vec<u8>)> = sqlx::query_as(
        "WITH rows AS ( \
           SELECT h.instance_id, h.seq, h.chain_hash, history_expired(h) AS expired, \
                  min(h.seq) OVER (PARTITION BY h.instance_id) AS oldest \
           FROM history h), \
         kept AS ( \
           SELECT instance_id, min(seq) FILTER (WHERE NOT expired) AS first_kept \
           FROM rows GROUP BY instance_id), \
         expired AS ( \
           SELECT r.instance_id, r.oldest AS first_seq, max(r.seq) AS last_seq \
           FROM rows r JOIN kept k USING (instance_id) \
           WHERE r.expired AND (k.first_kept IS NULL OR r.seq < k.first_kept) \
           GROUP BY r.instance_id, r.oldest), \
         segment AS ( \
           SELECT e.instance_id, e.first_seq, \
             CASE WHEN NOT EXISTS (SELECT FROM history_segment g WHERE g.instance_id = e.instance_id) \
               THEN e.last_seq \
               ELSE (SELECT max(g.last_seq) FROM history_segment g \
                     WHERE g.instance_id = e.instance_id AND g.last_seq <= e.last_seq \
                       AND EXISTS (SELECT FROM history_segment d \
                                   WHERE d.instance_id = e.instance_id AND d.ends_execution)) \
             END AS last_seq \
           FROM expired e) \
         SELECT s.instance_id::text, s.first_seq, s.last_seq, cut.chain_hash \
         FROM segment s \
         JOIN history cut ON cut.instance_id = s.instance_id AND cut.seq = s.last_seq \
         WHERE s.last_seq IS NOT NULL AND NOT EXISTS ( \
           SELECT FROM history_anchor a \
           WHERE a.instance_id = s.instance_id AND a.first_seq = s.first_seq \
             AND a.last_seq >= s.last_seq) \
         ORDER BY s.instance_id",
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut anchors = Vec::with_capacity(segments.len());
    for (instance_id, first_seq, last_seq, head_hash) in segments {
        let anchored_at = now(&mut *tx).await?;
        let frame = AnchorFrame {
            kind: "history_anchor".to_owned(),
            instance_id: instance_id.clone(),
            first_seq,
            last_seq,
            head_hash: hex::encode(&head_hash),
            anchored_at,
            hash_algorithm: HASH_ALGORITHM.to_owned(),
        };
        let signature = signer
            .sign(&frame.bytes().map_err(AnchorError::Frame)?)
            .map_err(AnchorError::Sign)?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, anchored_at, \
             key_id, signature, signature_algorithm, hash_algorithm) \
             VALUES ($1::uuid, $2, $3, $4, \
             'epoch'::timestamptz + ($5::bigint::text || ' microseconds')::interval, $6, $7, $8, $9) \
             RETURNING anchor_id",
        )
        .bind(&instance_id)
        .bind(first_seq)
        .bind(last_seq)
        .bind(&head_hash)
        .bind(anchored_at.as_microsecond())
        .bind(signer.fingerprint().as_slice())
        .bind(signature)
        .bind(SIGNATURE_ALGORITHM)
        .bind(HASH_ALGORITHM)
        .fetch_one(&mut **tx)
        .await?;
        anchors.push(id);
    }
    Ok(anchors)
}
