// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The change lane's sink over the watch index against PostgreSQL (PROC
//! 2.0.0 draft, "Data requirements and change detection";
//! `docs/architecture.md` section 9.3): a commit of a composition whose
//! deployed template roots a watched archetype records the variable to
//! read again once per contribution, and a commit of an archetype no watch
//! names records nothing. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrotask_engine::cdr::{ContributionUid, EhrId};
use ferrotask_engine::change::{ChangeEvent, ChangedVersion, EventKind, FeedDomain, poll};
use ferrotask_server::watch::Watches;
use ferrotask_store::feed::ChangeSink;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::seal::Kek;
use ferrotask_store::subject;
use ferrotask_store::watch::{self, NewWatch};
use uuid::Uuid;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::change_e2e::{READ, lane};
use crate::deploy_e2e::run_sql;
use crate::executing::lookup;
use crate::settings_e2e::{Stores, admitted, stores};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const READING: &str = "openEHR-EHR-OBSERVATION.ferrotask_reading.v1";
const PROCEDURE: &str = "openEHR-EHR-ACTION.ferrotask_procedure.v1";
const READINGS: &str = "ferrotask.readings.v1";
const PROCEDURES: &str = "ferrotask.procedures.v1";

/// An OPT 1.4 document `id` whose composition roots `archetype`.
fn template(id: &str, rm_type: &str, archetype: &str) -> String {
    let occurrences = "<occurrences><lower_included>true</lower_included><upper_included>true</upper_included><lower_unbounded>false</lower_unbounded><upper_unbounded>false</upper_unbounded><lower>1</lower><upper>1</upper></occurrences>";
    let existence = "<existence><lower_included>true</lower_included><upper_included>true</upper_included><lower_unbounded>false</lower_unbounded><upper_unbounded>false</upper_unbounded><lower>1</lower><upper>1</upper></existence>";
    let cardinality = "<cardinality><is_ordered>false</is_ordered><is_unique>false</is_unique><interval><lower_included>true</lower_included><lower_unbounded>false</lower_unbounded><upper_unbounded>true</upper_unbounded><lower>0</lower></interval></cardinality>";
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<template xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns="http://schemas.openehr.org/v1"><language><terminology_id><value>ISO_639-1</value></terminology_id><code_string>en</code_string></language><template_id><value>{id}</value></template_id><concept>{id}</concept><definition><rm_type_name>COMPOSITION</rm_type_name>{occurrences}<node_id>at0000</node_id><attributes xsi:type="C_MULTIPLE_ATTRIBUTE"><rm_attribute_name>content</rm_attribute_name>{existence}<children xsi:type="C_ARCHETYPE_ROOT"><rm_type_name>{rm_type}</rm_type_name>{occurrences}<node_id>at0000</node_id><archetype_id><value>{archetype}</value></archetype_id></children>{cardinality}</attributes><archetype_id><value>openEHR-EHR-COMPOSITION.ferrotask_report.v1</value></archetype_id></definition></template>"#
    )
}

