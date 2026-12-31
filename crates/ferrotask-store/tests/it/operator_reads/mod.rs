// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator console's reads that show no instance: the deployments at
//! their latest version, the work queue depths, the acceptance and override
//! counts per artefact, and the journal's entries as operator actions.

use ferrotask_store::deployment::{DeploymentId, NewVersion, lock, write};
use ferrotask_store::journal::SinkView;
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

use crate::support::{run, signer};

const MODULE: [u8; 32] = crate::support::EMPTY_OBJECT;
const PLAN: [u8; 32] = crate::support::FLUID_BALANCE;

/// Stores the artefact `hash`, whose canonical bytes are `{}` for [`MODULE`]
/// and `{~}` for [`PLAN`], as `kind` under `declared_id`.
async fn upload(store: &Store, hash: &[u8; 32], kind: &str, declared_id: &str) {
    let canonical = if *hash == PLAN { "7b7e7d" } else { "7b7d" };
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{}', 'hex'), '{kind}', '{declared_id}', '1.0.0', '\\x{canonical}', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex::encode(hash)
        ),
    )
    .await
    .unwrap();
}

/// Writes a version of `deployment` binding `hash`, set by `set_by`.
async fn deploy(
    store: &Store,
    deployment: Option<&DeploymentId>,
    preceding: Option<i32>,
    hash: &[u8; 32],
    set_by: &str,
) -> DeploymentId {
    let settings = RawValue::from_string(
        r#"{"_type":"DEPLOYMENT","definition":"demo","data_category":{"terminology_id":{"value":"local"},"code_string":"demo"}}"#
            .to_owned(),
    )
    .unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    lock(&mut tx).await.unwrap();
    let written = write(
        &mut tx,
        &NewVersion {
            deployment,
            preceding,
            artefact_hash: hash,
            settings: &settings,
            set_by,
            withdrawn: false,
        },
        signer().as_ref(),
        SinkView {
            highest: None,
            writable: true,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    written.deployment
}

mod attention;
mod daily;
mod listings;
mod sorting;

/// The key of a subject the seed erases once its execution is stored.
const ERASED: &str = "00000000-0000-4000-8000-00000000dead";

/// The subject keys the seeded sealed rows name, which open nothing.
async fn subject_keys(owner: &Store) {
    for key in [ERASED, "00000000-0000-4000-8000-00000000beef"] {
        run(
            owner,
            format!(
                "INSERT INTO subject_key (key_id, ehr_index, wrapped_key, kek_id, lookup_key_id, ehr_id_sealed, \
             ehr_index_algorithm, wrap_algorithm, seal_algorithm) \
             VALUES ('{key}', sha256('{key}'::bytea), '\\x01', 'kek-1', 'lookup-1', decode(repeat('dd', 40), 'hex'), \
             'hmac-sha-256', 'aes-256-kwp', 'aes-256-gcm')"
            ),
        )
        .await
        .unwrap();
    }
}

/// Destroys the key [`ERASED`], as an erasure does; its execution stays.
async fn erase(owner: &Store) {
    run(
        owner,
        format!("DELETE FROM subject_key WHERE key_id = '{ERASED}'"),
    )
    .await
    .unwrap();
}
