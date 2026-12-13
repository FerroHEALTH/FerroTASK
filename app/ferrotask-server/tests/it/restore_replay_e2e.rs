// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The restore drill for the control-plane changes of a lost window
//! (`docs/architecture.md` sections 8.5 and 25.1, step 2). The store is
//! copied as a database at a point, the changes are made and published,
//! and the copy is restored in its place. The recovery lane then replays
//! the window before the lift, so each change holds again:
//!
//! - an approval, a grant withdrawal and a user mapping retirement;
//! - a clinician's priority reset and pin clear, a contest of a priority
//!   and its reviewer's outcome, after which the contested value goes
//!   back to the priority before it.
//!
//! The CDR is a stub, since no change of the window reads it. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_engine::cdr::EhrId;
use ferrotask_engine::worklist::Priority;
use ferrotask_server::halt::HaltService;
use ferrotask_server::journal::Lane;
use ferrotask_server::recovery::replay_window;
use ferrotask_store::approval::{Approval, Enabling, Withdrawal, approve, enable, withdraw};
use ferrotask_store::artefact::{ApprovalState, state, withdrawn};
use ferrotask_store::contest::{self, Contesting, Outcome, Output, Reverts, Reviewing};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::execution;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::journal::replay::Replayed;
use ferrotask_store::priority::{self, Applying, Reset};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::user_mapping::{self, Proposal};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;
use wiremock::MockServer;

use crate::deploy_e2e::run as sql;
use crate::recovery_e2e::adapter as stub_adapter;
use crate::restore_drill_e2e::{
    EXECUTION, POLICY, activated, anchored, count, file_sink, kek, keyring, kinds, lookup,
    privacy_key, signer,
};
use crate::restored::{copy, maintenance, restore};
use crate::settings_e2e::{Stores, admin, admitted, seeded};

/// The draft artefact the window approves.
const DRAFT: [u8; 32] = crate::deploy_e2e::EMPTY_OBJECT;

/// The decision record whose priority the window contests.
const DECISION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d0c1);

fn party(name: &str) -> PartyProxy {
    PartyProxy::PartyIdentified(
        PartyIdentifiedData {
            external_ref: None,
            name: Some(name.to_owned()),
            identifiers: None,
        }
        .into(),
    )
}

fn at(text: &str) -> ZonedDateTime {
    text.parse().unwrap()
}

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
/// what each entry did and the lane, still in safe mode.
async fn replayed(stores: &Stores) -> (Vec<Replayed>, Arc<Lane>) {
    let signer = signer();
    let lane = anchored(stores, &signer).await;
    let server = MockServer::start().await;
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(stores),
        &keyring(&privacy_key(), &signer),
        &stub_adapter(&server),
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the changes");
    (kinds(&report), lane)
}

