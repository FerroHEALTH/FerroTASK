// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The algorithm ids of docs/architecture.md section 26: the signed records
//! hold RFC 9980 ML-DSA-65+Ed25519 `OpenPGP` v6 signature packets with their
//! key's fingerprint, every hash, digest and sealed value names its
//! algorithm, and an id the store does not admit is refused.

use ferrohealth_openpgp_pq::signature::read_all;
use ferrotask_store::store::Store;

use crate::support::{
    SIGNED, Signed, admitted, bytea, constraint, migrated, run, signed, signed_by_another_key,
    sqlstate,
};

/// The SQLSTATE of a refused check.
const CHECK_VIOLATION: &str = "23514";

/// The four tables whose rows are signed.
const SIGNED_TABLES: [&str; 4] = [
    "history_anchor",
    "head_checkpoint",
    "restore_epoch",
    "journal_outbox",
];

/// One row of `table` with its signature columns as given.
fn signed_row(
    table: &str,
    key_id: &str,
    signature: &str,
    signature_algorithm: &str,
    hash_algorithm: &str,
) -> String {
    let hash = "decode(repeat('ab', 32), 'hex')";
    let (columns, values) = match table {
        "history_anchor" => (
            "instance_id, first_seq, last_seq, head_hash",
            format!("'00000000-0000-4000-8000-000000000001', 1, 2, {hash}"),
        ),
        "head_checkpoint" => (
            "leaf_count, leaves, merkle_root",
            format!("0, '[]', {hash}"),
        ),
        "restore_epoch" => (
            "record_kind, lost_instances, merkle_root, previous_head, journal_entry, signed_at",
            format!("'lost_instances', ARRAY[]::uuid[], {hash}, {hash}, {hash}, now()"),
        ),
        _ => (
            "seq, cluster_system_identifier, cluster_timeline, signing_role, entry, entry_hash",
            format!("1, 7, 1, 'signer', '\\x00', {hash}"),
        ),
    };
    format!(
        "INSERT INTO {table} ({columns}, key_id, signature, signature_algorithm, hash_algorithm) \
         VALUES ({values}, {key_id}, {signature}, '{signature_algorithm}', '{hash_algorithm}')"
    )
}

/// The offset of the public-key algorithm octet in a v6 signature packet:
/// the packet header, then the version and the signature type.
fn algorithm_offset(packet: &[u8]) -> usize {
    let header = match packet[1] {
        0..192 => 2,
        192..224 => 3,
        _ => 6,
    };
    header + 2
}

/// `signed`'s packet with `byte` written at `offset`.
fn altered(signed: &Signed, offset: usize, byte: u8) -> String {
    let mut packet = signed.packet.clone();
    packet[offset] = byte;
    bytea(&packet)
}

async fn refused_by(store: &Store, statement: &str, name: &str) {
    let error = run(store, statement.to_owned()).await.unwrap_err();
    assert_eq!(
        CHECK_VIOLATION,
        sqlstate(&error),
        "{name}: {statement:.120}"
    );
    assert_eq!(name, constraint(&error), "{statement:.120}");
}

#[tokio::test]
async fn each_signed_record_stores_a_composite_signature_with_its_fingerprint() {
    if !admitted("each_signed_record_stores_a_composite_signature_with_its_fingerprint") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let classical: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_constraint \
         WHERE contype = 'c' AND pg_get_constraintdef(oid) LIKE '%octet_length(signature)%'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(0, classical, "no 64-byte signature check remains");

    let signed = signed();
    for table in SIGNED_TABLES {
        run(
            &owner,
            signed_row(
                table,
                &signed.key_id(),
                &signed.signature(),
                "openpgp-v6-id30",
                "sha-256",
            ),
        )
        .await
        .unwrap();
        let (key_id, packet, algorithm): (Vec<u8>, Vec<u8>, String) =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT key_id, signature, signature_algorithm FROM {table}"
            )))
            .fetch_one(owner.pool())
            .await
            .unwrap();
        assert_eq!(signed.fingerprint, key_id, "{table} keeps the fingerprint");
        assert_eq!("openpgp-v6-id30", algorithm);
        let stored = read_all(&packet).unwrap();
        signed
            .certificate
            .verify(&stored[0].signature, SIGNED)
            .unwrap();
    }
}

