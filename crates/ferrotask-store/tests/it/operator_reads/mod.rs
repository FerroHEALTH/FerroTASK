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
