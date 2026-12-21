// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact upload with its journal entry, and its replay after a
//! restore (`docs/architecture.md` section 25.1, step 2): applied again when
//! the CDR serves every template with the hash the entry names, and refused
//! as `changed_opt`, applied nowhere, when it serves one with another hash.

use std::collections::BTreeMap;

use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{DefinitionKey, Key as _};
use ferrotask_store::journal::publish::{Outcome, publish};
use ferrotask_store::journal::replay::{Refusal, Replayed, replay};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::library::Filter;
use ferrotask_store::lifecycle::{self, Move};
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
    listed(
        store,
        &Filter {
            dependency: Some(dependency.to_owned()),
            ..Filter::default()
        },
    )
    .await
}

/// Lists the declared ids of the artefacts `filter` selects, in upload
/// order.
async fn listed(store: &Store, filter: &Filter) -> Vec<String> {
    let mut conn = store.pool().acquire().await.unwrap();
    ferrotask_store::library::list(
        &mut conn,
        filter,
        DefinitionKey::DEFAULT,
        |_kind, _declared_id| true,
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

/// A work plan of another namespace and the decision module of the task
/// definition's concept, invented for the case.
const OTHER_PLAN: &str = "org.other::openEHR-PROC-WORK_PLAN.round.v2.0.0-rc.1";
const MODULE_ID: &str = "org.example::observe.v1.0.0";

/// Uploads `canonical` as the artefact `declared_id` of `kind`, naming
/// `dependencies`, and returns its content hash.
async fn stored(
    store: &Store,
    kind: ArtefactKind,
    declared_id: &str,
    canonical: &[u8],
    dependencies: &[String],
) -> [u8; 32] {
    let mut tx = store.pool().begin().await.unwrap();
    let hash = upload(
        &mut tx,
        application(),
        UNREAD,
        &Upload {
            kind,
            declared_id,
            version_label: "1.0.0",
            canonical,
            authentication: None,
            authors: &["author-1".to_owned()],
            uploader: "uploader-1",
            dependencies,
            templates: &[],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    hash
}

/// Uploads the plan that uses the task definition, the task definition,
/// the plan of the other namespace and the module, in that order, and
/// returns the task definition's content hash.
async fn four_artefacts(store: &Store) -> [u8; 32] {
    stored(
        store,
        ArtefactKind::Tp,
        USING_PLAN,
        br#"{"_type":"WORK_PLAN","description":{"lifecycle_state":"published"}}"#,
        &[USED_TASK.to_owned()],
    )
    .await;
    let task = stored(
        store,
        ArtefactKind::Tp,
        USED_TASK,
        br#"{"_type":"TASK_DEFINITION","description":{"lifecycle_state":"release_candidate"}}"#,
        &[],
    )
    .await;
    stored(
        store,
        ArtefactKind::Tp,
        OTHER_PLAN,
        br#"{"_type":"WORK_PLAN","description":{"lifecycle_state":"release_candidate"}}"#,
        &[],
    )
    .await;
    stored(
        store,
        ArtefactKind::Cds,
        MODULE_ID,
        br#"{"_type":"DECISION_MODULE","description":{"lifecycle_state":"published"}}"#,
        &[],
    )
    .await;
    task
}

/// The filter of the lifecycle state `state` alone.
fn in_state(state: LifecycleState) -> Filter {
    Filter {
        lifecycle_state: Some(state),
        ..Filter::default()
    }
}

#[tokio::test]
async fn the_definitions_are_listed_by_each_part_of_their_identifier() {
    if !admitted("the_definitions_are_listed_by_each_part_of_their_identifier") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    four_artefacts(&store).await;
    let namespace = |value: &str| Filter {
        namespace: Some(value.to_owned()),
        ..Filter::default()
    };
    let concept = |value: &str| Filter {
        concept: Some(value.to_owned()),
        ..Filter::default()
    };
    let class = |value: DefinitionClass| Filter {
        class: Some(value),
        ..Filter::default()
    };

    assert_eq!(
        vec![USING_PLAN, USED_TASK, MODULE_ID],
        listed(&store, &namespace("org.example")).await,
        "a namespace selects the definitions and the modules in it"
    );
    assert_eq!(
        vec![OTHER_PLAN],
        listed(&store, &namespace("org.other")).await
    );
    assert_eq!(
        Vec::<String>::new(),
        listed(&store, &namespace("org")).await,
        "a namespace is matched whole"
    );
    assert_eq!(
        vec![USING_PLAN, OTHER_PLAN],
        listed(&store, &concept("round")).await,
        "a concept selects every version and namespace"
    );
    assert_eq!(
        vec![USED_TASK, MODULE_ID],
        listed(&store, &concept("observe")).await
    );
    assert_eq!(
        vec![USING_PLAN, OTHER_PLAN],
        listed(&store, &class(DefinitionClass::WorkPlan)).await
    );
    assert_eq!(
        vec![USED_TASK],
        listed(&store, &class(DefinitionClass::TaskDefinition)).await,
        "a module has no definition class"
    );
    let kind = |value: ArtefactKind| Filter {
        kind: Some(value),
        ..Filter::default()
    };
    assert_eq!(
        vec![MODULE_ID],
        listed(&store, &kind(ArtefactKind::Cds)).await,
        "a kind tells the modules from the definitions"
    );
    assert_eq!(
        vec![USING_PLAN, USED_TASK, OTHER_PLAN],
        listed(&store, &kind(ArtefactKind::Tp)).await
    );
    assert_eq!(
        vec![USED_TASK],
        listed(
            &store,
            &Filter {
                namespace: Some("org.example".to_owned()),
                concept: Some("observe".to_owned()),
                class: Some(DefinitionClass::TaskDefinition),
                ..Filter::default()
            }
        )
        .await,
        "the filters given all hold"
    );
}

#[tokio::test]
async fn the_definitions_are_listed_by_the_lifecycle_state_they_are_in() {
    if !admitted("the_definitions_are_listed_by_the_lifecycle_state_they_are_in") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let task = four_artefacts(&store).await;
    assert_eq!(
        vec![USING_PLAN, MODULE_ID],
        listed(&store, &in_state(LifecycleState::Published)).await,
        "the state the description declares"
    );
    let using = |state: LifecycleState| Filter {
        dependency: Some(USED_TASK.to_owned()),
        lifecycle_state: Some(state),
        ..Filter::default()
    };
    assert_eq!(
        vec![USING_PLAN],
        listed(&store, &using(LifecycleState::Published)).await
    );
    assert_eq!(
        Vec::<String>::new(),
        listed(&store, &using(LifecycleState::ReleaseCandidate)).await,
        "a dependency combines with a state"
    );

    let mut tx = store.pool().begin().await.unwrap();
    lifecycle::set(
        &mut tx,
        application(),
        UNREAD,
        &Move {
            artefact: &task,
            state: "rejected",
            set_by: "author-1",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        vec![USED_TASK],
        listed(&store, &in_state(LifecycleState::Rejected)).await,
        "a move supersedes the declared state"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    let read = ferrotask_store::library::read(&mut conn, &task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(LifecycleState::Rejected),
        read.lifecycle_state,
        "a read names the state the move set"
    );
    assert_eq!(
        vec![OTHER_PLAN],
        listed(&store, &in_state(LifecycleState::ReleaseCandidate)).await
    );
}

/// Lists the declared ids of the artefacts `readable` admits that `window`
/// selects, in upload order.
async fn paged(
    store: &Store,
    readable: impl Fn(ArtefactKind, &str) -> bool,
    window: ferrotask_store::page::Window,
) -> Vec<String> {
    let mut conn = store.pool().acquire().await.unwrap();
    ferrotask_store::library::list(
        &mut conn,
        &Filter::default(),
        DefinitionKey::DEFAULT,
        readable,
        window,
    )
    .await
    .unwrap()
    .into_iter()
    .map(|stored| stored.declared_id)
    .collect()
}

// NOTE: PROC 2.0.0 draft, "Definition operations": `list_definitions` answers what the caller may read, so the grant decides before the page is cut.
#[tokio::test]
async fn the_grant_decides_before_the_definitions_are_paged() {
    if !admitted("the_grant_decides_before_the_definitions_are_paged") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    four_artefacts(&store).await;
    let readable = |_kind: ArtefactKind, declared_id: &str| declared_id != USING_PLAN;
    let page = |offset| ferrotask_store::page::Window::new(offset, 2);
    assert_eq!(
        vec![USED_TASK, OTHER_PLAN],
        paged(&store, readable, page(0)).await,
        "the first page is full though the grant hides the first artefact"
    );
    assert_eq!(
        vec![MODULE_ID],
        paged(&store, readable, page(2)).await,
        "the second page holds the next readable artefact, short as the last"
    );
    assert!(
        paged(&store, readable, page(4)).await.is_empty(),
        "no page lies past the last readable artefact"
    );
    assert_eq!(
        vec![USED_TASK, MODULE_ID],
        paged(
            &store,
            |kind, declared_id| kind == ArtefactKind::Cds || declared_id == USED_TASK,
            ferrotask_store::page::Window::ALL
        )
        .await,
        "the grant answers by the artefact's kind and identifier"
    );
}
