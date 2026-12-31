// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A gap of the journal is passed only by a named person's acceptance, which
//! says what is missing and closes it (`docs/architecture.md` section 8.5).

use ferrotask_store::journal::EntryType;
use ferrotask_store::journal::gap::{GapError, accept_gap, find_gap};
use ferrotask_store::sink::SINK_LOCK;

use super::forks::run_owner_outbox_row;
use super::lift::{Case, case, global};
use super::*;

#[tokio::test]
async fn a_lost_sink_is_passed_only_by_an_acceptance_with_a_name_and_a_reason() {
    if !admitted("a_lost_sink_is_passed_only_by_an_acceptance_with_a_name_and_a_reason") {
        return;
    }
    let mut case = case().await;
    commit(&case.application, application(), &setting(2), UNREAD)
        .await
        .unwrap();
    highest_after_publish(&case.application, &case.sink).await;
    let (_empty, lost) = sink();
    case.sink = lost;
    case.entered(None).await;
    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(refused, LiftError::Lost { published: 2 }),
        "{refused:?}"
    );
    assert!(
        refused.to_string().contains("ferrotask journal accept-gap"),
        "the refusal names the act that accepts the gap: {refused}"
    );

    let nameless = case.accept(&case.sink, (" ", "the disk is gone")).await;
    assert!(matches!(nameless, Err(GapError::NoName)), "{nameless:?}");
    let reasonless = case.accept(&case.sink, ("officer-1", " ")).await;
    assert!(
        matches!(reasonless, Err(GapError::NoReason)),
        "{reasonless:?}"
    );
    let accepted = case
        .accept(&case.sink, ("officer-1", "the disk is gone"))
        .await
        .unwrap();
    assert_eq!(
        2, accepted.begun_with,
        "the journal begins with what is held"
    );
    assert_eq!(Outcome::Clean, accepted.published.outcome);
    let report = ferrotask_store::recovery::report(case.application.pool())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        vec![(accepted.entry, "officer-1", "the disk is gone")],
        report
            .accepted_gaps
            .iter()
            .map(|gap| (gap.seq, gap.accepted_by.as_str(), gap.reason.as_str()))
            .collect::<Vec<_>>(),
        "the acceptance stands in the journal and the restore report"
    );
    let again = find_gap(case.signer.pool(), &case.sink, &keyring()).await;
    assert!(matches!(again, Err(GapError::NoGap)), "{again:?}");
    case.anchored().await;
    case.lift()
        .await
        .expect("the lift once the gap is accepted by name");
}

