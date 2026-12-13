// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A history row expires by the `retention` setting the store holds when
//! the purge runs, and a purge leaves a chain that verifies from its anchor.

use ferrotask_store::chain::{self, ChainError, Link};
use ferrotask_store::history::{self, HistoryError};
use ferrotask_store::retention::purge;
use ferrotask_store::store::Store;
use uuid::Uuid;

use crate::support::{admitted, approve_setting, bytea, login_as, migrated, run, signed};

const INSTANCE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d1);

const DAY_MICROS: i64 = 86_400_000_000;

/// One row to write: its event kind, artefact kind, data category and age
/// in days.
type Spec = (&'static str, &'static str, &'static str, i64);

/// Writes `rows` as one valid chain of [`INSTANCE`], each recorded its age
/// ago, as the owner, and returns their chain hashes.
async fn chain_of(owner: &Store, rows: &[Spec]) -> Vec<[u8; 32]> {
    let now: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM date_trunc('microseconds', clock_timestamp())) * 1000000)::bigint",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    let mut hashes: Vec<[u8; 32]> = Vec::new();
    for (seq, (event_kind, artefact_kind, data_category, age)) in rows.iter().enumerate() {
        let seq = i64::try_from(seq).unwrap() + chain::ORIGIN;
        let recorded = now - age * DAY_MICROS;
        let prev = hashes.last().copied();
        let link = Link {
            hash_algorithm: "sha-256",
            instance_id: *INSTANCE.as_bytes(),
            seq,
            prev_hash: prev,
            event_kind,
            recorded_at_micros: recorded,
            artefact_kind,
            data_category,
            key_id: None,
            seal_algorithm: None,
            body: b"{}",
        };
        let hash = chain::hash(&link).unwrap();
        let prev = prev.map_or_else(|| "NULL".to_owned(), |prev| bytea(&prev));
        run(
            owner,
            format!(
                "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
                 data_category, body, prev_hash, chain_hash, hash_algorithm) \
                 VALUES ('{INSTANCE}', {seq}, '{event_kind}', \
                 'epoch'::timestamptz + {recorded} * interval '1 microsecond', '{artefact_kind}', \
                 '{data_category}', '\\x7b7d', {prev}, {}, 'sha-256')",
                bytea(&hash)
            ),
        )
        .await
        .unwrap();
        hashes.push(hash);
    }
    hashes
}

/// Signs an anchor over `first..=last` of [`INSTANCE`] at `head`, as
/// `store`.
async fn anchor(store: &Store, first: i64, last: i64, head: &[u8; 32]) -> Result<(), sqlx::Error> {
    run(
        store,
        format!(
            "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, \
             signature, signature_algorithm, hash_algorithm) \
             VALUES ('{INSTANCE}', {first}, {last}, {}, {}, {}, 'openpgp-v6-id30', 'sha-256')",
            bytea(head),
            signed().key_id(),
            signed().signature()
        ),
    )
    .await
    .map(|_| ())
}

async fn expired(owner: &Store) -> Vec<bool> {
    sqlx::query_scalar("SELECT history_expired(h) FROM history h ORDER BY seq")
        .fetch_all(owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_changed_period_applies_to_the_next_purge_and_the_chain_verifies_from_its_anchor() {
    if !admitted(
        "a_changed_period_applies_to_the_next_purge_and_the_chain_verifies_from_its_anchor",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    let hashes = chain_of(
        &owner,
        &[
            ("task_event", "tp", "default", 400),
            ("task_event", "tp", "default", 400),
            ("task_event", "tp", "default", 400),
            ("task_event", "tp", "default", 1),
        ],
    )
    .await;
    approve_setting(&owner, "retention", r#"{"default_days":1095}"#).await;

    // Under three years no row is past its retention: no anchor, no purge.
    assert!(anchor(&signer, 1, 2, &hashes[1]).await.is_err());
    assert_eq!(0, purge(retention.pool()).await.unwrap());

    // A one-year period approved later applies to the next run.
    approve_setting(
        &owner,
        "retention",
        r#"{"default_days":365,"floor_days":365,"floor_assessment":"DPIA-2026-14"}"#,
    )
    .await;
    anchor(&signer, 1, 2, &hashes[1]).await.unwrap();
    assert_eq!(
        2,
        purge(retention.pool()).await.unwrap(),
        "the anchored segment"
    );
    let head = history::verify(owner.pool(), INSTANCE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((4, hashes[3]), (head.seq, head.chain_hash));

    // A row deleted with no anchor covering it breaks the chain.
    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{INSTANCE}' AND seq = 3"),
    )
    .await
    .unwrap();
    assert!(matches!(
        history::verify(owner.pool(), INSTANCE).await,
        Err(HistoryError::Chain(ChainError::Gap {
            expected: 3,
            found: 4
        }))
    ));
}

#[tokio::test]
async fn a_rows_period_is_the_longest_of_the_entries_that_match_it() {
    if !admitted("a_rows_period_is_the_longest_of_the_entries_that_match_it") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    chain_of(
        &owner,
        &[
            ("task_event", "tp", "default", 500),
            ("decision_record", "cds", "default", 500),
            ("decision_record", "cds", "medication", 500),
            ("task_event", "tp", "vital_signs", 500),
            ("task_event", "cds", "vital_signs", 900),
        ],
    )
    .await;
    assert_eq!(
        vec![false; 5],
        expired(&owner).await,
        "with no setting, nothing expires"
    );
    approve_setting(
        &owner,
        "retention",
        r#"{"default_days":400,"periods":[
            {"table_group":"decision_record","days":450},
            {"table_group":"decision_record","data_category":"medication","days":3650},
            {"artefact_kind":"tp","data_category":"vital_signs","days":600},
            {"data_category":"vital_signs","days":800}
        ]}"#,
    )
    .await;
    assert_eq!(
        vec![true, true, false, false, true],
        expired(&owner).await,
        "the default, a table group, the longer of two, two matches and one match"
    );
    // A setting of a schema version the function does not read expires
    // nothing.
    run(
        &owner,
        "INSERT INTO setting (setting_group, schema_version, value, state, proposer, approver, \
         journal_seq, journal_entry) \
         SELECT 'retention', 2, '{\"default_days\":1}', 'approved', 'a', 'b', seq, entry_hash \
         FROM journal_outbox LIMIT 1",
    )
    .await
    .unwrap();
    assert_eq!(vec![false; 5], expired(&owner).await);
}
