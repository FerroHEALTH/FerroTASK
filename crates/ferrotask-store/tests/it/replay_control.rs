// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The replay after a restore (`docs/architecture.md` section 25.1, step 2)
//! of a retirement and of a deployment version made in the lost window:
//! each is written again under its original journal entry, and one naming
//! an artefact the restored store does not hold or approve changes nothing.

use std::collections::BTreeMap;

use ferrotask_store::artefact::{ApprovalState, Retirement, retire, state};
use ferrotask_store::deployment::{NewVersion, lock, write};
use ferrotask_store::journal::enter_safe_mode;
use ferrotask_store::journal::publish::{Outcome, publish};
use ferrotask_store::journal::replay::{Replayed, replay};
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

use crate::journal_sink::{POLICY, UNREAD, application, highest, keyring, sink};
use crate::support::{Served, admitted, login_as, migrated, run};

const ARTEFACT: [u8; 32] = [0xaa; 32];
const TEMPLATE: [u8; 32] = [0xbb; 32];
const SETTINGS: &str = r#"{"hooks": ["patient-view"], "triggers": []}"#;

/// The settings a deployment version carries in this test.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Carried {
    hooks: Vec<String>,
    triggers: Vec<String>,
}

async fn upload(store: &Store) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{}', 'hex'), 'cds', 'demo', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex::encode(ARTEFACT)
        ),
    )
    .await
    .unwrap();
}

async fn approve(store: &Store) {
    run(
        store,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{\"out\": \"score\"}}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{}', 'hex')])",
            hex::encode(ARTEFACT),
            hex::encode(TEMPLATE)
        ),
    )
    .await
    .unwrap();
}

/// A restored store in safe mode over the window the sink holds.
async fn restored(sink: &ferrotask_store::sink::Sink, artefact: bool) -> (impl Sized, Store) {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    if artefact {
        upload(&store).await;
        approve(&store).await;
    }
    enter_safe_mode(store.pool(), application(), highest(sink).await)
        .await
        .unwrap();
    ((postgres, owner), store)
}

fn kinds(report: &ferrotask_store::journal::replay::Report) -> Vec<Replayed> {
    report
        .entries
        .iter()
        .map(|(_, replayed)| *replayed)
        .collect()
}

async fn retirements(store: &Store) -> Vec<(String, String, String, Vec<u8>)> {
    sqlx::query_as(
        "SELECT state, approver, reason, journal_entry FROM approval \
         WHERE state = 'retired' ORDER BY approval_id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

async fn deployments(store: &Store) -> Vec<(String, i32, Vec<u8>, String, String, Vec<u8>)> {
    sqlx::query_as(
        "SELECT deployment_id::text, version, artefact_hash, settings::text, set_by, journal_entry \
         FROM deployment ORDER BY deployment_id, version",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_replayed_retirement_retires_the_artefact_again_under_its_entry() {
    if !admitted("a_replayed_retirement_retires_the_artefact_again_under_its_entry") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    upload(&store).await;
    approve(&store).await;
    let mut tx = store.pool().begin().await.unwrap();
    retire(
        &mut tx,
        application(),
        UNREAD,
        &Retirement {
            artefact: &ARTEFACT,
            retirer: "retirer",
            role: "clinical-approver",
            reason: "superseded",
            risk_reference: "risk-2",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        Outcome::Clean,
        publish(store.pool(), &sink, POLICY).await.unwrap().outcome
    );

    let (_held, same) = restored(&sink, true).await;
    let report = replay(same.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert_eq!(vec![Replayed::Applied], kinds(&report));
    let mut connection = same.pool().acquire().await.unwrap();
    assert_eq!(
        ApprovalState::Retired,
        state(&mut connection, &ARTEFACT).await.unwrap()
    );
    assert_eq!(
        retirements(&store).await,
        retirements(&same).await,
        "the retirement is written again under its original entry"
    );

    let (_none, bare) = restored(&sink, false).await;
    let report = replay(bare.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert_eq!(
        vec![Replayed::Recorded],
        kinds(&report),
        "an artefact the restored store does not hold has nothing to retire"
    );
    assert_eq!(retirements(&bare).await, []);
}

#[tokio::test]
async fn a_replayed_deployment_version_is_written_again_with_its_settings() {
    if !admitted("a_replayed_deployment_version_is_written_again_with_its_settings") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    upload(&store).await;
    approve(&store).await;
    let settings = RawValue::from_string(SETTINGS.to_owned()).unwrap();
    let mut first = None;
    for _ in 0..2 {
        let mut tx = store.pool().begin().await.unwrap();
        lock(&mut tx).await.unwrap();
        let written = write(
            &mut tx,
            &NewVersion {
                deployment: first.as_ref(),
                preceding: None,
                artefact_hash: &ARTEFACT,
                settings: &settings,
                set_by: "operator",
            },
            application(),
            UNREAD,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        first.get_or_insert(written.deployment);
    }
    assert_eq!(
        Outcome::Clean,
        publish(store.pool(), &sink, POLICY).await.unwrap().outcome
    );

    let (_held, same) = restored(&sink, true).await;
    let report = replay(same.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert_eq!(vec![Replayed::Applied, Replayed::Applied], kinds(&report));
    let written = deployments(&same).await;
    assert_eq!(
        deployments(&store).await,
        written,
        "each version is written again under its original entry"
    );
    let versions: BTreeMap<i32, Carried> = written
        .iter()
        .map(|row| (row.1, serde_json::from_str(&row.3).unwrap()))
        .collect();
    let expected: Carried = serde_json::from_str(SETTINGS).unwrap();
    assert_eq!(
        BTreeMap::from([(1, expected.clone()), (2, expected)]),
        versions,
        "the entry carries the settings"
    );

    let (_none, bare) = restored(&sink, false).await;
    let report = replay(bare.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert_eq!(
        vec![Replayed::Recorded, Replayed::Recorded],
        kinds(&report),
        "a deployment of an artefact the restored store does not hold serves nothing"
    );
    assert_eq!(deployments(&bare).await, []);
}
