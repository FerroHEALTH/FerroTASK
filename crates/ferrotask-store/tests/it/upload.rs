// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact upload with its journal entry, and its replay after a
//! restore (`docs/architecture.md` section 25.1, step 2): applied again when
//! the CDR serves every template with the hash the entry names, and refused
//! as `changed_opt`, applied nowhere, when it serves one with another hash.

use std::collections::BTreeMap;

use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{DefinitionKey, Key as _};
use ferrotask_store::journal::publish::{Outcome, publish};
use ferrotask_store::journal::replay::{Refusal, Replayed, replay};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::store::Store;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};

use crate::journal_sink::{POLICY, UNREAD, application, highest, keyring, sink};
use crate::support::{Served, admitted, application_store, login_as, migrated};

const MODULE: &[u8] = br#"{"_type":"DECISION_MODULE","id":"ferrotask_test"}"#;
const AUTHENTICATION: &[u8] = br#"{"digest":{"algorithm":"sha-256","value":"00"}}"#;
const TEMPLATE_ID: &str = "ferrotask.follow_up.v1";
const OPT: &[u8] =
    b"<template><template_id><value>ferrotask.follow_up.v1</value></template_id></template>";

async fn uploaded(store: &Store) -> [u8; 32] {
    let mut tx = store.pool().begin().await.unwrap();
    let hash = upload(
        &mut tx,
        application(),
        UNREAD,
        &Upload {
            kind: ArtefactKind::Cds,
            declared_id: "ferrotask_test",
            version_label: "1.0.0",
            canonical: MODULE,
            authentication: Some(AUTHENTICATION),
            authors: &["author-1".to_owned()],
            uploader: "uploader-1",
            dependencies: &[],
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: OPT,
            }],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    hash
}

