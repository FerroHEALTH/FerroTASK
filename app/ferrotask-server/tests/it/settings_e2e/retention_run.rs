// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retention run's periods read from the setting, and the access record of each settings step.

use super::*;

/// The SQL literal of `bytes`.
fn bytea(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut literal = String::from("decode('");
    for byte in bytes {
        write!(literal, "{byte:02x}").unwrap();
    }
    literal.push_str("', 'hex')");
    literal
}

/// Writes four rows of one chain, the first three recorded 400 days ago,
/// and an anchor over the first two, as the owner; returns the instance id.
async fn aged_chain(owner: &Store) -> String {
    const ID: [u8; 16] = [0xd2; 16];
    let instance = "d2d2d2d2-d2d2-d2d2-d2d2-d2d2d2d2d2d2";
    let now: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM date_trunc('microseconds', clock_timestamp())) * 1000000)::bigint",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    let mut prev: Option<[u8; 32]> = None;
    for (seq, age) in [400_i64, 400, 400, 1].into_iter().enumerate() {
        let seq = i64::try_from(seq).unwrap() + chain::ORIGIN;
        let recorded = now - age * 86_400_000_000;
        let hash = chain::hash(&Link {
            hash_algorithm: "sha-256",
            instance_id: ID,
            seq,
            prev_hash: prev,
            event_kind: "task_event",
            recorded_at_micros: recorded,
            artefact_kind: "tp",
            data_category: "default",
            key_id: None,
            seal_algorithm: None,
            body: b"{}",
        })
        .unwrap();
        let prev_literal = prev.map_or_else(|| "NULL".to_owned(), |prev| bytea(&prev));
        sqlx::raw_sql(AssertSqlSafe(format!(
            "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
             data_category, body, prev_hash, chain_hash, hash_algorithm) \
             VALUES ('{instance}', {seq}, 'task_event', \
             'epoch'::timestamptz + {recorded} * interval '1 microsecond', 'tp', 'default', \
             '\\x7b7d', {prev_literal}, {}, 'sha-256')",
            bytea(&hash)
        )))
        .execute(owner.pool())
        .await
        .unwrap();
        if seq == 2 {
            let signature = key()
                .unlock(&pgp::types::Password::empty())
                .unwrap()
                .sign(
                    &b"an anchor"[..],
                    ferrohealth_openpgp_pq::mode::Mode::Binary,
                )
                .unwrap();
            let packet = encode(&[signature], Encoding::Binary).unwrap();
            sqlx::raw_sql(AssertSqlSafe(format!(
                "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, \
                 signature, signature_algorithm, hash_algorithm) \
                 VALUES ('{instance}', 1, 2, {}, {}, {}, 'openpgp-v6-id30', 'sha-256')",
                bytea(&hash),
                bytea(key().fingerprint().as_bytes()),
                bytea(&packet)
            )))
            .execute(owner.pool())
            .await
            .unwrap();
        }
        prev = Some(hash);
    }
    instance.to_owned()
}

#[tokio::test]
async fn retention_run_reads_its_periods_from_the_setting_at_each_run() {
    if !admitted("retention_run_reads_its_periods_from_the_setting_at_each_run") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(
        "CREATE ROLE task_retention LOGIN PASSWORD 'task_retention' IN ROLE ferrotask_retention"
            .to_owned(),
    ))
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let rest = stores.postgres.url().split_once('@').unwrap().1.to_owned();
    let retention_store = Store::connect(
        &StoreOptions::from_url(
            "store.retention_url",
            &SecretUrl::new(format!("postgres://task_retention:task_retention@{rest}")),
        )
        .unwrap()
        .with_root_certificate(stores.postgres.ca().as_bytes().to_vec()),
        1,
    )
    .await
    .unwrap();
    let instance = aged_chain(&stores.owner).await;

    // The seeded three years keep every row.
    let first = retention::run(&retention_store).await.unwrap();
    assert_eq!((0, 1095), (first.deleted, first.default_days));

    // A one-year period, approved by the privacy officer, applies to the
    // next run of the same process.
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Retention).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Retention,
            seeded,
            r#"{"default_days":365,"floor_days":365,"floor_assessment":"DPIA-2026-14"}"#,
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
    let second = retention::run(&retention_store).await.unwrap();
    assert_eq!((2, 365), (second.deleted, second.default_days));
    let instance = instance.parse().unwrap();
    let head = history::verify(stores.owner.pool(), instance)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(4, head.seq, "the chain verifies from its anchor");
}