/// Stores the two templates and an execution with a live task plan scope
/// holding a watch on the readings of `EHR`; returns the execution.
async fn watched(stores: &Stores) -> Uuid {
    for (id, rm_type, archetype) in [
        (READINGS, "OBSERVATION", READING),
        (PROCEDURES, "ACTION", PROCEDURE),
    ] {
        let xml = template(id, rm_type, archetype);
        openehr_its::opt14::from_xml(&xml).unwrap();
        sqlx::query(
            "INSERT INTO template (content_hash, template_id, content) VALUES (sha256($2), $1, $2)",
        )
        .bind(id)
        .bind(xml.as_bytes())
        .execute(stores.owner.pool())
        .await
        .unwrap();
    }
    let execution = Uuid::from_u128(0x0a7c_e001);
    run_sql(&stores.owner, format!(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256('{execution}'::bytea), 'tp', 'plan', '1.0.0', '{execution}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
         {deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
         VALUES ('{execution}', sha256('{execution}'::bytea), 'group', 'active', '{{}}', {deployed_values})", deploy = crate::support::DEPLOY, deployed_columns = crate::support::DEPLOYED_COLUMNS, deployed_values = crate::support::DEPLOYED_VALUES
    )).await;
    let pool = stores.application.pool();
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let key = subject::key_for(pool, EHR, &lookup(), &kek).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let mut open = async |kind, record, enclosing| {
        scope::open(
            &mut tx,
            &NewScope {
                execution_id: execution,
                kind,
                record: Uuid::from_u128(record),
                branch: None,
                enclosing,
            },
        )
        .await
        .unwrap()
    };
    let work_plan = open(ScopeKind::WorkPlan, 0x0a7c_e001, None).await;
    let task_plan = open(ScopeKind::TaskPlan, 0x0a7c_e002, Some(work_plan)).await;
    watch::arm(
        &mut tx,
        &NewWatch {
            execution_id: execution,
            scope: task_plan,
            key_id: key.key_id(),
            archetype_id: READING,
            template_id: None,
            variable: "pressure",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    execution
}

fn commit(contribution: &str, template: &str) -> ChangeEvent {
    commit_of(EHR, contribution, template)
}

fn commit_of(ehr: &str, contribution: &str, template: &str) -> ChangeEvent {
    ChangeEvent {
        domain: FeedDomain::Clinical,
        seq: Some(1),
        kind: EventKind::Commit,
        ehr_id: Some(EhrId::new(ehr)),
        contribution: Some(ContributionUid::new(contribution)),
        committed_at: Some("2027-01-04T12:00:00Z".to_owned()),
        versions: vec![ChangedVersion {
            vo_id: Some("8e7f6a5b-1c2d-4e3f-9a8b-7c6d5e4f3a2b".to_owned()),
            kind: "COMPOSITION".to_owned(),
            template_id: Some(template.to_owned()),
            change_type: "249".to_owned(),
        }],
    }
}

async fn apply(stores: &Stores, sink: &Watches, event: &ChangeEvent) {
    let mut tx = stores.application.pool().begin().await.unwrap();
    sink.apply(&mut tx, std::slice::from_ref(event))
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn rereads(stores: &Stores, execution: Uuid) -> Vec<String> {
    watch::rereads(
        &mut stores.application.pool().acquire().await.unwrap(),
        execution,
    )
    .await
    .unwrap()
    .into_iter()
    .map(|reread| format!("{} {}", reread.variable, reread.contribution))
    .collect()
}

#[tokio::test]
async fn a_change_to_an_unwatched_archetype_records_no_read() {
    if !admitted("a_change_to_an_unwatched_archetype_records_no_read") {
        return;
    }
    let stores = stores().await;
    let execution = watched(&stores).await;
    let sink = Watches::new(Arc::new(lookup()));
    apply(&stores, &sink, &commit("c1::ferroehr.test::1", PROCEDURES)).await;
    assert_eq!(Vec::<String>::new(), rereads(&stores, execution).await);
}

#[tokio::test]
async fn a_change_to_a_watched_archetype_records_one_read_per_contribution() {
    if !admitted("a_change_to_a_watched_archetype_records_one_read_per_contribution") {
        return;
    }
    let stores = stores().await;
    let execution = watched(&stores).await;
    let sink = Watches::new(Arc::new(lookup()));
    let first = commit("c1::ferroehr.test::1", READINGS);
    apply(&stores, &sink, &first).await;
    apply(&stores, &sink, &first).await;
    apply(&stores, &sink, &commit("c2::ferroehr.test::1", READINGS)).await;
    assert_eq!(
        vec![
            "pressure c1::ferroehr.test::1",
            "pressure c2::ferroehr.test::1"
        ],
        rereads(&stores, execution).await
    );
}

/// The CDR's change feed of one readings commit per contribution of
/// `states`, each contribution's version in the lifecycle state beside it.
async fn feed_of(states: &[(&str, &str)]) -> MockServer {
    let server = MockServer::start().await;
    let events: Vec<String> = states
        .iter()
        .zip(1_u64..)
        .map(|((contribution, _), seq)| {
            format!(
                r#"{{"seq":{seq},"contribution_id":"{contribution}","ehr_id":"{EHR}","committed_at":"2026-11-02T09:15:00Z","versions":[{{"vo_id":"v{seq}","kind":"COMPOSITION","sys_version":1,"version_tree_id":"1","change_type":"249","template_id":"{READINGS}"}}]}}"#
            )
        })
        .collect();
    let page = |events: &str| {
        ResponseTemplate::new(200).set_body_raw(
            format!(r#"{{"reader":"ferrotask","events":[{events}]}}"#),
            "application/json",
        )
    };
    Mock::given(method("GET"))
        .and(path(READ))
        .respond_with(page(&events.join(",")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(READ))
        .respond_with(page(""))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{READ}/ack")))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let name = poll::committed().query().name().to_owned();
    Mock::given(method("PUT"))
        .and(path(format!("/openehr/v1/definition/query/{name}/1.0.0")))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    for ((contribution, state), seq) in states.iter().zip(1_u64..) {
        Mock::given(method("POST"))
            .and(path(format!("/openehr/v1/query/{name}/1.0.0")))
            .and(body_string_contains(*contribution))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(
                    r#"{{"meta":{{"_type":"RESULTSET","_schema_version":"1.0.0"}},"columns":[{{"name":"version_uid"}},{{"name":"lifecycle_state"}}],"rows":[["v{seq}::sys::1","{state}"]]}}"#
                ),
                "application/json",
            ))
            .mount(&server)
            .await;
    }
    server
}

// NOTE: PROC 2.0.0 draft, "Data requirements and change detection": an incomplete or abandoned version is no change, a complete, inactive or deleted one is.
#[tokio::test]
async fn a_feed_event_of_a_draft_reads_no_watch_again_and_is_acknowledged() {
    if !admitted("a_feed_event_of_a_draft_reads_no_watch_again_and_is_acknowledged") {
        return;
    }
    let stores = stores().await;
    let execution = watched(&stores).await;
    run_sql(
        &stores.owner,
        "INSERT INTO artefact_template (artefact_hash, template_hash) \
         SELECT d.artefact_hash, t.content_hash FROM deployment d, template t"
            .to_owned(),
    )
    .await;
    let server = feed_of(&[
        ("draft", "553"),
        ("given-up", "801"),
        ("finished", "532"),
        ("inactive", "800"),
        ("deleted", "523"),
    ])
    .await;
    let (lane, source) = lane(&stores, &server).await;
    let round = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        (5, Some(5)),
        (round.applied, round.acknowledged),
        "the position moves past a draft"
    );
    let mut read = rereads(&stores, execution).await;
    read.sort();
    assert_eq!(
        vec!["pressure deleted", "pressure finished", "pressure inactive"],
        read
    );
}

/// The EHRs of the reevaluation cases, none holding a subject key yet.
const PAGE_EHRS: [&str; 3] = [
    "1c2d3e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5",
    "2d3e4f5a-6b7c-4d8e-9fa0-b1c2d3e4f506",
    "3e4f5a6b-7c8d-4e9f-a0b1-c2d3e4f50617",
];

/// Stores the readings template and deploys a decision module a data
/// requirement of which names the readings archetype.
async fn reading_module(stores: &Stores) {
    let xml = template(READINGS, "OBSERVATION", READING);
    sqlx::query(
        "INSERT INTO template (content_hash, template_id, content) VALUES (sha256($2), $1, $2)",
    )
    .bind(READINGS)
    .bind(xml.as_bytes())
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let canonical = format!(r#"{{"data_requirements":[{{"archetype_id":"{READING}"}}]}}"#);
    sqlx::query(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256($1), 'cds', 'reading_module', '1.0.0', $1, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .bind(canonical.as_bytes())
    .execute(stores.owner.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
         VALUES ('dddddddd-0000-4000-8000-0000000000d7', 1, sha256($1), '{}', 'deployer', decode(repeat('dd', 32), 'hex'))",
    )
    .bind(canonical.as_bytes())
    .execute(stores.owner.pool())
    .await
    .unwrap();
}

/// A page of one readings commit for each EHR of [`PAGE_EHRS`].
fn reading_page() -> Vec<ChangeEvent> {
    PAGE_EHRS
        .iter()
        .zip(1_u64..)
        .map(|(ehr, seq)| ChangeEvent {
            seq: Some(seq),
            ..commit_of(ehr, &format!("c{seq}::ferroehr.test::1"), READINGS)
        })
        .collect()
}

fn reevaluating() -> Watches {
    Watches::new(Arc::new(lookup())).reevaluating(Arc::new(Kek::new("kek-1", &[0x4b; 32]).unwrap()))
}

/// The rows of `table` in all, and those written by the transaction `tx`.
async fn written(tx: &mut sqlx::PgConnection, table: &str) -> (i64, i64) {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT count(*), count(*) FILTER (WHERE xmin::text::bigint = \
         pg_current_xact_id()::text::bigint % 4294967296) FROM {table}"
    )))
    .fetch_one(&mut *tx)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_page_makes_its_subject_keys_and_marks_in_its_own_transaction() {
    if !admitted("a_page_makes_its_subject_keys_and_marks_in_its_own_transaction") {
        return;
    }
    let stores = stores().await;
    reading_module(&stores).await;
    let sink = reevaluating();
    let mut tx = stores.application.pool().begin().await.unwrap();
    sink.apply(&mut tx, &reading_page()).await.unwrap();
    assert_eq!(
        (3, 3),
        written(&mut tx, "subject_key").await,
        "the page's transaction writes every key of its three events, and no other transaction writes one"
    );
    assert_eq!((3, 3), written(&mut tx, "reevaluation").await);
    let statements: i64 = sqlx::query_scalar("SELECT count(DISTINCT cmin::text) FROM reevaluation")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        1, statements,
        "the page's transaction writes the marks of its three events in one statement"
    );
    tx.commit().await.unwrap();
    let writers: i64 = sqlx::query_scalar("SELECT count(DISTINCT xmin::text) FROM subject_key")
        .fetch_one(stores.application.pool())
        .await
        .unwrap();
    assert_eq!(
        1, writers,
        "a page of three events writes its keys in one transaction"
    );
}

#[tokio::test]
async fn a_page_that_rolls_back_leaves_no_subject_key() {
    if !admitted("a_page_that_rolls_back_leaves_no_subject_key") {
        return;
    }
    let stores = stores().await;
    reading_module(&stores).await;
    let sink = reevaluating();
    let mut tx = stores.application.pool().begin().await.unwrap();
    sink.apply(&mut tx, &reading_page()).await.unwrap();
    tx.rollback().await.unwrap();
    let left: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM subject_key), (SELECT count(*) FROM reevaluation)",
    )
    .fetch_one(stores.application.pool())
    .await
    .unwrap();
    assert_eq!((0, 0), left, "a rolled-back page leaves no key and no mark");
}
