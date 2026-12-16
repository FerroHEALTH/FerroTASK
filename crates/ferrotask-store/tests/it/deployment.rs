// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Deployment readiness and the versioned deployment rows, each written
//! with its journal entry in one transaction.

use ferrotask_store::deployment::{
    DeploymentError, DeploymentId, NewVersion, Unready, Written, current, lock, readiness, write,
};
use ferrotask_store::journal::SinkView;
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

use crate::support::{admitted, login_as, migrated, run, signer};

const ARTEFACT: [u8; 32] = crate::support::EMPTY_OBJECT;
const TEMPLATE: [u8; 32] = [0xbb; 32];
const OTHER_TEMPLATE: [u8; 32] = [0xcc; 32];

fn hex(bytes: &[u8]) -> String {
    format!("decode('{}', 'hex')", hex::encode(bytes))
}

async fn upload(store: &Store) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES ({}, 'cds', 'demo', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex(&ARTEFACT)
        ),
    )
    .await
    .unwrap();
}

async fn approval(store: &Store, state: &str, template: &[u8; 32]) {
    run(
        store,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES ({}, '{state}', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{\"out\": \"score\"}}', decode(repeat('ee', 32), 'hex'), ARRAY[{}])",
            hex(&ARTEFACT),
            hex(template)
        ),
    )
    .await
    .unwrap();
}

async fn halt(store: &Store, scope: &str, halted: bool) {
    let artefact = if scope == "global" {
        "NULL".to_owned()
    } else {
        hex(&ARTEFACT)
    };
    run(
        store,
        format!(
            "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
             VALUES ('{scope}', {artefact}, {halted}, 'operator', 'recall', decode(repeat('ee', 32), 'hex'))"
        ),
    )
    .await
    .unwrap();
}

async fn ready(store: &Store, template: &[u8; 32]) -> Result<(), Unready> {
    let mut conn = store.pool().acquire().await.unwrap();
    readiness(&mut conn, &ARTEFACT, &[*template]).await.unwrap()
}

#[tokio::test]
async fn only_an_approved_unhalted_artefact_for_its_opts_is_ready() {
    if !admitted("only_an_approved_unhalted_artefact_for_its_opts_is_ready") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    assert_eq!(Err(Unready::Unknown), ready(&application, &TEMPLATE).await);
    upload(&application).await;
    assert_eq!(
        Err(Unready::NotApproved),
        ready(&application, &TEMPLATE).await
    );
    approval(&application, "draft", &TEMPLATE).await;
    assert_eq!(
        Err(Unready::NotApproved),
        ready(&application, &TEMPLATE).await
    );
    approval(&application, "approved", &TEMPLATE).await;
    assert_eq!(Ok(()), ready(&application, &TEMPLATE).await);
    assert_eq!(
        Err(Unready::NotApproved),
        ready(&application, &OTHER_TEMPLATE).await,
        "an approval covers the OPTs it names, no others"
    );
    halt(&owner, "artefact", true).await;
    assert_eq!(Err(Unready::Halted), ready(&application, &TEMPLATE).await);
    halt(&owner, "artefact", false).await;
    halt(&owner, "global", true).await;
    assert_eq!(
        Err(Unready::HaltedGlobally),
        ready(&application, &TEMPLATE).await
    );
    halt(&owner, "global", false).await;
    assert_eq!(Ok(()), ready(&application, &TEMPLATE).await);
    approval(&application, "retired", &TEMPLATE).await;
    assert_eq!(Err(Unready::Retired), ready(&application, &TEMPLATE).await);
}

/// Writes one version of `deployment` in its own transaction, committed
/// when `commit` is set and rolled back otherwise.
async fn version(
    store: &Store,
    deployment: Option<&DeploymentId>,
    commit: bool,
) -> Result<Written, DeploymentError> {
    let settings = RawValue::from_string(r#"{"hooks":["patient-view"]}"#.to_owned()).unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    lock(&mut tx).await.unwrap();
    let written = write(
        &mut tx,
        &NewVersion {
            deployment,
            preceding: None,
            artefact_hash: &ARTEFACT,
            settings: &settings,
            set_by: "deployer",
            withdrawn: false,
        },
        signer().as_ref(),
        SinkView {
            highest: None,
            writable: true,
        },
    )
    .await?;
    if commit {
        tx.commit().await.unwrap();
    } else {
        tx.rollback().await.unwrap();
    }
    Ok(written)
}

async fn count(store: &Store, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_version_that_names_another_predecessor_is_refused_and_writes_nothing() {
    if !admitted("a_version_that_names_another_predecessor_is_refused_and_writes_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application).await;
    let first = version(&application, None, true).await.unwrap();
    version(&application, Some(&first.deployment), true)
        .await
        .unwrap();
    let settings = RawValue::from_string(r#"{"hooks":["patient-view"]}"#.to_owned()).unwrap();
    let mut tx = application.pool().begin().await.unwrap();
    lock(&mut tx).await.unwrap();
    let refused = write(
        &mut tx,
        &NewVersion {
            deployment: Some(&first.deployment),
            preceding: Some(1),
            artefact_hash: &ARTEFACT,
            settings: &settings,
            set_by: "deployer",
            withdrawn: false,
        },
        signer().as_ref(),
        SinkView {
            highest: None,
            writable: true,
        },
    )
    .await;
    assert!(
        matches!(
            refused,
            Err(DeploymentError::Stale {
                preceding: 1,
                latest: 2
            })
        ),
        "{refused:?}"
    );
    tx.rollback().await.unwrap();
    assert_eq!(2, count(&owner, "deployment").await);
}

#[tokio::test]
async fn each_version_is_written_with_its_journal_entry_in_one_transaction() {
    if !admitted("each_version_is_written_with_its_journal_entry_in_one_transaction") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application).await;
    let first = version(&application, None, true).await.unwrap();
    assert_eq!(1, first.version);
    let second = version(&application, Some(&first.deployment), true)
        .await
        .unwrap();
    assert_eq!(
        (first.deployment.clone(), 2),
        (second.deployment.clone(), second.version)
    );
    assert_eq!(
        first.journal_seq + 1,
        second.journal_seq,
        "one entry per version"
    );
    let (journal_entry, entry_hash): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT d.journal_entry, o.entry_hash FROM deployment d, journal_outbox o \
         WHERE d.deployment_id = $1::uuid AND d.version = 2 AND o.seq = $2",
    )
    .bind(first.deployment.as_str())
    .bind(second.journal_seq)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(entry_hash, journal_entry, "the row names its journal entry");
    let mut conn = application.pool().acquire().await.unwrap();
    let now = current(&mut conn, &first.deployment)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(2, now.version, "the current version is the latest");
    drop(conn);
    version(&application, Some(&first.deployment), false)
        .await
        .unwrap();
    assert_eq!(
        (2, 2),
        (
            count(&owner, "deployment").await,
            count(&owner, "journal_outbox").await
        ),
        "a rolled-back write leaves neither the row nor its entry"
    );
    let unknown = DeploymentId::new("00000000-0000-4000-8000-000000000000");
    let refused = version(&application, Some(&unknown), false).await;
    assert!(matches!(
        refused,
        Err(DeploymentError::UnknownDeployment(_))
    ));
}

/// Writes the withdrawal of `deployment` after its version `preceding`.
async fn withdrawal(
    store: &Store,
    deployment: &DeploymentId,
    preceding: i32,
) -> Result<Written, DeploymentError> {
    let settings = RawValue::from_string(r#"{"hooks":["patient-view"]}"#.to_owned()).unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    lock(&mut tx).await.unwrap();
    let written = write(
        &mut tx,
        &NewVersion {
            deployment: Some(deployment),
            preceding: Some(preceding),
            artefact_hash: &ARTEFACT,
            settings: &settings,
            set_by: "deployer",
            withdrawn: true,
        },
        signer().as_ref(),
        SinkView {
            highest: None,
            writable: true,
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(written)
}

// NOTE: FerroHEALTH governance profile, "Deployments": a withdrawn deployment keeps its history and takes no further version.
#[tokio::test]
async fn a_withdrawn_deployment_keeps_its_versions_and_takes_no_further_one() {
    if !admitted("a_withdrawn_deployment_keeps_its_versions_and_takes_no_further_one") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application).await;
    let first = version(&application, None, true).await.unwrap();
    let withdrawn = withdrawal(&application, &first.deployment, 1)
        .await
        .unwrap();
    assert_eq!(2, withdrawn.version);
    let mut conn = application.pool().acquire().await.unwrap();
    let latest = current(&mut conn, &first.deployment)
        .await
        .unwrap()
        .unwrap();
    assert!(
        latest.withdrawn,
        "the latest version withdraws the deployment"
    );
    drop(conn);
    let refused = version(&application, Some(&first.deployment), true).await;
    assert!(
        matches!(refused, Err(DeploymentError::Withdrawn(_))),
        "{refused:?}"
    );
    let again = withdrawal(&application, &first.deployment, 2).await;
    assert!(
        matches!(again, Err(DeploymentError::Withdrawn(_))),
        "{again:?}"
    );
    assert_eq!(2, count(&owner, "deployment").await, "both versions stay");
}