#[tokio::test]
async fn each_settings_step_taken_or_refused_writes_one_access_record() {
    if !admitted("each_settings_step_taken_or_refused_writes_one_access_record") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let (log, sink) = crate::access::memory();
    let service = recording(&stores, false, log);
    let seeded = version(&stores.application, Group::Cdr).await;
    let propose = |host: &'static str| {
        let service = &service;
        async move {
            let Committed::Proposed { proposal } = service
                .propose(
                    &admin("a1"),
                    Group::Cdr,
                    seeded,
                    &format!(r#"{{"base_url":"https://{host}.example/openehr/v1"}}"#),
                )
                .await
                .unwrap()
            else {
                panic!("a security change is proposed first");
            };
            proposal
        }
    };
    let mut proposals = vec![propose("cdr2").await];
    service.withdraw(&admin("a1"), proposals[0]).await.unwrap();
    proposals.push(propose("cdr3").await);
    service.refuse(&admin("a2"), proposals[1]).await.unwrap();
    proposals.push(propose("cdr4").await);
    let forbidden = service.approve(&admin("a1"), proposals[2]).await;
    assert!(
        matches!(forbidden, Err(Refusal::Forbidden(_))),
        "the proposer never approves: {forbidden:?}"
    );
    service.approve(&admin("a2"), proposals[2]).await.unwrap();
    let records = sink.records();
    let steps: Vec<String> = records
        .iter()
        .map(|record| {
            format!(
                "{} {} {:?} {}",
                record.request.operation,
                record.accessor.subject,
                record.outcome,
                record.request.resource.as_deref().unwrap_or_default()
            )
        })
        .collect();
    let [first, second, third] = [0, 1, 2].map(|at| proposals[at]);
    assert_eq!(
        vec![
            format!("settings_propose a1 Success settings/cdr/proposal/{first}"),
            format!("settings_withdraw a1 Success settings/cdr/proposal/{first}"),
            format!("settings_propose a1 Success settings/cdr/proposal/{second}"),
            format!("settings_refuse a2 Success settings/cdr/proposal/{second}"),
            format!("settings_propose a1 Success settings/cdr/proposal/{third}"),
            format!("settings_approve a1 MinorFailure settings/cdr/proposal/{third}"),
            format!("settings_approve a2 Success settings/cdr/proposal/{third}"),
        ],
        steps,
        "each step, taken or refused, names the person, the group and the step"
    );
    for record in &records {
        assert!(
            record
                .accessor
                .roles
                .iter()
                .any(|role| role.code == "administrator"),
            "the record names the role the step was taken under"
        );
        let text = crate::access::written(record);
        assert!(!text.contains(".example"), "no setting value is recorded");
    }
}

#[tokio::test]
async fn a_settings_step_whose_record_has_no_place_is_refused_before_it_commits() {
    if !admitted("a_settings_step_whose_record_has_no_place_is_refused_before_it_commits") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let current = version(&stores.application, Group::Journal).await;
    let unrecorded = recording(&stores, false, crate::access::full())
        .propose(
            &admin("a1"),
            Group::Journal,
            current,
            r#"{"publish_interval_seconds":5}"#,
        )
        .await;
    assert!(
        matches!(unrecorded, Err(Refusal::Unrecorded(_))),
        "{unrecorded:?}"
    );
    assert_eq!(
        current,
        version(&stores.application, Group::Journal).await,
        "a step whose record has no place is refused before it commits"
    );
}
