// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The schema migration of the settings, and the health document and served binary that report it.

use super::*;

#[expect(
    clippy::unnecessary_wraps,
    reason = "a migration step has the signature Migration names"
)]
fn unchanged(value: &str) -> Result<String, &'static str> {
    Ok(value.to_owned())
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "a migration step has the signature Migration names"
)]
fn limits_v2(value: &str) -> Result<String, &'static str> {
    Ok(value.replace("per_cds_client", "per_cds_client_v2"))
}

#[tokio::test]
async fn an_unknown_schema_version_is_refused_and_named_in_the_health_document() {
    if !admitted("an_unknown_schema_version_is_refused_and_named_in_the_health_document") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let partial = [Migration {
        group: Group::Limits,
        from: SCHEMA_VERSION,
        to: SCHEMA_VERSION + 1,
        step: limits_v2,
    }];
    let refused = run_to(
        &stores.owner,
        &stores.lane(&stores.owner),
        &partial,
        SCHEMA_VERSION + 1,
    )
    .await;
    assert!(
        matches!(
            &refused,
            Err(ferrotask_server::settings::migrate::MigrateError::NoPath { .. })
        ),
        "a group with no path stops the run: {refused:?}"
    );
    assert_eq!(
        1,
        count(&stores.owner, "journal_outbox").await,
        "before anything is written"
    );
    let fixture: Vec<Migration> = Group::ALL
        .into_iter()
        .map(|group| Migration {
            group,
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION + 1,
            step: if group == Group::Limits {
                limits_v2
            } else {
                unchanged
            },
        })
        .collect();
    let report = run_to(
        &stores.owner,
        &stores.lane(&stores.owner),
        &fixture,
        SCHEMA_VERSION + 1,
    )
    .await
    .unwrap();
    assert_eq!(
        Group::ALL.len(),
        report.migrated.len(),
        "every group migrated"
    );
    assert_eq!(
        1 + 12,
        count(&stores.owner, "journal_outbox").await,
        "one entry per group"
    );
    let migrated: (i32, String) = sqlx::query_as(
        "SELECT schema_version, value::text FROM setting WHERE setting_group = 'limits' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(SCHEMA_VERSION + 1, migrated.0, "limits at the new version");
    assert!(
        migrated.1.contains("per_cds_client_v2"),
        "by the fixture step"
    );
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    assert!(
        matches!(cache.current(), Err(Unavailable::UnknownSchema { version, .. }) if version == SCHEMA_VERSION + 1),
        "this build refuses version 2"
    );
    let indicator = SettingsIndicator::new(Arc::clone(&cache));
    let outcome = ferrohealth_health::registry::HealthIndicator::check(&indicator).await;
    assert_eq!(
        ferrohealth_health::document::State::Down,
        outcome.state(),
        "not ready"
    );
    assert!(
        outcome.detail().unwrap().contains("schema version 2"),
        "{:?}",
        outcome.detail()
    );
}

#[tokio::test]
async fn a_row_approved_after_the_plan_is_migrated_and_never_overwritten() {
    if !admitted("a_row_approved_after_the_plan_is_migrated_and_never_overwritten") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let fixture: Vec<Migration> = Group::ALL
        .into_iter()
        .map(|group| Migration {
            group,
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION + 1,
            step: if group == Group::Limits {
                limits_v2
            } else {
                unchanged
            },
        })
        .collect();
    let planned = plan(&stores.owner, &fixture, SCHEMA_VERSION + 1)
        .await
        .unwrap();
    assert_eq!(
        Group::ALL.len(),
        planned.groups().len(),
        "every group is behind"
    );
    let seeded = version(&stores.application, Group::Limits).await;
    let Committed::Approved { version: between } = service(&stores, false)
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":3,"per_api_client":3}"#,
        )
        .await
        .unwrap()
    else {
        panic!("at once");
    };
    let migrated = apply(&stores.owner, &stores.lane(&stores.owner), &planned)
        .await
        .unwrap();
    assert_eq!(
        Group::ALL.len(),
        migrated.len(),
        "every group migrated once"
    );
    let (replaces, value): (i64, String) = sqlx::query_as(
        "SELECT replaces, value::text FROM setting WHERE setting_group = 'limits' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        between, replaces,
        "the migration replaces the row approved in between"
    );
    assert!(
        value.contains(r#""per_cds_client_v2": 3"#),
        "migrated from that row's value: {value}"
    );
    let rerun = apply(&stores.owner, &stores.lane(&stores.owner), &planned)
        .await
        .unwrap();
    assert!(
        rerun.is_empty(),
        "a second run of the plan migrates nothing"
    );
    assert_eq!(
        1 + 1 + 12,
        count(&stores.owner, "journal_outbox").await,
        "the seed, the change and one migration per group"
    );
}

#[tokio::test]
async fn the_served_binary_reports_the_settings_and_the_snapshot_opt_in() {
    if !admitted("the_served_binary_reports_the_settings_and_the_snapshot_opt_in") {
        return;
    }
    let stores = stores().await;
    let ca = file(stores.postgres.ca());
    let root = ca.path().display();
    let owner = format!("{}&sslrootcert={root}", stores.postgres.url());
    let (_, rest) = stores
        .postgres
        .url()
        .split_once('@')
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    let application = format!("postgres://task_app:task_app@{rest}&sslrootcert={root}");
    let journal = Journal::of(key());
    let address = free_address();
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"{application}\"\nowner_url = \"{owner}\"\n\
         [keys]\n{}{}",
        journal.key_line(),
        journal.sink_table()
    ));
    let output = job(config.path(), &["migrate"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("the retention settings are seeded at their defaults"),
        "{stdout}"
    );
    let log = tempfile::NamedTempFile::new().unwrap();
    let server = serve_logged(config.path(), address, log.path());
    // NOTE: FerroTASK #277, docs/architecture.md section 25.11: a replica reads the
    // settings within one tick of starting.
    let info = eventually(address, "/health/info", "\"settings_version\"").await;
    assert!(info.contains("\"settings_version\""), "{info}");
    assert!(
        info.contains("\"settings_at_default\"") && info.contains("\"retention\""),
        "{info}"
    );
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::DecisionRecord).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::DecisionRecord,
            seeded,
            r#"{"value_snapshots":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    service
        .approve(&Person::new("o1", [Role::PrivacyOfficer]), proposal)
        .await
        .unwrap();
    let readiness = eventually(address, "/health/readiness", "degraded").await;
    assert!(
        readiness.contains(SNAPSHOTS) && readiness.contains("degraded"),
        "{readiness}"
    );
    assert!(readiness.contains(SETTINGS), "{readiness}");
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "{status:?}");
}
