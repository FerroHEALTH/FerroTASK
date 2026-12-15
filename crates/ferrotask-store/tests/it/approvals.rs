// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An approval, a grant, its withdrawal and a lifecycle move, each one
//! transaction with its signed journal entry, and each applied again by the
//! journal replay under its original entry (`docs/architecture.md` sections
//! 8.5, 10.2 and 25.1).

use std::collections::BTreeMap;

use ferrotask_store::approval::{
    Approval, Enabling, Withdrawal, approvals, approve, enable, grants, templates, withdraw,
};
use ferrotask_store::artefact::{ApprovalState, ArtefactError, grant, state, withdrawn};
use ferrotask_store::journal::publish::{Outcome, publish};
use ferrotask_store::journal::replay::{Replayed, replay};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::lifecycle::{self, Move, moved};
use ferrotask_store::page::Window;
use ferrotask_store::store::Store;

use crate::journal_sink::{POLICY, UNREAD, application, highest, keyring, sink};
use crate::support::{Served, admitted, login_as, migrated, run};

const ARTEFACT: [u8; 32] = crate::support::EMPTY_OBJECT;
const TEMPLATE: [u8; 32] = [0xbb; 32];

/// Stores the draft artefact compiled against one template, as an upload
/// leaves it.
async fn uploaded(store: &Store) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{a}', 'hex'), 'cds', 'demo', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO template (content_hash, template_id, content) VALUES (decode('{t}', 'hex'), 'opt', '\\x3c2f3e'); \
             INSERT INTO artefact_template (artefact_hash, template_hash) VALUES (decode('{a}', 'hex'), decode('{t}', 'hex'))",
            a = hex::encode(ARTEFACT),
            t = hex::encode(TEMPLATE)
        ),
    )
    .await
    .unwrap();
}

fn classes() -> BTreeMap<String, String> {
    BTreeMap::from([("risk".to_owned(), "score".to_owned())])
}

async fn approved_by(store: &Store, approver: &str) -> Result<i64, ArtefactError> {
    let classes = classes();
    let mut tx = store.pool().begin().await.unwrap();
    let outcome = approve(
        &mut tx,
        application(),
        UNREAD,
        &Approval {
            artefact: &ARTEFACT,
            approver,
            role: "clinical-approver",
            reason: "reviewed",
            risk_reference: "risk-1",
            action_classes: &classes,
            operation_signatures: &BTreeMap::new(),
        },
    )
    .await;
    if outcome.is_ok() {
        tx.commit().await.unwrap();
    }
    outcome
}

fn actions() -> Vec<String> {
    vec!["score".to_owned()]
}

async fn enabled_by(store: &Store, approver: &str) -> Result<i64, ArtefactError> {
    let actions = actions();
    let outputs = vec!["out".to_owned()];
    let mut tx = store.pool().begin().await.unwrap();
    let enabled = enable(
        &mut tx,
        application(),
        UNREAD,
        &Enabling {
            artefact: &ARTEFACT,
            actions: &actions,
            tasks: &[],
            outputs: &outputs,
            approver,
            reason: "safe",
            risk_reference: "risk-2",
            art22_ground: "law",
            art9_ground: "substantial_public_interest",
            measures_reference: "measures-1",
            dpia_reference: "dpia-1",
        },
    )
    .await;
    match enabled {
        Ok(enabled) => {
            tx.commit().await.unwrap();
            Ok(enabled.grant_id)
        }
        Err(error) => Err(error),
    }
}

async fn withdrawn_by(store: &Store, grant_id: i64) -> Result<i64, ArtefactError> {
    let mut tx = store.pool().begin().await.unwrap();
    let done = withdraw(
        &mut tx,
        application(),
        UNREAD,
        &Withdrawal {
            grant_id,
            withdrawer: "approver",
            reason: "paused",
        },
    )
    .await;
    if done.is_ok() {
        tx.commit().await.unwrap();
    }
    done
}

#[tokio::test]
async fn an_approval_covers_the_uploaded_templates_and_refuses_the_uploader() {
    if !admitted("an_approval_covers_the_uploaded_templates_and_refuses_the_uploader") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    uploaded(&store).await;
    assert!(matches!(
        approved_by(&store, "uploader").await,
        Err(ArtefactError::SelfApproval)
    ));
    approved_by(&store, "approver").await.unwrap();
    assert!(matches!(
        approved_by(&store, "approver").await,
        Err(ArtefactError::Approved)
    ));
    let mut conn = store.pool().acquire().await.unwrap();
    assert_eq!(
        ApprovalState::Approved,
        state(&mut conn, &ARTEFACT).await.unwrap()
    );
    let rows = approvals(&mut conn, Some(&ARTEFACT), Window::ALL)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].templates, vec![TEMPLATE.to_vec()]);
    assert_eq!(rows[0].action_classes, r#"{"risk": "score"}"#);
    assert_eq!(
        (1, 0),
        (
            approvals(&mut conn, Some(&ARTEFACT), Window::new(0, 1))
                .await
                .unwrap()
                .len(),
            approvals(&mut conn, Some(&ARTEFACT), Window::new(1, 1))
                .await
                .unwrap()
                .len()
        ),
        "the window pages the rows in the statement"
    );
    assert_eq!(
        templates(&mut conn, &ARTEFACT).await.unwrap(),
        vec![TEMPLATE]
    );
}