/// Lifts safe mode once the window is replayed.
async fn lift(stores: &Stores, lane: &Arc<Lane>) {
    HaltService::new(
        stores.application.clone(),
        Arc::clone(lane),
        crate::access::memory().0,
    )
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
    sql(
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
        let mut tx = stores.application.pool().begin().await.unwrap();
        let enabled = enable(
            &mut tx,
            lane.signer(),
            lane.view(),
            &Enabling {
                artefact: &artefact(),
                actions: &actions,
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
    let (kinds, lane) = replayed(&stores).await;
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
    lift(&stores, &lane).await;
}

/// The open tasks of [`EXECUTION`] with their priority codes, by item id.
async fn priorities(stores: &Stores, key: &SubjectKey) -> Vec<(String, Option<String>, Uuid)> {
    let mut connection = stores.application.pool().acquire().await.unwrap();
    let mut found: Vec<_> = execution::items(&mut connection, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.state.as_str() == "available" => Some((
                task.item_id.clone(),
                task.priority
                    .as_deref()
                    .map(|code| code.defining_code.code_string.clone()),
                execution::uuid(&task.uid).unwrap(),
            )),
            _ => None,
        })
        .collect();
    found.sort();
    found
}

/// The `worklist_priority` row kinds of the task `task`, in order.
async fn rows(stores: &Stores, task: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT kind FROM worklist_priority WHERE task_execution_id = $1 ORDER BY priority_id",
    )
    .bind(task)
    .fetch_all(stores.owner.pool())
    .await
    .unwrap()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn a_reset_a_pin_clear_a_contest_and_its_outcome_hold_again() {
    let case = "a_reset_a_pin_clear_a_contest_and_its_outcome_hold_again";
    if !admitted(case) {
        return;
    }
    let server = MockServer::start().await;
    let cdr = stub_adapter(&server);
    let ehr = EhrId::new("7d44b88c-4199-4bad-97dc-d78268e01398".to_owned());
    let (stores, lane, maintenance) = copied(async |stores: &Stores, _: &Lane| {
        let key = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
            .await
            .unwrap();
        activated(stores, &ehr, &key, &cdr).await;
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
        let (now, service, decision) = (
            at("2027-01-04T13:00:00+00:00[UTC]"),
            party("ferrotask-service"),
            DECISION.to_string(),
        );
        priority::apply(
            &mut tx,
            &Applying {
                subject: &key,
                code: Priority::Urgent,
                artefact_hash: &artefact(),
                grant_id: 7,
                template_hashes: &[[0x0c; 32]],
                decision_record: &decision,
                now: &now,
                service: &service,
                data_category: "default",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    })
    .await;
    let key = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
        .await
        .unwrap();
    let before = priorities(&stores, &key).await;
    assert_eq!(
        vec![Some("urgent"), Some("urgent")],
        before
            .iter()
            .map(|task| task.1.as_deref())
            .collect::<Vec<_>>(),
        "the act set every open task"
    );
    let (first, second) = (before[0].2, before[1].2);

    // The lost window: the first task reset and its pin cleared, then the
    // decision contested and the contest rejected.
    let (now, nurse, service) = (
        at("2027-01-04T14:00:00+00:00[UTC]"),
        party("nurse-a"),
        party("ferrotask-service"),
    );
    let mut tx = stores.application.pool().begin().await.unwrap();
    priority::reset(
        &mut tx,
        &kek(),
        lane.signer(),
        lane.view(),
        &Reset {
            task: first,
            priority: Some(Priority::Routine),
            performer: &nurse,
            by: "nurse-a",
            now: &now,
            data_category: "default",
        },
    )
    .await
    .unwrap();
    priority::clear_pin(&mut tx, lane.signer(), lane.view(), first, "nurse-b")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    let contested = contest::contest(
        &mut tx,
        &kek(),
        lane.signer(),
        lane.view(),
        &Contesting {
            decision_record: DECISION,
            output: Output::WorklistPriority,
            statement: "my results were read wrongly",
            by: "privacy-1",
            now: &now,
            service: &service,
            data_category: "default",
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
            outcome: &Outcome::Rejected,
            reviewer: "reviewer-1",
            reason: "the inputs were current",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    assert_eq!(vec!["value".to_owned()], rows(&stores, second).await);
    assert_eq!(
        0,
        count(&stores, "SELECT count(*) FROM contest").await,
        "the restored store lost the contest"
    );
    let (kinds, lane) = replayed(&stores).await;
    assert_eq!(vec![Replayed::Applied; 4], kinds);
    assert_eq!(
        vec![
            "value".to_owned(),
            "reset".to_owned(),
            "pin_clear".to_owned(),
            "contest".to_owned(),
            "review".to_owned()
        ],
        rows(&stores, first).await,
        "the reset, the pin clear, the contest's pin and the outcome hold again"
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
    lift(&stores, &lane).await;

    // The sweep after the lift sets back the value the restore brought back.
    let mut tx = stores.application.pool().begin().await.unwrap();
    contest::revert_contested(
        &mut tx,
        &kek(),
        None,
        &Reverts {
            now: &at("2027-01-05T08:00:00+00:00[UTC]"),
            service: &service,
            data_category: "default",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        vec![None, None],
        priorities(&stores, &key)
            .await
            .iter()
            .map(|task| task.1.clone())
            .collect::<Vec<_>>(),
        "a contested value goes back to the priority before it"
    );
}
