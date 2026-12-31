// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal outbox and the change feed across a restore: a commit
//! whose mark the restore lost, an erase event parked in a sink outage,
//! and a CDR that serves only after its cursor.

use ferrotask_engine::change::poll;

use super::*;

/// The journal sequences the store holds, in order.
async fn outbox(stores: &Stores) -> Vec<i64> {
    sqlx::query_scalar("SELECT seq FROM journal_outbox ORDER BY seq")
        .fetch_all(stores.owner.pool())
        .await
        .unwrap()
}

/// Whether the store marks entry `seq` published.
async fn marked(stores: &Stores, seq: i64) -> bool {
    sqlx::query_scalar("SELECT published_at IS NOT NULL FROM journal_outbox WHERE seq = $1")
        .bind(seq)
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_restore_between_a_commit_and_its_mark_replays_the_later_entries_and_stays_lifted() {
    if !admitted(
        "a_restore_between_a_commit_and_its_mark_replays_the_later_entries_and_stays_lifted",
    ) {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let halts = HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    );
    let halted = halts
        .halt(&clinician(), Scope::Global, "a recall of the guideline")
        .await
        .unwrap();
    // The restore point lies after the halt's commit and before its mark.
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;
    lane.pass(POLICY).await.unwrap();
    let released = halts
        .release(&clinician(), Scope::Global, "the recall is withdrawn")
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    assert!(
        !marked(&stores, halted).await,
        "the restored store holds the halt unmarked"
    );
    let signer = signer();
    let privacy = privacy_key();
    let lane = anchored(&stores, &signer).await;
    lane.pass(POLICY).await.unwrap();
    assert!(
        marked(&stores, halted).await,
        "the publisher marks the row the sink holds"
    );
    let before = outbox(&stores).await;

    let server = MockServer::start().await;
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &stub_adapter(&server),
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the release");
    assert_eq!(
        vec![(released, Replayed::Applied)],
        report.entries,
        "the release is applied under its original sequence"
    );
    let mut expected = before.clone();
    expected.push(released);
    expected.sort_unstable();
    assert_eq!(
        expected,
        outbox(&stores).await,
        "the replay writes no new journal entry"
    );

    let halts = HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    );
    lane.read_sink(&certified(&privacy, &signer)).await.unwrap();
    halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    let pass = lane.pass(POLICY).await.unwrap();
    assert_eq!(
        None, pass.entered,
        "the next publisher run finds no restore"
    );
    assert!(
        matches!(
            pass.published.outcome,
            ferrotask_store::journal::publish::Outcome::Clean
        ),
        "{:?}",
        pass.published.outcome
    );
    assert!(!matches!(
        lane.check().await.unwrap().finding,
        Finding::SafeMode(_)
    ));
    let in_force = halts.in_force().await.unwrap();
    assert!(!in_force.safe_mode, "safe mode stays lifted");
    assert!(!in_force.global, "the replayed release holds");
}

