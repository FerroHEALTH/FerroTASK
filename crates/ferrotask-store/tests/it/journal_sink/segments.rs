// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The segments with their anchors, the signer's reads, and the replay of a settings seed and migration.

use super::*;

#[tokio::test]
async fn segments_expire_oldest_first_and_the_chain_verifies_from_the_oldest_anchor() {
    if !admitted("segments_expire_oldest_first_and_the_chain_verifies_from_the_oldest_anchor") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (directory, sink) = sink();
    let upload = commit(&store, application(), &typed("artefact_upload"), UNREAD)
        .await
        .unwrap();
    let approval = commit(&store, application(), &typed("approval"), UNREAD)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, \
         uploader, journal_entry) VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'cds', 'g', '1', '\\x7b7d', \
         ARRAY['author'], 'uploader', $1)",
    )
    .bind(upload.entry_hash.as_slice())
    .execute(owner.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, \
         action_classes, template_hashes, journal_entry) VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), \
         'approved', 'approver', 'clinical', 'safe', 'risk-1', '{}'::jsonb, ARRAY[]::bytea[], $1)",
    )
    .bind(approval.entry_hash.as_slice())
    .execute(owner.pool())
    .await
    .unwrap();
    publish(store.pool(), &sink, POLICY).await.unwrap();

    let mut views = Vec::new();
    for n in 0..3 {
        let view = SinkView {
            highest: highest(&sink).await,
            writable: true,
        };
        let anchored = anchor(signing.pool(), &sink, signer(), view, POLICY, None)
            .await
            .unwrap();
        assert_eq!(Outcome::Clean, anchored.published.outcome);
        views.push(anchored.anchor.seq);
        commit(
            &store,
            application(),
            &setting(n),
            SinkView {
                highest: highest(&sink).await,
                writable: true,
            },
        )
        .await
        .unwrap();
        publish(store.pool(), &sink, POLICY).await.unwrap();
    }
    let all = sink.records().await.unwrap().records;
    let whole = verify_chain(&all, &keyring()).unwrap();
    assert_eq!(1, whole.first_seq);

    let mut segments: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    segments.sort();
    assert_eq!(4, segments.len(), "the first segment and one per anchor");

    // The oldest segment expires whole: the chain verifies from the
    // anchor that opens the oldest remaining one.
    std::fs::remove_file(&segments[0]).unwrap();
    let remaining = sink.records().await.unwrap().records;
    let verified = verify_chain(&remaining, &keyring()).unwrap();
    assert_eq!(
        views[0], verified.first_seq,
        "from the oldest remaining anchor"
    );
    let (_, state) = verified.checkpoint.expect("a state checkpoint remains");
    let state: Checkpoint = serde_json::from_str(state.get()).unwrap();
    assert_eq!(
        1,
        state.approvals.len(),
        "the approval older than the segment"
    );
    assert_eq!(approval.seq, state.approvals[0].seq);
    assert_eq!(Some("approved"), state.approvals[0].row.state.as_deref());
    assert!(!state.settings.is_empty(), "the settings in force");

    // A segment missing out of order fails.
    std::fs::remove_file(&segments[2]).unwrap();
    let broken = sink.records().await.unwrap().records;
    let refused = verify_chain(&broken, &keyring()).unwrap_err();
    assert!(
        matches!(
            refused,
            ChainError::Gap { .. } | ChainError::MissingSegment { .. }
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_signer_reads_the_restated_tables_and_writes_none() {
    if !admitted("the_signer_reads_the_restated_tables_and_writes_none") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    for table in ferrotask_store::journal::segment::restated_tables() {
        run(&signing, format!("SELECT * FROM {table}"))
            .await
            .unwrap();
        for statement in [
            format!("DELETE FROM {table}"),
            format!("UPDATE {table} SET journal_entry = journal_entry"),
        ] {
            let refused = run(&signing, statement.clone()).await.unwrap_err();
            assert_eq!("42501", crate::support::sqlstate(&refused), "{statement}");
        }
    }
    let error = run(
        &signing,
        "UPDATE journal_outbox SET published_at = now(), superseded_by = 1 WHERE false",
    )
    .await;
    assert!(error.is_ok(), "the signer sets both marks");
}

#[tokio::test]
async fn a_replay_applies_a_settings_seed_and_a_settings_migration() {
    if !admitted("a_replay_applies_a_settings_seed_and_a_settings_migration") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await.unwrap();
    let seed = RawValue::from_string(
        r#"{"type":"settings_seed","schema_version":1,"groups":[["journal",{"publish_interval_seconds":2}],["locale",{}]]}"#
            .to_owned(),
    )
    .unwrap();
    let migration = RawValue::from_string(
        r#"{"type":"settings_migration","group":"journal","from":1,"to":2,"value":{"publish_interval_seconds":3}}"#
            .to_owned(),
    )
    .unwrap();
    let seeded = record(
        application(),
        "application",
        2,
        Some(first.entry_hash),
        &seed,
    );
    let migrated_entry = record(
        application(),
        "application",
        3,
        Some(seeded.entry_hash),
        &migration,
    );
    sink.append(&Record::Journal(seeded)).await.unwrap();
    sink.append(&Record::Journal(migrated_entry)).await.unwrap();
    enter_safe_mode(store.pool(), application(), highest(&sink).await)
        .await
        .unwrap();

    let report = replayed(store.pool(), &sink).await.unwrap();
    assert_eq!(
        vec![(2, Replayed::Applied), (3, Replayed::Applied)],
        report.entries
    );
    let rows: Vec<(String, i32, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT setting_group, schema_version, value::text, replaces, journal_seq FROM setting \
         WHERE journal_seq > 1 ORDER BY id",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    let seeded_journal: i64 = sqlx::query_scalar(
        "SELECT id FROM setting WHERE setting_group = 'journal' AND journal_seq = 2",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            (
                "journal".to_owned(),
                1,
                r#"{"publish_interval_seconds": 2}"#.to_owned(),
                None,
                2
            ),
            ("locale".to_owned(), 1, "{}".to_owned(), None, 2),
            (
                "journal".to_owned(),
                2,
                r#"{"publish_interval_seconds": 3}"#.to_owned(),
                Some(seeded_journal),
                3
            ),
        ],
        rows,
        "the seed's groups and the migration that replaces the seeded row"
    );
    let migrators: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT proposer FROM setting WHERE journal_seq > 1")
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        vec![ferrotask_store::settings::MIGRATE.to_owned()],
        migrators
    );
}

/// The parts of a state checkpoint the segment case reads.
#[derive(serde::Deserialize)]
struct Checkpoint {
    approvals: Vec<InForce>,
    settings: Vec<InForce>,
}

/// One row in force with the sequence of the entry that set it.
#[derive(serde::Deserialize)]
struct InForce {
    seq: i64,
    row: StateRow,
}

/// The state column of a restated row.
#[derive(serde::Deserialize)]
struct StateRow {
    state: Option<String>,
}
