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
use ferrotask_engine::change::{ChangeEvent, ChangedVersion, EventKind, FeedDomain};
use ferrotask_server::watch::Watches;
use ferrotask_store::feed::ChangeSink;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use ferrotask_store::watch::{self, NewWatch};
use uuid::Uuid;

use crate::settings_e2e::{Stores, admitted, stores};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const READING: &str = "openEHR-EHR-OBSERVATION.ferrotask_reading.v1";
const PROCEDURE: &str = "openEHR-EHR-ACTION.ferrotask_procedure.v1";
const READINGS: &str = "ferrotask.readings.v1";
const PROCEDURES: &str = "ferrotask.procedures.v1";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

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
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256('{execution}'::bytea), 'tp', 'plan', '1.0.0', '{execution}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
         {deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
         VALUES ('{execution}', sha256('{execution}'::bytea), 'group', 'active', '{{}}', {deployed_values})", deploy = crate::support::DEPLOY, deployed_columns = crate::support::DEPLOYED_COLUMNS, deployed_values = crate::support::DEPLOYED_VALUES
    )))
    .execute(stores.owner.pool())
    .await
    .unwrap();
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
    ChangeEvent {
        domain: FeedDomain::Clinical,
        seq: Some(1),
        kind: EventKind::Commit,
        ehr_id: Some(EhrId::new(EHR)),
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
    sink.apply(&mut tx, event).await.unwrap();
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