#[tokio::test]
async fn a_withdrawn_grant_is_no_longer_the_grant_that_acts() {
    if !admitted("a_withdrawn_grant_is_no_longer_the_grant_that_acts") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    uploaded(&store).await;
    assert!(matches!(
        enabled_by(&store, "approver").await,
        Err(ArtefactError::NotApproved)
    ));
    approved_by(&store, "approver").await.unwrap();
    for refused in ["uploader", "author"] {
        assert!(matches!(
            enabled_by(&store, refused).await,
            Err(ArtefactError::SelfApproval)
        ));
    }
    let grant_id = enabled_by(&store, "approver").await.unwrap();
    let mut conn = store.pool().acquire().await.unwrap();
    let held = grant(&mut conn, &ARTEFACT, &[TEMPLATE], Some("out"))
        .await
        .unwrap();
    assert_eq!(held.map(|held| held.id), Some(grant_id));
    assert_eq!(
        None,
        grant(&mut conn, &ARTEFACT, &[TEMPLATE], Some("other"))
            .await
            .unwrap(),
        "a grant covers only the outputs it names"
    );
    drop(conn);

    withdrawn_by(&store, grant_id).await.unwrap();
    let mut conn = store.pool().acquire().await.unwrap();
    assert_eq!(
        None,
        grant(&mut conn, &ARTEFACT, &[TEMPLATE], Some("out"))
            .await
            .unwrap()
    );
    assert!(withdrawn(&mut conn, grant_id).await.unwrap());
    let rows = grants(&mut conn, Some(&ARTEFACT), Window::ALL)
        .await
        .unwrap();
    assert_eq!(rows[0].state, "withdrawn");
    assert_eq!(rows[0].withdraws, Some(grant_id));
    drop(conn);
    assert!(matches!(
        withdrawn_by(&store, grant_id).await,
        Err(ArtefactError::NoGrant)
    ));
}

#[tokio::test]
async fn a_second_lifecycle_move_is_refused() {
    if !admitted("a_second_lifecycle_move_is_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    uploaded(&store).await;
    for (state, outcome) in [("deprecated", true), ("rejected", false)] {
        let mut tx = store.pool().begin().await.unwrap();
        let moved_now = lifecycle::set(
            &mut tx,
            application(),
            UNREAD,
            &Move {
                artefact: &ARTEFACT,
                state,
                set_by: "author",
            },
        )
        .await;
        assert_eq!(moved_now.is_ok(), outcome, "{state}");
        if outcome {
            tx.commit().await.unwrap();
        } else {
            assert!(matches!(moved_now, Err(ArtefactError::LifecycleMoved)));
        }
    }
    let mut conn = store.pool().acquire().await.unwrap();
    assert_eq!(
        Some("deprecated".to_owned()),
        moved(&mut conn, &ARTEFACT).await.unwrap()
    );
}

/// The rows each step wrote, with the entry each names.
async fn written(store: &Store) -> Vec<(String, String, Vec<u8>)> {
    sqlx::query_as(
        "SELECT 'approval', state, journal_entry FROM approval \
         UNION ALL SELECT 'grant', state, journal_entry FROM automation_grant \
         UNION ALL SELECT 'lifecycle', state, journal_entry FROM artefact_lifecycle \
         ORDER BY 3",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn the_replay_applies_each_step_again_under_its_entry() {
    if !admitted("the_replay_applies_each_step_again_under_its_entry") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    uploaded(&store).await;
    approved_by(&store, "approver").await.unwrap();
    let grant_id = enabled_by(&store, "approver").await.unwrap();
    withdrawn_by(&store, grant_id).await.unwrap();
    enabled_by(&store, "approver").await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    lifecycle::set(
        &mut tx,
        application(),
        UNREAD,
        &Move {
            artefact: &ARTEFACT,
            state: "deprecated",
            set_by: "author",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        Outcome::Clean,
        publish(store.pool(), &sink, POLICY).await.unwrap().outcome
    );

    let (_held, same) = {
        let (postgres, owner) = migrated().await;
        let same = login_as(&postgres, &owner, "ferrotask_application").await;
        uploaded(&same).await;
        enter_safe_mode(same.pool(), application(), highest(&sink).await)
            .await
            .unwrap();
        ((postgres, owner), same)
    };
    let report = replay(same.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert_eq!(
        vec![Replayed::Applied; 5],
        report
            .entries
            .iter()
            .map(|(_, replayed)| *replayed)
            .collect::<Vec<_>>()
    );
    assert_eq!(written(&store).await, written(&same).await);
    let mut conn = same.pool().acquire().await.unwrap();
    let held = grant(&mut conn, &ARTEFACT, &[TEMPLATE], Some("out"))
        .await
        .unwrap();
    assert!(
        held.is_some(),
        "the grant enabled after the withdrawal acts"
    );
}