#[tokio::test]
async fn a_signature_the_store_does_not_admit_is_refused() {
    if !admitted("a_signature_the_store_does_not_admit_is_refused") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let signed = signed();
    let algorithm = algorithm_offset(&signed.packet);
    // A bare 64-byte Ed25519 signature, outside any OpenPGP packet.
    let raw_ed25519 = "decode(repeat('ab', 64), 'hex')".to_owned();
    // The same packet naming Ed25519 (27) and Ed448 (28), RFC 9580 9.1.
    let named_ed25519 = altered(signed, algorithm, 27);
    let named_ed448 = altered(signed, algorithm, 28);
    // A version 4 packet.
    let version_4 = altered(signed, algorithm - 2, 4);
    let key_id = signed.key_id();
    let other_key = signed_by_another_key();
    assert_ne!(signed.fingerprint, other_key.fingerprint);
    for table in SIGNED_TABLES {
        let packet_check = format!("{table}_signature_packet");
        for signature in [&raw_ed25519, &named_ed25519, &named_ed448, &version_4] {
            refused_by(
                &owner,
                &signed_row(table, &key_id, signature, "openpgp-v6-id30", "sha-256"),
                &packet_check,
            )
            .await;
        }
        refused_by(
            &owner,
            &signed_row(
                table,
                &other_key.key_id(),
                &signed.signature(),
                "openpgp-v6-id30",
                "sha-256",
            ),
            &packet_check,
        )
        .await;
        refused_by(
            &owner,
            &signed_row(
                table,
                "decode(repeat('ab', 20), 'hex')",
                &signed.signature(),
                "openpgp-v6-id30",
                "sha-256",
            ),
            &format!("{table}_key_fingerprint"),
        )
        .await;
        for unknown in ["ed25519", "openpgp-v6-id27", "openpgp-v4-id22", "ml-dsa-65"] {
            refused_by(
                &owner,
                &signed_row(table, &key_id, &signed.signature(), unknown, "sha-256"),
                &format!("{table}_signature_algorithm"),
            )
            .await;
        }
        refused_by(
            &owner,
            &signed_row(
                table,
                &key_id,
                &signed.signature(),
                "openpgp-v6-id30",
                "sha-1",
            ),
            &format!("{table}_hash_algorithm"),
        )
        .await;
    }
}

/// Each column that names an algorithm, with the one id it admits.
const ALGORITHM_COLUMNS: [(&str, &str, &str); 17] = [
    ("history", "hash_algorithm", "sha-256"),
    ("history", "seal_algorithm", "aes-256-gcm"),
    ("history_anchor", "hash_algorithm", "sha-256"),
    ("head_checkpoint", "hash_algorithm", "sha-256"),
    ("restore_epoch", "hash_algorithm", "sha-256"),
    ("journal_outbox", "hash_algorithm", "sha-256"),
    ("journal_head", "hash_algorithm", "sha-256"),
    ("subject_key", "ehr_index_algorithm", "hmac-sha-256"),
    ("subject_key", "wrap_algorithm", "aes-256-kwp"),
    ("subject_key", "seal_algorithm", "aes-256-gcm"),
    ("work_plan_execution", "seal_algorithm", "aes-256-gcm"),
    ("item_execution", "seal_algorithm", "aes-256-gcm"),
    ("commit_point", "seal_algorithm", "aes-256-gcm"),
    ("history_anchor", "signature_algorithm", "openpgp-v6-id30"),
    ("head_checkpoint", "signature_algorithm", "openpgp-v6-id30"),
    ("restore_epoch", "signature_algorithm", "openpgp-v6-id30"),
    ("journal_outbox", "signature_algorithm", "openpgp-v6-id30"),
];

#[tokio::test]
async fn every_algorithm_column_admits_one_id() {
    if !admitted("every_algorithm_column_admits_one_id") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    for (table, column, admitted_id) in ALGORITHM_COLUMNS {
        let definition: String = sqlx::query_scalar(
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = $1::regclass AND conname = $2",
        )
        .bind(table)
        .bind(format!("{table}_{column}"))
        .fetch_one(owner.pool())
        .await
        .unwrap();
        assert!(
            definition.contains(&format!("'{admitted_id}'")),
            "{table}.{column} admits {admitted_id}: {definition}"
        );
    }
}

/// The subject key the sealed rows name.
const KEY: &str = "'00000000-0000-4000-8000-0000000000aa'";

