// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The restore drill for the control-plane changes of a lost window
//! (`docs/architecture.md` sections 8.5 and 25.1, step 2). The store is
//! copied as a database at a point, the changes are made and published,
//! and the copy is restored in its place. The recovery lane then replays
//! the window before the lift, so each change holds again:
//!
//! - an approval, a grant withdrawal and a user mapping retirement;
//! - a contest of a score and its reviewer's outcome.
//!
//! The CDR is a stub, since no change of the window reads it. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_engine::cdr::EhrId;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_server::halt::HaltService;
use ferrotask_server::journal::Lane;
use ferrotask_server::recovery::replay_window;
use ferrotask_store::approval::{Approval, Enabling, Withdrawal, approve, enable, withdraw};
use ferrotask_store::artefact::{ApprovalState, state, withdrawn};
use ferrotask_store::contest::{self, Contesting, Outcome, Output, Reviewing};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::journal::replay::{Keyring, Replayed};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::user_mapping::{self, Proposal};
use uuid::Uuid;
use wiremock::MockServer;

use crate::deploy_e2e::run_sql;
use crate::executing::{kek, lookup};
use crate::recovery_e2e::stub_adapter;
use crate::restore_drill_e2e::{
    POLICY, anchored, certified, count, file_sink, kinds, privacy_key, signer,
};
use crate::restored::{copy, maintenance, restore};
use crate::settings_e2e::{Stores, admin, admitted, seeded};

/// The draft artefact the window approves.
const DRAFT: [u8; 32] = crate::deploy_e2e::EMPTY_OBJECT;

/// The decision record whose score the window contests.
const DECISION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d0c1);

/// A migrated store with its settings, its lane published, and a copy of
/// it taken; `before` runs between the settings and the copy.
async fn copied<F>(before: F) -> (Stores, Arc<Lane>, Store)
where
    F: AsyncFnOnce(&Stores, &Lane),
{
    let stores = seeded().await;
    let lane = stores.lane(&stores.application);
    before(&stores, &lane).await;
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;
    (stores, lane, maintenance)
}

/// Restores the copy, anchors the restore and replays the window; returns
/// what each entry did, and the lane, still in safe mode, with the certificates
/// of its journal.
async fn replayed(stores: &Stores) -> (Vec<Replayed>, (Arc<Lane>, Arc<Keyring>)) {
    let signer = signer();
    let certificates = certified(&privacy_key(), &signer);
    let lane = anchored(stores, &signer).await;
    let server = MockServer::start().await;
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(stores),
        &certificates,
        &stub_adapter(&server),
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the changes");
    (kinds(&report), (lane, certificates))
}

/// Lifts safe mode once the window is replayed.
async fn lift(stores: &Stores, (lane, keys): (Arc<Lane>, Arc<Keyring>)) {
    lane.read_sink(&keys).await.unwrap();
    HaltService::new(stores.application.clone(), lane, crate::access::memory().0)
        .lift_safe_mode(&admin("admin-1"))
        .await
        .unwrap();
}

/// The content hash of the drill's plan, the SHA-256 of its canonical bytes.
pub(crate) fn artefact() -> [u8; 32] {
    crate::deploy_e2e::content_hash(&serde_json::to_vec(&crate::restore_drill_e2e::plan()).unwrap())
}