#[tokio::test]
async fn an_acceptance_counts_for_the_safe_mode_it_was_made_in() {
    if !admitted("an_acceptance_counts_for_the_safe_mode_it_was_made_in") {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let stray = RoleKey {
        role: SigningRole::Application,
        key: Key::generate(&["FerroTASK stray journal <journal@ferrotask.invalid>"]).unwrap(),
    };
    case.sink
        .append(&Record::Journal(record(
            &stray,
            "application",
            2,
            Some(first),
            &setting(2),
        )))
        .await
        .unwrap();
    case.entered(highest(&case.sink).await).await;
    let waits = replayed(case.application.pool(), &case.sink).await;
    assert!(
        matches!(&waits, Err(ReplayError::UnknownKey(at)) if at.seq == 2),
        "{waits:?}"
    );
    case.anchored().await;
    let unread = |refused: &LiftError| matches!(refused, LiftError::UnknownKey(at) if at.seq == 2);
    let refused = case.lift().await.unwrap_err();
    assert!(unread(&refused), "{refused:?}");
    let accepted = case
        .accept(&case.sink, ("officer-1", "read by hand"))
        .await
        .unwrap();
    assert_eq!(0, accepted.begun_with, "the sink lacks nothing");
    let report = replayed(case.application.pool(), &case.sink).await.unwrap();
    assert_eq!(
        vec![(2, Replayed::Refused(Refusal::UnknownKey))],
        report.entries,
        "the replay goes past the entry once a person accepted it"
    );
    case.lift()
        .await
        .expect("the lift once the entry is accepted by name");
    let lifted = highest_after_publish(&case.application, &case.sink).await;

    case.entered(lifted).await;
    case.anchored().await;
    let refused = case.lift().await.unwrap_err();
    assert!(unread(&refused), "a later restore asks again: {refused:?}");

    let whole = keyring().with_retired(SigningRole::Application, stray.certificate());
    let refused = case.lift_under(&whole).await.unwrap_err();
    assert!(
        matches!(refused, LiftError::NotInForce(2)),
        "its certificate is back, and its change is still in force nowhere: {refused:?}"
    );
    accept_gap(
        case.signer.pool(),
        &case.sink,
        &whole,
        signer(),
        POLICY,
        ("officer-1", "made again by hand"),
    )
    .await
    .unwrap();
    case.lift_under(&whole)
        .await
        .expect("the lift once a person accepted that");
}

#[tokio::test]
async fn a_store_that_went_back_inside_a_safe_mode_leaves_it_by_an_acceptance() {
    if !admitted("a_store_that_went_back_inside_a_safe_mode_leaves_it_by_an_acceptance") {
        return;
    }
    let case = case().await;
    case.entered(highest(&case.sink).await).await;
    case.anchored().await;
    let view = SinkView {
        highest: highest_after_publish(&case.application, &case.sink).await,
        writable: true,
    };
    let halt = commit(&case.application, application(), &global("halt"), view)
        .await
        .unwrap();
    assert_eq!(
        Some(halt.seq),
        highest_after_publish(&case.application, &case.sink)
            .await
            .map(|head| head.seq)
    );
    // A standby that lacks the halt takes over, still in the same safe mode.
    run(
        &case.owner,
        format!("DELETE FROM journal_outbox WHERE seq = {0}; UPDATE journal_head SET seq = held.seq, entry_hash = held.entry_hash FROM (SELECT seq, entry_hash FROM journal_outbox ORDER BY seq DESC LIMIT 1) held WHERE journal_head.seq = {0}", halt.seq),
    )
    .await
    .unwrap();

    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(refused, LiftError::NotInForce(seq) if seq == halt.seq),
        "{refused:?}"
    );
    let gap = find_gap(case.signer.pool(), &case.sink, &keyring())
        .await
        .expect("the entry the lift asks for is one a person can accept");
    assert_eq!(
        vec![(halt.seq, Refusal::NotInForce, Some(EntryType::Halt))],
        gap.refused
            .iter()
            .map(|entry| (entry.seq, entry.refusal, entry.claims))
            .collect::<Vec<_>>()
    );
    case.accept(&case.sink, ("officer-1", "the halt is made again by hand"))
        .await
        .unwrap();
    case.lift()
        .await
        .expect("the lift once the entry is accepted by name");
}

#[tokio::test]
async fn a_publish_beside_the_read_is_no_gap() {
    if !admitted("a_publish_beside_the_read_is_no_gap") {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let second = record(application(), "application", 2, Some(first), &setting(2));
    run_owner_outbox_row(&case.owner, 2, &second).await;
    // Another process publishes entry 2, holding the sink lock over both writes.
    let mut publisher = case.application.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *publisher)
        .await
        .unwrap();
    let (pool, sink) = (
        case.signer.pool().clone(),
        Sink::File(FileSink::new(case.directory.path())),
    );
    let reading = tokio::spawn(async move { find_gap(&pool, &sink, &keyring()).await });
    waits(&case.owner).await;
    case.sink.append(&Record::Journal(second)).await.unwrap();
    sqlx::query("UPDATE journal_outbox SET published_at = clock_timestamp() WHERE seq = 2")
        .execute(&mut *publisher)
        .await
        .unwrap();
    publisher.commit().await.unwrap();
    let found = reading.await.unwrap();
    assert!(matches!(found, Err(GapError::NoGap)), "{found:?}");
}