/// A change lane over the reference CDR that publishes through `journal`.
fn feed_lane(stores: &Stores, cdr: &ItsRestCdr, journal: Arc<Lane>) -> ChangeLane<Watches> {
    ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        journal,
        cdr.clone(),
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
        crate::access::recorder(&crate::access::memory().0),
    )
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_erase_event_parked_in_a_sink_outage_is_read_again_and_erases_the_ehr() {
    const CASE: &str = "an_erase_event_parked_in_a_sink_outage_is_read_again_and_erases_the_ehr";
    if !admitted(CASE) {
        return;
    }
    let Some(cdr) = offered(
        CASE,
        cdr_with(CdrOptions {
            admin: true,
            ..CdrOptions::default()
        })
        .await,
    ) else {
        return;
    };
    if offered(CASE, cdr.grant_change_feed(READER).await).is_none() {
        return;
    }
    let stores = stores().await;
    let seed = reference_cdr_e2e::seeded(&cdr, 2, 1).await;
    let (deleted, kept) = (
        seed.ehrs[0].ehr_id.as_str().to_owned(),
        seed.ehrs[1].ehr_id.as_str().to_owned(),
    );
    let mut keys = Vec::new();
    for ehr in [&deleted, &kept] {
        keys.push(
            subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
                .await
                .unwrap()
                .key_id(),
        );
    }
    let adapter = adapter(&cdr);
    let source = ItsRestFeed::new(
        adapter.clone(),
        ferrotask_cdr::feed::Reader::new(READER).unwrap(),
    );
    let lane = stores.lane(&stores.application);
    feed_lane(&stores, &adapter, Arc::clone(&lane))
        .round(&source, FeedDomain::Clinical)
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: a halt is published, then during a sink outage the
    // CDR deletes an EHR and its `erase` event is parked, not journalled.
    HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    )
    .halt(&clinician(), Scope::Global, "a recall of the guideline")
    .await
    .unwrap();
    lane.pass(POLICY).await.unwrap();
    let pending = "SELECT count(*) FROM erase_event_pending";
    let requested = "SELECT count(*) FROM erasure_request";
    std::fs::set_permissions(stores.sink.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let outage = stores.lane(&stores.application);
    let unread = outage.check().await;
    if offered(CASE, cdr.delete_ehr(&deleted).await).is_none() {
        std::fs::set_permissions(stores.sink.path(), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        return;
    }
    let parked = feed_lane(&stores, &adapter, outage)
        .round(&source, FeedDomain::Clinical)
        .await;
    std::fs::set_permissions(stores.sink.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(unread.is_err(), "the sink cannot be read");
    parked.unwrap();
    assert_eq!(
        (1, 0),
        (
            count(&stores, pending).await,
            count(&stores, requested).await
        ),
        "the event waits as a pending row"
    );

    restore(&maintenance).await;
    assert_eq!(0, count(&stores, pending).await, "the restore lost it");
    let signer = signer();
    let lane = anchored(&stores, &signer).await;

    // The positioned feed serves the event again from the restored
    // position; before the journal replay it waits as a pending row.
    feed_lane(&stores, &adapter, Arc::clone(&lane))
        .round(&source, FeedDomain::Clinical)
        .await
        .unwrap();
    assert_eq!(
        (1, 0),
        (
            count(&stores, pending).await,
            count(&stores, requested).await
        ),
        "the event is read again and parked until step 2 is complete"
    );
    let privacy = privacy_key();
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &adapter,
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the halt");
    assert_eq!(vec![Replayed::Applied], kinds(&report));
    // The change lane's tick journals the pending erasure first.
    let journalled = feed::journal_pending(
        stores.application.pool(),
        Erasures {
            signer: lane.signer(),
            view: lane.view(),
            lookup: &lookup(),
        },
    )
    .await
    .unwrap();
    assert_eq!(1, journalled);
    assert_eq!(
        (0, 1),
        (
            count(&stores, pending).await,
            count(&stores, requested).await
        )
    );

    let privacy_store = privacy_store(&stores).await;
    let replaying = privacy_lane(&stores, &privacy_store, &privacy);
    assert_eq!(
        vec![keys[0]],
        erasure_replayed(&replaying, &privacy_store, &keyring(&privacy, &signer)).await,
        "erasure replay erases the deleted EHR's subject"
    );
    let held: Vec<Uuid> = sqlx::query_scalar("SELECT key_id FROM subject_key")
        .fetch_all(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(vec![keys[1]], held, "the other subject is kept");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn on_a_cdr_that_serves_only_after_its_cursor_the_poll_reads_the_lost_window_again() {
    if !admitted("on_a_cdr_that_serves_only_after_its_cursor_the_poll_reads_the_lost_window_again")
    {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    // The restored position is 5 and the CDR's cursor stood at 7: this CDR
    // ignores the position and serves 8 first, whatever it is asked.
    Mock::given(method("GET"))
        .and(path(change_e2e::READ))
        .and(query_param("domain", "clinical"))
        .and(query_param("after", "8"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(&[]), "application/json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(change_e2e::READ))
        .and(query_param("domain", "clinical"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(&[8]), "application/json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(change_e2e::READ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(&[]), "application/json"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{}/ack", change_e2e::READ)))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!(
            "/openehr/v1/definition/query/{}/1.0.0",
            poll::stored().query().name()
        )))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    // The lost window's commits 6 and 7, as the change query reads them.
    Mock::given(method("POST"))
        .and(path(change_e2e::run_path()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            result_set(
                r#"["8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","c6","2099-01-01T00:00:00Z","v6::sys::1","249","vital_signs.v1","532"],["8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","c7","2099-01-01T00:00:00Z","v7::sys::1","249","vital_signs.v1","532"]"#,
            ),
            "application/json",
        ))
        .mount(&server)
        .await;
    let cdr = stub_adapter(&server);
    let lane = reading(&stores, cdr.clone()).await;
    run_sql(
        &stores.owner,
        "INSERT INTO feed_position (feed_domain, processed_seq, acknowledged_seq) VALUES ('clinical', 5, 5)"
            .to_owned(),
    )
    .await;
    let pool = stores.application.pool();
    ferrotask_store::poll::since(pool).await.unwrap();
    let journal = stores.lane(&stores.application);
    journal.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;
    restore(&maintenance).await;
    let signer = signer();
    let privacy = privacy_key();
    let journal = anchored(&stores, &signer).await;

    // In safe mode the reader scans and the poll reads nothing.
    let runs = |requests: &[wiremock::Request]| {
        requests
            .iter()
            .filter(|request| request.url.path() == change_e2e::run_path())
            .map(|request| String::from_utf8_lossy(&request.body).into_owned())
            .collect::<Vec<_>>()
    };
    lane.tick().await;
    assert_eq!(
        Vec::<String>::new(),
        runs(&server.received_requests().await.unwrap()),
        "no poll in safe mode"
    );
    let mut done = None;
    replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &cdr,
        &mut done,
    )
    .await
    .unwrap();
    journal
        .read_sink(&certified(&privacy, &signer))
        .await
        .unwrap();
    HaltService::new(
        stores.application.clone(),
        Arc::clone(&journal),
        crate::access::memory().0,
    )
    .lift_safe_mode(&admin("admin-1"))
    .await
    .unwrap();

    // After the lift the read after 5 begins at the floor 8, so the lane
    // rewinds the poll to the restore point and reads 6 and 7 from there.
    let ticked = lane.tick().await;
    assert!(!ticked.failed, "{ticked:?}");
    let point: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM restore_point) * 1000000)::bigint FROM restore_epoch \
         WHERE record_kind = 'epoch'",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    let point = Timestamp::from_microsecond(point).unwrap().to_string();
    let polled = runs(&server.received_requests().await.unwrap());
    assert!(
        polled.first().is_some_and(|body| body.contains(&point)),
        "the poll reads from the restore point {point}: {polled:?}"
    );
    assert_eq!(
        instant("2099-01-01T00:00:00Z"),
        ferrotask_store::poll::since(pool).await.unwrap(),
        "the lost window's commits are read"
    );
    let read = polled.len();
    lane.tick().await;
    assert_eq!(
        read,
        runs(&server.received_requests().await.unwrap()).len(),
        "the rewind runs once per restore epoch"
    );
}