async fn artefacts(store: &Store) -> Vec<(Vec<u8>, String, Vec<u8>, Option<Vec<u8>>)> {
    sqlx::query_as(
        "SELECT content_hash, kind, canonical, authentication FROM artefact ORDER BY content_hash",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_replayed_upload_applies_again_only_when_the_cdr_serves_the_same_template() {
    if !admitted("a_replayed_upload_applies_again_only_when_the_cdr_serves_the_same_template") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (_directory, sink) = sink();
    let hash = uploaded(&store).await;
    let held: (Vec<u8>, String) = sqlx::query_as("SELECT content_hash, template_id FROM template")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(TEMPLATE_ID, held.1, "the template is stored by its hash");
    assert_eq!(
        Some(AUTHENTICATION.to_vec()),
        artefacts(&store).await[0].3,
        "the module's authentication is stored beside its canonical bytes"
    );
    assert_eq!(
        Outcome::Clean,
        publish(store.pool(), &sink, POLICY).await.unwrap().outcome
    );

    // A store restored with none of it, and a CDR serving the same OPT.
    let (same_postgres, same_owner) = migrated().await;
    let same = login_as(&same_postgres, &same_owner, "ferrotask_application").await;
    enter_safe_mode(same.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let served = Served(BTreeMap::from([(TEMPLATE_ID.to_owned(), OPT.to_vec())]));
    let report = replay(same.pool(), &sink, &keyring(), &served)
        .await
        .unwrap();
    assert!(
        report
            .entries
            .iter()
            .all(|(_, replayed)| *replayed == Replayed::Applied),
        "{report:?}"
    );
    assert_eq!(artefacts(&store).await, artefacts(&same).await);

    // Another, whose CDR now serves the template with another hash.
    let (changed_postgres, changed_owner) = migrated().await;
    let changed = login_as(&changed_postgres, &changed_owner, "ferrotask_application").await;
    enter_safe_mode(changed.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let edited = Served(BTreeMap::from([(
        TEMPLATE_ID.to_owned(),
        b"<template>another</template>".to_vec(),
    )]));
    let report = replay(changed.pool(), &sink, &keyring(), &edited)
        .await
        .unwrap();
    assert!(
        report
            .entries
            .iter()
            .any(|(_, replayed)| *replayed == Replayed::Refused(Refusal::ChangedOpt)),
        "{report:?}"
    );
    assert!(artefacts(&changed).await.is_empty(), "applied nowhere");
    let refused: Vec<(String, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT reason, artefact_hash FROM journal_refused")
            .fetch_all(changed.pool())
            .await
            .unwrap();
    assert_eq!(
        vec![("changed_opt".to_owned(), Some(hash.to_vec()))],
        refused,
        "the refusal names the artefact"
    );
    let outbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM journal_outbox \
         WHERE convert_from(entry, 'UTF8')::jsonb -> 'entry' ->> 'type' = 'artefact_upload'",
    )
    .fetch_one(changed.pool())
    .await
    .unwrap();
    assert_eq!(0, outbox, "the refused entry holds no outbox row");
    let report = ferrotask_store::recovery::report(changed.pool())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        vec![hash],
        report.changed_opt_artefacts,
        "the restore report lists the refused artefact"
    );

    // A CDR that serves the template no more refuses it the same way.
    let (gone_postgres, gone_owner) = migrated().await;
    let gone = login_as(&gone_postgres, &gone_owner, "ferrotask_application").await;
    enter_safe_mode(gone.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let report = replay(gone.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert!(
        report
            .entries
            .iter()
            .any(|(_, replayed)| *replayed == Replayed::Refused(Refusal::ChangedOpt))
    );
}

/// A work plan and a task definition it uses, invented for the case.
const USING_PLAN: &str = "org.example::openEHR-PROC-WORK_PLAN.round.v1.0.0";
const USED_TASK: &str = "org.example::openEHR-PROC-TASK_DEFINITION.observe.v1.0.0";

/// Lists the declared ids of the artefacts whose dependencies name
/// `dependency`.
async fn dependents(store: &Store, dependency: &str) -> Vec<String> {
    let mut conn = store.pool().acquire().await.unwrap();
    ferrotask_store::library::list(
        &mut conn,
        None,
        Some(dependency),
        DefinitionKey::DEFAULT,
        ferrotask_store::page::Window::ALL,
    )
    .await
    .unwrap()
    .into_iter()
    .map(|stored| stored.declared_id)
    .collect()
}

#[tokio::test]
async fn a_definition_is_listed_by_each_dependency_its_upload_and_its_replay_record() {
    if !admitted("a_definition_is_listed_by_each_dependency_its_upload_and_its_replay_record") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let (_directory, sink) = sink();
    let mut tx = store.pool().begin().await.unwrap();
    upload(
        &mut tx,
        application(),
        UNREAD,
        &Upload {
            kind: ArtefactKind::Tp,
            declared_id: USING_PLAN,
            version_label: "1.0.0",
            canonical: br#"{"_type":"WORK_PLAN"}"#,
            authentication: None,
            authors: &["author-1".to_owned()],
            uploader: "uploader-1",
            dependencies: &[USED_TASK.to_owned()],
            templates: &[],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    uploaded(&store).await;
    assert_eq!(
        vec![USING_PLAN.to_owned()],
        dependents(&store, USED_TASK).await
    );
    assert!(
        dependents(&store, USING_PLAN).await.is_empty(),
        "a definition names no definition that uses it"
    );
    assert_eq!(
        Outcome::Clean,
        publish(store.pool(), &sink, POLICY).await.unwrap().outcome
    );
    let (restored_postgres, restored_owner) = migrated().await;
    let restored = login_as(&restored_postgres, &restored_owner, "ferrotask_application").await;
    enter_safe_mode(restored.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let served = Served(BTreeMap::from([(TEMPLATE_ID.to_owned(), OPT.to_vec())]));
    replay(restored.pool(), &sink, &keyring(), &served)
        .await
        .unwrap();
    assert_eq!(
        vec![USING_PLAN.to_owned()],
        dependents(&restored, USED_TASK).await,
        "the replayed entry records the dependencies it names"
    );
}