/// Stores [`DRAFT`] as an upload leaves it.
async fn draft(stores: &Stores) {
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{d}', 'hex'), 'cds', 'drill_draft', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            d = hex::encode(DRAFT)
        ),
    )
    .await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_approval_a_grant_withdrawal_and_a_user_mapping_retirement_hold_again() {
    let case = "an_approval_a_grant_withdrawal_and_a_user_mapping_retirement_hold_again";
    if !admitted(case) {
        return;
    }
    let mapping = std::cell::Cell::new(Uuid::nil());
    let grant = std::cell::Cell::new(0_i64);
    let (stores, lane, maintenance) = copied(async |stores: &Stores, lane: &Lane| {
        crate::restore_drill_e2e::approved(stores).await;
        draft(stores).await;
        let actions = vec!["score".to_owned()];
        let outputs = vec!["out".to_owned()];
        let mut tx = stores.application.pool().begin().await.unwrap();
        let enabled = enable(
            &mut tx,
            lane.signer(),
            lane.view(),
            &Enabling {
                artefact: &artefact(),
                actions: &actions,
                tasks: &[],
                outputs: &outputs,
                approver: "approver-2",
                reason: "safe",
                risk_reference: "risk-2",
                art22_ground: "law",
                art9_ground: "substantial_public_interest",
                measures_reference: "measures-1",
                dpia_reference: "dpia-1",
            },
        )
        .await
        .unwrap();
        let proposed = user_mapping::propose(
            &mut tx,
            lane.signer(),
            lane.view(),
            Proposal {
                mapping_id: None,
                client_iss: "https://ehr.example",
                user_id: "Practitioner/1",
                cdr_subject: "clinician-1",
                set_by: "admin-1",
            },
        )
        .await
        .unwrap();
        user_mapping::approve(
            &mut tx,
            lane.signer(),
            lane.view(),
            proposed.mapping_id,
            "admin-2",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        grant.set(enabled.grant_id);
        mapping.set(proposed.mapping_id);
    })
    .await;

    // The lost window: the draft approved, the grant withdrawn and the
    // mapping retired, each published.
    let classes = BTreeMap::from([("risk".to_owned(), "score".to_owned())]);
    let mut tx = stores.application.pool().begin().await.unwrap();
    approve(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Approval {
            artefact: &DRAFT,
            approver: "approver-1",
            role: "clinical-approver",
            reason: "reviewed",
            risk_reference: "risk-3",
            action_classes: &classes,
            operation_signatures: &BTreeMap::new(),
        },
    )
    .await
    .unwrap();
    withdraw(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Withdrawal {
            grant_id: grant.get(),
            withdrawer: "approver-2",
            reason: "paused",
        },
    )
    .await
    .unwrap();
    user_mapping::retire(
        &mut tx,
        lane.signer(),
        lane.view(),
        mapping.get(),
        "admin-1",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    let mut connection = stores.application.pool().acquire().await.unwrap();
    assert_eq!(
        ApprovalState::Draft,
        state(&mut connection, &DRAFT).await.unwrap(),
        "the restored store lost the approval"
    );
    drop(connection);
    let (kinds, journal) = replayed(&stores).await;
    assert_eq!(vec![Replayed::Applied; 3], kinds);
    let mut connection = stores.application.pool().acquire().await.unwrap();
    assert_eq!(
        ApprovalState::Approved,
        state(&mut connection, &DRAFT).await.unwrap(),
        "the approval holds again"
    );
    assert!(
        withdrawn(&mut connection, grant.get()).await.unwrap(),
        "the withdrawal holds again"
    );
    assert_eq!(
        None,
        user_mapping::subject(&mut connection, "https://ehr.example", "Practitioner/1")
            .await
            .unwrap(),
        "the retirement holds again"
    );
    drop(connection);
    lift(&stores, journal).await;
}

#[tokio::test]
async fn a_contest_and_its_outcome_hold_again() {
    let case = "a_contest_and_its_outcome_hold_again";
    if !admitted(case) {
        return;
    }
    let ehr = EhrId::new("7d44b88c-4199-4bad-97dc-d78268e01398".to_owned());
    let (stores, lane, maintenance) = copied(async |stores: &Stores, _: &Lane| {
        let key = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
            .await
            .unwrap();
        let mut tx = stores.application.pool().begin().await.unwrap();
        decision::write(
            &mut tx,
            &key,
            &NewRecord {
                uid: DECISION,
                artefact_kind: ArtefactKind::Cds,
                data_category: "default",
                body: b"{}",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    })
    .await;

    // The lost window: the decision's score contested and the contest upheld.
    let mut tx = stores.application.pool().begin().await.unwrap();
    let contested = contest::contest(
        &mut tx,
        &kek(),
        lane.signer(),
        lane.view(),
        &Contesting {
            decision_record: DECISION,
            output: Output::Score,
            statement: "my results were read wrongly",
            by: "privacy-1",
        },
    )
    .await
    .unwrap();
    contest::review(
        &mut tx,
        &kek(),
        lane.signer(),
        lane.view(),
        &Reviewing {
            contest: contested.contest,
            outcome: &Outcome::Upheld,
            reviewer: "reviewer-1",
            reason: "the inputs were stale",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    assert_eq!(
        0,
        count(&stores, "SELECT count(*) FROM contest").await,
        "the restored store lost the contest"
    );
    let (kinds, journal) = replayed(&stores).await;
    assert_eq!(vec![Replayed::Applied; 2], kinds);
    assert_eq!(
        1,
        count(&stores, "SELECT count(*) FROM contest_outcome").await,
        "the contest and its outcome hold again"
    );
    let mut connection = stores.application.pool().acquire().await.unwrap();
    assert_eq!(
        Some("my results were read wrongly"),
        contest::statement(&mut connection, &kek(), contested.contest)
            .await
            .unwrap()
            .as_deref()
            .map(String::as_str),
        "the statement joins the decision record again"
    );
    drop(connection);
    lift(&stores, journal).await;
}