/// Returns once a session waits for another's lock.
async fn waits(owner: &Store) {
    for _ in 0..100_000 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE cardinality(pg_blocking_pids(pid)) > 0",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the read does not wait for the publisher");
}

#[tokio::test]
async fn a_lost_sink_is_accepted_although_the_store_lacks_an_entry_a_replay_refused() {
    if !admitted("a_lost_sink_is_accepted_although_the_store_lacks_an_entry_a_replay_refused") {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    // The change is signed under the privacy key, which is no key of its role.
    let foreign = record(privacy(), "application", 2, Some(first), &setting(2));
    case.sink.append(&Record::Journal(foreign)).await.unwrap();
    case.entered(highest(&case.sink).await).await;
    replayed(case.application.pool(), &case.sink).await.unwrap();
    case.anchored().await;
    case.accept(&case.sink, ("officer-1", "read by hand"))
        .await
        .unwrap();
    case.lift().await.unwrap();
    passes_a_lost_sink(case, Refusal::WrongRoleKey).await;
}

#[tokio::test]
async fn a_lost_sink_is_accepted_although_the_store_lacks_an_upload_of_a_changed_template() {
    if !admitted("a_lost_sink_is_accepted_although_the_store_lacks_an_upload_of_a_changed_template")
    {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let entry = record(application(), "application", 2, Some(first), &setting(2));
    let hash = hex::encode(entry.entry_hash);
    case.sink.append(&Record::Journal(entry)).await.unwrap();
    case.entered(highest(&case.sink).await).await;
    // What the replay writes for an upload whose template the CDR now serves with another hash.
    run(
        &case.owner,
        format!(
            "INSERT INTO journal_refused (safe_mode_id, seq, entry_hash, reason, artefact_hash) \
             SELECT max(safe_mode_id), 2, '\\x{hash}', 'changed_opt', '\\x{hash}' FROM safe_mode; \
             UPDATE journal_head SET seq = 2, entry_hash = '\\x{hash}'"
        ),
    )
    .await
    .unwrap();
    case.anchored().await;
    case.lift()
        .await
        .expect("a changed template holds no lift, and no one accepts it by name");
    passes_a_lost_sink(case, Refusal::ChangedOpt).await;
}

/// Loses the sink of `case`, whose store lacks entry 2 because a replay
/// refused it as `refusal`, and leaves safe mode again through an
/// acceptance that names the entry.
async fn passes_a_lost_sink(mut case: Case, refusal: Refusal) {
    highest_after_publish(&case.application, &case.sink).await;
    let (_empty, lost) = sink();
    case.sink = lost;
    case.entered(None).await;
    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Lost { .. }), "{refused:?}");

    let found = find_gap(case.signer.pool(), &case.sink, &keyring())
        .await
        .unwrap();
    assert_eq!(
        vec![(2, refusal.name())],
        found
            .missing
            .iter()
            .map(|entry| (entry.seq, entry.reason.as_str()))
            .collect::<Vec<_>>()
    );
    let accepted = case
        .accept(&case.sink, ("officer-1", "the disk is gone"))
        .await
        .expect("the gap closes although entry 2 is nowhere");
    let named: (i64, i64) = sqlx::query_as(
        "SELECT (body #>> '{missing,0,seq}')::bigint, (body ->> 'begins_at')::bigint FROM ( \
           SELECT convert_from(entry, 'UTF8')::jsonb -> 'entry' AS body FROM journal_outbox \
           WHERE seq = $1 AND superseded_by IS NULL) acceptance",
    )
    .bind(accepted.entry)
    .fetch_one(case.owner.pool())
    .await
    .unwrap();
    let records = case.sink.records().await.unwrap();
    assert_eq!(
        (2, records.journal().next().unwrap().seq),
        named,
        "the acceptance names what is missing and where the journal begins again"
    );
    verify_chain(&records.records, &keyring()).expect("the new journal verifies by itself");
    case.anchored().await;
    case.lift()
        .await
        .expect("the lift once the gap is accepted by name");
}
