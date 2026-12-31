// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An older store restored: safe mode across replicas, the recovery of the
//! lost window and the lift.

use super::*;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_older_store_restored_recovers_in_safe_mode_and_lifts() {
    let case = "an_older_store_restored_recovers_in_safe_mode_and_lifts";
    if !admitted(case) || !runs_against(CdrKind::Reference, case) {
        return;
    }
    let cdr = cdr().await.unwrap();
    let seed = seeded(&cdr).await;
    let adapter = adapter(&cdr);
    let (template, flat) = template(&adapter).await;
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let ehr = seed.ehrs[0].ehr_id.clone();
    let subject = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
        .await
        .unwrap();
    activated(&stores, &ehr, &subject, &adapter).await;
    let commits = Commits {
        adapter,
        ehr,
        subject,
        template,
        flat,
    };
    let half_past = instant("2027-01-04T12:30:00Z");
    let two = instant("2027-01-04T14:00:00Z");

    // Before the copy: one point committed and one written and not yet
    // attempted; the journal is published.
    let committed = key(EXECUTION, NO_TASK, "committed");
    let unmarked = key(EXECUTION, NO_TASK, "unmarked");
    let committed_id = commits
        .intend(&stores.application, EXECUTION, &committed)
        .await;
    assert_eq!(
        vec![(committed_id, "committed".to_owned())],
        commits.pass(&stores.application).await
    );
    let unmarked_id = commits
        .intend(&stores.application, EXECUTION, &unmarked)
        .await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;
    // The lost window: the unmarked point commits, `check` is done by an
    // engine commit, another point commits, and an execution the copy does
    // not hold commits.
    assert_eq!(
        vec![(unmarked_id, "committed".to_owned())],
        commits.pass(&stores.application).await
    );
    let done = key(EXECUTION, "check", "done");
    let dropped = key(EXECUTION, NO_TASK, "dropped");
    for key in [&done, &dropped] {
        commits.intend(&stores.application, EXECUTION, key).await;
    }
    run_sql(
        &stores.owner,
        format!(
            "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
             VALUES ('{LOST}', decode('{}', 'hex'), 'group', 'planned', '{{}}'::jsonb, {deployed_values})",
            hex::encode(artefact()),
            deploy = crate::support::DEPLOY,
            deployed_columns = crate::support::DEPLOYED_COLUMNS,
            deployed_values = crate::support::DEPLOYED_VALUES,
        ),
    )
    .await;
    commits
        .intend(&stores.application, LOST, &key(LOST, NO_TASK, "lost"))
        .await;
    assert_eq!(3, commits.pass(&stores.application).await.len());

    // The restore: the copy replaces the store under its name.
    restore(&maintenance).await;

    // The signer runs restore-anchor before the server starts.
    let signer =
        SignerKey(Key::generate(&["FerroTASK signer <signer@ferrotask.invalid>"]).unwrap());
    let sink = || Sink::File(FileSink::new(stores.sink.path()));
    ferrotask_store::restore::restore_anchor(
        stores.owner.pool(),
        &sink(),
        &signer,
        &signer,
        POLICY,
    )
    .await
    .unwrap();

    // The server starts in safe mode, and so do a restarted replica and a
    // second one: each reads the stored row.
    let first = Lane::new(stores.application.clone(), sink(), journal());
    let restarted = login(&stores, "task_app").await;
    let second = login(&stores, "task_app").await;
    let lanes = [
        Arc::clone(&first),
        Lane::new(restarted.clone(), sink(), journal()),
        Lane::new(second.clone(), sink(), journal()),
    ];
    for lane in &lanes {
        assert!(
            matches!(lane.check().await.unwrap().finding, Finding::SafeMode(_)),
            "every replica reads safe mode from the store"
        );
    }
    let schedulers = [
        scheduler(&stores.application, &lanes[0], "replica-a"),
        scheduler(&restarted, &lanes[1], "replica-b"),
        scheduler(&second, &lanes[2], "replica-c"),
    ];
    for scheduler in &schedulers {
        assert!(
            fired(scheduler).await.is_empty(),
            "no timer fires before the lift"
        );
    }

    // The commit lane reconciles each point by its key and writes nothing.
    assert_eq!(
        vec![(unmarked_id, "adopted".to_owned())],
        commits.pass(&stores.application).await,
        "the point the lost window committed is adopted by its key"
    );
    assert!(
        commits.held(&unmarked).await,
        "the adopted point reads back on one composition"
    );

    // The recovery lane: the lost execution, the task done in the window,
    // then the timers from state.
    let (mut read, mut finished, mut rearmed) = (None, None, None);
    let templates = [TEMPLATE_ID.to_owned()].into();
    assert_eq!(
        Some(vec![LOST]),
        find_lost(&stores.application, &commits.adapter, &templates, &mut read)
            .await
            .unwrap()
    );
    let recorded = find_done(
        &stores.application,
        &commits.adapter,
        &templates,
        &kek(),
        &mut finished,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        1,
        recorded.len(),
        "only `check` is an open task a key names"
    );
    assert_eq!(
        Some(Rearmed {
            executions: 1,
            timers: 2
        }),
        rearm_timers(&stores.application, &Arc::new(kek()), &mut rearmed)
            .await
            .unwrap()
    );
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past),
            ("timeout".to_owned(), two)
        ],
        live_timers(&stores.owner).await,
        "the scope `check` left in the lost window holds no timer"
    );
    let report = recovery::report(stores.application.pool())
        .await
        .unwrap()
        .unwrap();
    assert!(report.replayed, "the lost window holds no journal entry");
    assert_eq!(vec![LOST], report.lost_executions);
    assert_eq!(Vec::<Uuid>::new(), report.held_commit_points);
    let printed = lines(&report).join("\n");
    assert!(
        printed.contains("2 timers armed over 1 executions"),
        "{printed}"
    );

    // The lift, after which the timers fire once across the replicas.
    first
        .read_sink(&certified(&privacy_key(), &signer))
        .await
        .unwrap();
    HaltService::new(
        stores.application.clone(),
        Arc::clone(&first),
        crate::access::memory().0,
    )
    .lift_safe_mode(&admin("admin-1"))
    .await
    .unwrap();
    let mut after = Vec::new();
    for scheduler in &schedulers {
        after.extend(fired(scheduler).await);
    }
    after.sort();
    assert_eq!(vec!["start/0".to_owned(), "timeout".to_owned()], after);

    // An engine commit the restore dropped: deriving its key again adopts
    // the composition the CDR holds, and nothing is written twice.
    assert!(commits.held(&dropped).await);
    let again = commits
        .intend(&stores.application, EXECUTION, &dropped)
        .await;
    assert_eq!(
        vec![(again, "adopted".to_owned())],
        commits.pass(&stores.application).await
    );
    assert!(
        commits.held(&dropped).await,
        "the key reads back on exactly one composition"
    );
    assert_eq!(
        State::Committed,
        ferrotask_store::commit::point(stores.application.pool(), again)
            .await
            .unwrap()
            .state
    );
    assert!(commits.held(&committed).await);
}
