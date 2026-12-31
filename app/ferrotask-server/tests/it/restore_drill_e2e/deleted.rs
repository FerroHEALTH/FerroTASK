// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a person deleted in the CDR stays deleted after a restore
//! (`docs/architecture.md` section 9.4, "Idempotence").

use ferrotask_engine::cdr::VersionUid;
use ferrotask_server::commit::HeldPoints;
use ferrotask_testkit::seed::Seeder;

use super::*;

/// The first version of the composition the CDR holds, or held, under `key`.
async fn first(commits: &Commits, key: &CommitKey) -> Option<VersionUid> {
    point::lookup(&commits.adapter, &commits.ehr, key, point::Reads::Every)
        .await
        .unwrap()
}

/// Whether a composition under `key` stands in the record today.
async fn stands(commits: &Commits, key: &CommitKey) -> bool {
    commits
        .adapter
        .register_query(&point::key_query(point::Reads::Latest))
        .await
        .unwrap();
    point::lookup(&commits.adapter, &commits.ehr, key, point::Reads::Latest)
        .await
        .unwrap()
        .is_some()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn a_composition_a_person_deleted_is_not_written_again_after_a_restore() {
    let case = "a_composition_a_person_deleted_is_not_written_again_after_a_restore";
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

    // The copy holds the intent of one point and nothing of the other.
    let intended = key(EXECUTION, NO_TASK, "intended");
    let derived = key(EXECUTION, NO_TASK, "derived");
    let intended_id = commits
        .intend(&stores.application, EXECUTION, &intended)
        .await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: both commit, and a person deletes both compositions.
    commits
        .intend(&stores.application, EXECUTION, &derived)
        .await;
    assert_eq!(2, commits.pass(&stores.application).await.len());
    let seeder = Seeder::new(cdr.base_url()).unwrap();
    for key in [&intended, &derived] {
        let version = first(&commits, key).await.unwrap();
        seeder.delete(&commits.ehr, &version).await.unwrap();
        assert!(!stands(&commits, key).await, "the person's deletion");
    }

    restore(&maintenance).await;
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
    let lane = Lane::new(stores.application.clone(), sink(), journal());
    assert!(matches!(
        lane.check().await.unwrap().finding,
        Finding::SafeMode(_)
    ));

    // The point the copy holds counts as committed, so no operator can
    // release it into the record again.
    assert_eq!(
        vec![(intended_id, "adopted".to_owned())],
        commits.pass(&stores.application).await
    );

    // The recovery lane reads the lost window, a deleted commit included.
    let (mut read, mut finished, mut rearmed) = (None, None, None);
    let templates = [TEMPLATE_ID.to_owned()].into();
    find_lost(&stores.application, &commits.adapter, &templates, &mut read)
        .await
        .unwrap();
    let window = ferrotask_cdr::commit::lost::commits(
        &commits.adapter,
        "2020-01-01T00:00:00Z".parse().unwrap(),
    )
    .await
    .unwrap();
    assert!(window.iter().any(|commit| commit.key == derived));
    find_done(
        &stores.application,
        &commits.adapter,
        &templates,
        &kek(),
        &mut finished,
    )
    .await
    .unwrap();
    rearm_timers(&stores.application, &Arc::new(kek()), &mut rearmed)
        .await
        .unwrap();
    HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    )
    .lift_safe_mode(&admin("admin-1"))
    .await
    .unwrap();

    // After the lift the engine derives the other key again.
    let derived_id = commits
        .intend(&stores.application, EXECUTION, &derived)
        .await;
    assert_eq!(
        vec![(derived_id, "adopted".to_owned())],
        commits.pass(&stores.application).await
    );
    for key in [&intended, &derived] {
        assert!(!stands(&commits, key).await, "what was deleted stays so");
    }

    // A key the CDR shows nothing of may be of a composition deleted for
    // good, so an operator decides before anything is written.
    let unknown = key(EXECUTION, NO_TASK, "unknown");
    let unknown_id = commits
        .intend(&stores.application, EXECUTION, &unknown)
        .await;
    assert_eq!(
        vec![(unknown_id, "held".to_owned())],
        commits.pass(&stores.application).await
    );
    let held = ferrotask_store::commit::point(stores.application.pool(), unknown_id)
        .await
        .unwrap();
    assert_eq!(
        (State::Held, Some("restored")),
        (held.state, held.refusal_class.as_deref())
    );
    assert_eq!(None, first(&commits, &unknown).await);
    HeldPoints::new(
        stores.application.clone(),
        lane,
        commits.adapter.clone(),
        Arc::new(kek()),
    )
    .release(&clinician(), unknown_id, "not deleted")
    .await
    .unwrap();
    assert_eq!(
        vec![(unknown_id, "committed".to_owned())],
        commits.pass(&stores.application).await
    );
    assert!(stands(&commits, &unknown).await);
}
