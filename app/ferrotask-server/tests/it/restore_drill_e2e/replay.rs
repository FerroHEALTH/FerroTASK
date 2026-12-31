// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal entries of the lost window replayed before the lift: a halt,
//! a retirement, an upload and an erasure.

use super::*;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn a_halt_a_retirement_and_an_upload_of_the_lost_window_are_replayed_before_the_lift() {
    let case = "a_halt_a_retirement_and_an_upload_of_the_lost_window_are_replayed_before_the_lift";
    if !admitted(case) || !runs_against(CdrKind::Reference, case) {
        return;
    }
    let cdr = cdr().await.unwrap();
    seeded(&cdr).await;
    let adapter = adapter(&cdr);
    let Template::Adl14(opt) = adapter
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    approved(&stores).await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: a global halt, the plan retired and an artefact
    // uploaded against the template the CDR serves, each published.
    let halts = HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    );
    halts
        .halt(&clinician(), Scope::Global, "a recall of the guideline")
        .await
        .unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    retire(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Retirement {
            artefact: &artefact(),
            retirer: "approver-2",
            role: "clinical-approver",
            reason: "superseded",
            risk_reference: "risk-2",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    let uploaded = upload(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Upload {
            kind: ArtefactKind::Tp,
            declared_id: "lost_window",
            version_label: "1.0.0",
            canonical: br#"{"declared_id":"lost_window"}"#,
            authentication: None,
            authors: &["author".to_owned()],
            uploader: "uploader",
            dependencies: &[],
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: opt.as_bytes(),
            }],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    assert_eq!(
        0,
        count(
            &stores,
            "SELECT count(*) FROM artefact WHERE declared_id = 'lost_window'"
        )
        .await,
        "the restored store lost the upload"
    );
    let signer = signer();
    let privacy = privacy_key();
    let lane = anchored(&stores, &signer).await;
    let halts = HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    );
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(
        matches!(refused, ferrotask_server::halt::Refusal::ReplayPending),
        "{refused:?}"
    );

    // The recovery lane replays the window from the sink, the upload
    // checked against the template the CDR serves.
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
    .expect("the window holds the three changes");
    assert_eq!(vec![Replayed::Applied; 3], kinds(&report));
    assert!(
        recovery::report(stores.application.pool())
            .await
            .unwrap()
            .unwrap()
            .replayed
    );
    let mut connection = stores.application.pool().acquire().await.unwrap();
    assert_eq!(
        ApprovalState::Retired,
        state(&mut connection, &artefact()).await.unwrap(),
        "the retirement holds again"
    );
    assert_eq!(
        ApprovalState::Draft,
        state(&mut connection, &uploaded).await.unwrap(),
        "the upload is stored again, awaiting approval"
    );
    drop(connection);
    assert_eq!(
        1,
        count(
            &stores,
            &format!("SELECT count(*) FROM template WHERE template_id = '{TEMPLATE_ID}'")
        )
        .await,
        "its template is stored again from the CDR's bytes"
    );

    lane.read_sink(&certified(&privacy, &signer)).await.unwrap();
    halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    let in_force = halts.in_force().await.unwrap();
    assert!(!in_force.safe_mode);
    assert!(
        in_force.global,
        "the replayed halt stays on until it is released"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_erasure_of_the_lost_window_is_replayed_and_its_subject_never_committed_again() {
    let case = "an_erasure_of_the_lost_window_is_replayed_and_its_subject_never_committed_again";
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
    // Before the copy: a point written and not yet attempted.
    let pending = key(EXECUTION, NO_TASK, "pending");
    let pending_id = commits
        .intend(&stores.application, EXECUTION, &pending)
        .await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: the privacy role erases the subject.
    let privacy_store = privacy_store(&stores).await;
    let privacy = privacy_key();
    let erasing = privacy_lane(&stores, &privacy_store, &privacy);
    erasing.pass(POLICY).await.unwrap();
    let erased = erasure::erase_ehr(
        privacy_store.pool(),
        commits.ehr.as_str(),
        &lookup(),
        privacy::Journal {
            signer: erasing.signer(),
            view: erasing.view(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
    erasing.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    let held_keys = "SELECT count(*) FROM subject_key";
    assert_eq!(
        1,
        count(&stores, held_keys).await,
        "the restore brought the key back"
    );
    let signer = signer();
    let lane = anchored(&stores, &signer).await;

    // Step 2 leaves the privacy entry to the privacy role.
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &commits.adapter,
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the erasure request");
    assert_eq!(vec![Replayed::LeftToPrivacy], kinds(&report));

    // Step 4 before step 3: the point the CDR lacks is held, never written.
    assert_eq!(
        vec![(pending_id, "held".to_owned())],
        commits.pass(&stores.application).await
    );
    assert!(!commits.held(&pending).await);

    // Step 3: `erasure replay` erases the subject again, its point with it.
    let replaying = privacy_lane(&stores, &privacy_store, &privacy);
    assert_eq!(
        vec![commits.subject.key_id()],
        erasure_replayed(&replaying, &privacy_store, &keyring(&privacy, &signer)).await
    );
    assert_eq!(
        0,
        count(&stores, held_keys).await,
        "the key is destroyed again"
    );
    assert_eq!(
        0,
        count(&stores, "SELECT count(*) FROM commit_point").await,
        "the erased subject's point went with its erasure"
    );

    lane.pass(POLICY).await.unwrap();
    lane.read_sink(&certified(&privacy, &signer)).await.unwrap();
    HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    )
    .lift_safe_mode(&admin("admin-1"))
    .await
    .unwrap();
    assert!(
        commits.pass(&stores.application).await.is_empty(),
        "the reconciliation attempts nothing for the erased subject"
    );
    assert!(
        !commits.held(&pending).await,
        "the CDR never receives a composition of the erased subject"
    );
}