/// Uploads the artefact the plan instance names.
async fn upload(owner: &Store) {
    run(
        owner,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_chain_or_a_seal_under_an_unknown_algorithm_is_refused() {
    if !admitted("a_chain_or_a_seal_under_an_unknown_algorithm_is_refused") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let history = |hash: &str, key: &str, seal: &str| {
        format!(
            "INSERT INTO history (instance_id, seq, event_kind, artefact_kind, data_category, body, chain_hash, hash_algorithm, key_id, seal_algorithm) \
             VALUES (gen_random_uuid(), 1, 'transition', 'tp', 'default', '\\x00', decode(repeat('00', 32), 'hex'), '{hash}', {key}, {seal})"
        )
    };
    let key = KEY;
    refused_by(
        &owner,
        &history("sha-1", "NULL", "NULL"),
        "history_hash_algorithm",
    )
    .await;
    refused_by(
        &owner,
        &history("sha-256", key, "'aes-128-gcm'"),
        "history_seal_algorithm",
    )
    .await;
    refused_by(
        &owner,
        &history("sha-256", key, "NULL"),
        "history_seal_names_its_key",
    )
    .await;
    run(&owner, history("sha-256", key, "'aes-256-gcm'"))
        .await
        .unwrap();

    let subject = |index: &str, wrap: &str, seal: &str| {
        format!(
            "INSERT INTO subject_key (key_id, ehr_index, wrapped_key, kek_id, lookup_key_id, ehr_id_sealed, \
             ehr_index_algorithm, wrap_algorithm, seal_algorithm) \
             VALUES (gen_random_uuid(), decode(repeat('11', 32), 'hex'), '\\x01', 'kek-1', 'lookup-1', \
             decode(repeat('dd', 40), 'hex'), '{index}', '{wrap}', '{seal}')"
        )
    };
    refused_by(
        &owner,
        &subject("hmac-sha-1", "aes-256-kwp", "aes-256-gcm"),
        "subject_key_ehr_index_algorithm",
    )
    .await;
    refused_by(
        &owner,
        &subject("hmac-sha-256", "aes-128-gcm", "aes-256-gcm"),
        "subject_key_wrap_algorithm",
    )
    .await;
    refused_by(
        &owner,
        &subject("hmac-sha-256", "aes-256-gcm", "aes-256-gcm"),
        "subject_key_wrap_algorithm",
    )
    .await;
    refused_by(
        &owner,
        &subject("hmac-sha-256", "aes-256-kwp", "chacha20-poly1305"),
        "subject_key_seal_algorithm",
    )
    .await;
    run(
        &owner,
        subject("hmac-sha-256", "aes-256-kwp", "aes-256-gcm"),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn an_index_or_a_sealed_value_under_an_unknown_algorithm_is_refused() {
    if !admitted("an_index_or_a_sealed_value_under_an_unknown_algorithm_is_refused") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    upload(&owner).await;
    let key = KEY;
    run(
        &owner,
        format!(
            "INSERT INTO subject_key (key_id, ehr_index, wrapped_key, kek_id, lookup_key_id, ehr_id_sealed, \
             ehr_index_algorithm, wrap_algorithm, seal_algorithm) \
             VALUES ({key}, decode(repeat('11', 32), 'hex'), '\\x01', 'kek-1', 'lookup-1', \
             decode(repeat('dd', 40), 'hex'), 'hmac-sha-256', 'aes-256-kwp', 'aes-256-gcm')"
        ),
    )
    .await
    .unwrap();

    let instance = |seal: &str| {
        format!(
            "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, key_id, record_sealed, seal_algorithm, {deployed_columns}) \
             VALUES ('00000000-0000-4000-8000-0000000000a1', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'individual', 'active', {key}, \
             decode(repeat('cc', 40), 'hex'), '{seal}', {deployed_values})",
            deploy = crate::records::DEPLOY,
            deployed_columns = crate::records::DEPLOYED_COLUMNS,
            deployed_values = crate::records::DEPLOYED_VALUES,
        )
    };
    refused_by(
        &owner,
        &instance("aes-128-gcm"),
        "work_plan_execution_seal_algorithm",
    )
    .await;
    run(&owner, instance("aes-256-gcm")).await.unwrap();
    let commit = |key: &str, state: &str, version: &str, seal: &str| {
        format!(
            "INSERT INTO commit_point (commit_id, execution_id, artefact_hash, commit_key, template_id, \
             key_id, ehr_id_sealed, composition_sealed, commit_state, composition_uid_sealed, \
             seal_algorithm) \
             VALUES (gen_random_uuid(), '00000000-0000-4000-8000-0000000000a1', \
             decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), '{key}', 't.v1', {KEY}, \
             decode(repeat('cc', 40), 'hex'), decode(repeat('cc', 40), 'hex'), '{state}', {version}, '{seal}')"
        )
    };
    let sealed = "decode(repeat('cc', 40), 'hex')";
    refused_by(
        &owner,
        &commit("k1", "committed", sealed, "aes-128-gcm"),
        "commit_point_seal_algorithm",
    )
    .await;
    refused_by(
        &owner,
        &commit("k1", "committed", "NULL", "aes-256-gcm"),
        "commit_point_committed_names_its_version",
    )
    .await;
    refused_by(
        &owner,
        &commit("k1", "intent", sealed, "aes-256-gcm"),
        "commit_point_committed_names_its_version",
    )
    .await;
    run(&owner, commit("k1", "committed", sealed, "aes-256-gcm"))
        .await
        .unwrap();
    run(&owner, commit("k2", "intent", "NULL", "aes-256-gcm"))
        .await
        .unwrap();

    refused_by(
        &owner,
        "UPDATE journal_head SET seq = 1, entry_hash = decode(repeat('ee', 32), 'hex'), \
         cluster_system_identifier = 7, cluster_timeline = 1",
        "journal_head_hash_names_its_algorithm",
    )
    .await;
    refused_by(
        &owner,
        "UPDATE journal_head SET seq = 1, entry_hash = decode(repeat('ee', 32), 'hex'), \
         hash_algorithm = 'sha-1', cluster_system_identifier = 7, cluster_timeline = 1",
        "journal_head_hash_algorithm",
    )
    .await;
}
