// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points (`docs/architecture.md` section 9.4): one row
//! per key, sealed under the EHR's key, claimed by one transaction at a
//! time, and kept with the CDR's status, class and request id after a
//! failed attempt.

use std::time::Duration;

use ferrotask_operator_api::governance::WaitingState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::commit::waiting;
use ferrotask_store::commit::{
    self, COMPOSITION_COLUMN, CommitPointError, Failure, NewPoint, Next, Owner, State,
};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::halt::Halts;
use ferrotask_store::history;
use ferrotask_store::journal::{JournalError, SinkView};
use ferrotask_store::page::Window;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated, run, signer};

const ARTEFACT: [u8; 32] = crate::support::EMPTY_OBJECT;

/// No halt in force.
pub(crate) const CALM: Halts = Halts {
    global: false,
    safe_mode: false,
    artefacts: std::collections::BTreeSet::new(),
};
pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0c01);
const OTHER: Uuid = Uuid::from_u128(0x0c02);
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const COMPOSITION: &[u8] = br#"{"_type":"COMPOSITION","name":{"value":"14 days"}}"#;

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

pub(crate) fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

pub(crate) async fn executions(owner: &Store) {
    run(
        owner,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
    for execution in [EXECUTION, OTHER] {
        run(
            owner,
            format!(
                "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
                 VALUES ('{execution}', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'group', 'planned', '{{}}'::jsonb, {deployed_values})",
                deploy = crate::records::DEPLOY,
                deployed_columns = crate::records::DEPLOYED_COLUMNS,
                deployed_values = crate::records::DEPLOYED_VALUES,
            ),
        )
        .await
        .unwrap();
    }
}

pub(crate) fn point(execution: Uuid, key: &str) -> NewPoint<'_> {
    NewPoint {
        owner: Owner::Execution(execution),
        artefact_hash: &ARTEFACT,
        key,
        template_id: "ferrotask.follow_up.v1",
        ehr_id: EHR,
        composition: COMPOSITION,
        description: Some("decision record dr-1"),
    }
}

/// Asserts that the point `id` stores nothing about the subject in the
/// clear.
async fn sealed(pool: &sqlx::PgPool, id: Uuid) {
    let (ehr_sealed, composition_sealed): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT ehr_id_sealed, composition_sealed FROM commit_point WHERE commit_id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap();
    for sealed in [&ehr_sealed, &composition_sealed] {
        assert!(
            !sealed.windows(7).any(|window| window == b"14 days")
                && !sealed.windows(36).any(|window| window == EHR.as_bytes()),
            "nothing about the subject is stored in the clear"
        );
    }
}

/// Claims the next point for one test replica, as a pass of one claims
/// it.
pub(crate) async fn claim_one(
    tx: &mut sqlx::PgConnection,
    attempted: &[Uuid],
    halts: &Halts,
) -> Result<Option<commit::Claimed>, CommitPointError> {
    let (mut claimed, _until) = commit::lease::claim(
        tx,
        ("replica", Duration::from_secs(60)),
        1,
        attempted,
        halts,
    )
    .await?;
    Ok(claimed.pop())
}

#[tokio::test]
async fn a_commit_point_is_one_sealed_row_per_key_claimed_by_one_transaction() {
    if !admitted("a_commit_point_is_one_sealed_row_per_key_claimed_by_one_transaction") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool();
    let subject = subject::key_for(pool, EHR, &lookup(), &kek())
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let id = commit::record(&mut tx, &subject, &point(EXECUTION, "k::1"))
        .await
        .unwrap();
    let again = commit::record(&mut tx, &subject, &point(EXECUTION, "k::1"))
        .await
        .unwrap();
    assert_eq!(id, again, "one key holds one point");
    assert!(matches!(
        commit::record(&mut tx, &subject, &point(OTHER, "k::1")).await,
        Err(CommitPointError::OtherExecution)
    ));
    tx.commit().await.unwrap();

    sealed(pool, id).await;

    let mut first = pool.begin().await.unwrap();
    let claimed = claim_one(&mut first, &[], &CALM).await.unwrap().unwrap();
    assert_eq!(id, claimed.commit_id);
    assert_eq!(State::Intent, claimed.state);
    let mut second = pool.begin().await.unwrap();
    assert!(
        claim_one(&mut second, &[], &CALM).await.unwrap().is_none(),
        "a claimed point is skipped by every other transaction"
    );
    second.rollback().await.unwrap();
    let opened = claimed.open(&mut first, &kek()).await.unwrap();
    assert_eq!(EHR.as_bytes(), opened.ehr_id.as_slice());
    assert_eq!(COMPOSITION, opened.composition.as_slice());
    commit::failed(
        &mut first,
        id,
        &Failure {
            status: Some(503),
            class: None,
            request_id: Some("req-1"),
        },
        Next::Retry(Duration::ZERO),
    )
    .await
    .unwrap();
    first.commit().await.unwrap();

    let kept = commit::point(pool, id).await.unwrap();
    assert_eq!(
        State::Intent,
        kept.state,
        "a failed attempt keeps the point"
    );
    assert_eq!(1, kept.attempts);
    assert_eq!(Some(503), kept.cdr_status);
    assert_eq!(Some("req-1"), kept.request_id.as_deref());

    let mut tx = pool.begin().await.unwrap();
    let claimed = claim_one(&mut tx, &[], &CALM).await.unwrap().unwrap();
    let opened = claimed.open(&mut tx, &kek()).await.unwrap();
    commit::committed(&mut tx, &opened.subject, id, "v::ferroehr.test::1")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let done = commit::point(pool, id).await.unwrap();
    assert_eq!(State::Committed, done.state);
    assert_eq!(2, done.attempts);
    assert_eq!(None, done.cdr_status, "a committed point keeps no failure");
    assert_eq!(
        b"v::ferroehr.test::1".as_slice(),
        commit::version(pool, &subject, id)
            .await
            .unwrap()
            .as_slice()
    );
    let mut tx = pool.begin().await.unwrap();
    assert!(claim_one(&mut tx, &[], &CALM).await.unwrap().is_none());
    let other = commit::record(&mut tx, &subject, &point(EXECUTION, "k::2"))
        .await
        .unwrap();
    assert!(
        claim_one(&mut tx, &[other], &CALM).await.unwrap().is_none(),
        "a point attempted in this pass is not claimed again"
    );
    assert_eq!("commit_point.composition_sealed", COMPOSITION_COLUMN);
}

#[tokio::test]
async fn a_point_whose_budget_ran_out_waits_in_commit_pending_and_keeps_every_attempt() {
    if !admitted("a_point_whose_budget_ran_out_waits_in_commit_pending_and_keeps_every_attempt") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool();
    let subject = subject::key_for(pool, EHR, &lookup(), &kek())
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let id = commit::record(&mut tx, &subject, &point(EXECUTION, "k::p"))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    let claimed = claim_one(&mut tx, &[], &CALM).await.unwrap().unwrap();
    let opened = claimed.open(&mut tx, &kek()).await.unwrap();
    commit::record_attempt(&mut tx, &opened.subject, &claimed, br#"{"attempt":2}"#)
        .await
        .unwrap();
    commit::failed(
        &mut tx,
        id,
        &Failure::default(),
        Next::Pending(Duration::from_secs(600)),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        State::CommitPending,
        commit::point(pool, id).await.unwrap().state
    );
    let mut tx = pool.begin().await.unwrap();
    assert!(
        claim_one(&mut tx, &[], &CALM).await.unwrap().is_none(),
        "a pending point waits its delay"
    );
    let halted = Halts {
        artefacts: [ARTEFACT].into(),
        ..Halts::default()
    };
    assert!(
        claim_one(&mut tx, &[], &halted).await.unwrap().is_some(),
        "a halt reaches a point at once"
    );
    tx.rollback().await.unwrap();
    let retry = async |view: SinkView| {
        let mut tx = pool.begin().await.unwrap();
        let retried =
            commit::retry::retry_now(&mut tx, signer().as_ref(), view, (id, "operator-1")).await?;
        tx.commit().await.unwrap();
        Ok::<_, CommitPointError>(retried)
    };
    let open = SinkView {
        highest: None,
        writable: true,
    };
    let outage = SinkView {
        highest: None,
        writable: false,
    };
    assert!(matches!(
        retry(outage).await,
        Err(CommitPointError::Journal(JournalError::SinkUnavailable))
    ));
    assert_eq!(
        0,
        retries(pool).await.len(),
        "a refused retry leaves no entry"
    );
    retry(open).await.unwrap();
    let entries = retries(pool).await;
    assert_eq!(1, entries.len());
    assert_eq!(
        (
            Some(id.to_string()),
            Some("operator-1".to_owned()),
            Some(hex::encode(ARTEFACT))
        ),
        entries[0]
    );
    let rows = history::rows(pool, id).await.unwrap();
    assert_eq!(1, rows.len());
    assert_eq!(commit::COMMIT_ATTEMPT, rows[0].event_kind);
    assert_eq!(
        Some(subject.key_id()),
        rows[0].key_id,
        "the attempt is sealed"
    );
}

/// The commit id, the operator and the artefact hash of each retry the
/// journal holds.
async fn retries(pool: &sqlx::PgPool) -> Vec<(Option<String>, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT entry ->> 'commit_id', entry ->> 'retried_by', entry ->> 'artefact_hash' \
         FROM (SELECT convert_from(entry, 'UTF8')::jsonb -> 'entry' AS entry FROM journal_outbox) e \
         WHERE entry ->> 'type' = 'commit_point_retry'",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Records the point `owner` under `key`, records one attempt of it and
/// answers the attempt's outcome with the point's history.
async fn attempted(
    pool: &sqlx::PgPool,
    owner: Owner<'_>,
    key: &str,
) -> (Result<(), CommitPointError>, Vec<history::Row>) {
    let subject = subject::key_for(pool, EHR, &lookup(), &kek())
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let id = commit::record(
        &mut tx,
        &subject,
        &NewPoint {
            owner,
            ..point(EXECUTION, key)
        },
    )
    .await
    .unwrap();
    let claimed = commit::lock(&mut tx, id).await.unwrap().unwrap();
    let outcome = commit::record_attempt(&mut tx, &subject, &claimed, br#"{"attempt":1}"#).await;
    if outcome.is_ok() {
        tx.commit().await.unwrap();
    } else {
        tx.rollback().await.unwrap();
    }
    (outcome, history::rows(pool, id).await.unwrap())
}

// NOTE: FerroHEALTH governance profile, "Deployments": an execution's records are retained as the data category of the deployment it was created through.
#[tokio::test]
async fn an_attempt_is_retained_as_its_executions_data_category() {
    if !admitted("an_attempt_is_retained_as_its_executions_data_category") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let (outcome, rows) = attempted(
        application.pool(),
        Owner::Execution(EXECUTION),
        "k::category",
    )
    .await;
    outcome.unwrap();
    assert_eq!(
        vec!["local|default"],
        rows.iter()
            .map(|row| row.data_category.as_str())
            .collect::<Vec<_>>(),
        "the category the execution took from its deployment"
    );
}

#[tokio::test]
async fn an_attempt_of_a_decision_is_retained_as_its_records_data_category() {
    if !admitted("an_attempt_of_a_decision_is_retained_as_its_records_data_category") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool();
    let uid = Uuid::from_u128(0x0d01);
    held_decision(pool, uid).await;
    let act = br#"{"_type":"UNATTENDED_ACT_RECORD"}"#;
    let (outcome, rows) = attempted(
        pool,
        Owner::Decision {
            uid,
            act,
            caused_at: None,
        },
        "k::decided",
    )
    .await;
    outcome.unwrap();
    assert_eq!(
        vec!["local|screening"],
        rows.iter()
            .map(|row| row.data_category.as_str())
            .collect::<Vec<_>>()
    );
}

/// Writes the decision record `uid` in `pool`, retained as
/// `local|screening`.
pub(crate) async fn held_decision(pool: &sqlx::PgPool, uid: Uuid) {
    let subject = subject::key_for(pool, EHR, &lookup(), &kek())
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    decision::write(
        &mut tx,
        &subject,
        &NewRecord {
            uid,
            artefact_kind: ArtefactKind::Cds,
            data_category: "local|screening",
            body: b"{\"evaluation\": \"synthetic\"}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn an_attempt_of_an_execution_names_the_work_plan_kind() {
    if !admitted("an_attempt_of_an_execution_names_the_work_plan_kind") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let (outcome, rows) = attempted(
        application.pool(),
        Owner::Execution(EXECUTION),
        "k::tp-kind",
    )
    .await;
    outcome.unwrap();
    assert_eq!(
        vec!["tp"],
        rows.iter()
            .map(|row| row.artefact_kind.as_str())
            .collect::<Vec<_>>(),
        "an execution's point is made by its work plan"
    );
}

#[tokio::test]
async fn an_attempt_of_a_decision_names_the_decision_module_kind() {
    if !admitted("an_attempt_of_a_decision_names_the_decision_module_kind") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool();
    let uid = Uuid::from_u128(0x0d03);
    held_decision(pool, uid).await;
    let act = br#"{"_type":"UNATTENDED_ACT_RECORD"}"#;
    let (outcome, rows) = attempted(
        pool,
        Owner::Decision {
            uid,
            act,
            caused_at: None,
        },
        "k::cds-kind",
    )
    .await;
    outcome.unwrap();
    assert_eq!(
        vec!["cds"],
        rows.iter()
            .map(|row| row.artefact_kind.as_str())
            .collect::<Vec<_>>(),
        "a decision record's point is made by its decision module"
    );
}

#[tokio::test]
async fn an_attempt_of_a_decision_record_not_held_is_refused() {
    if !admitted("an_attempt_of_a_decision_record_not_held_is_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let uid = Uuid::from_u128(0x0d02);
    let act = br#"{"_type":"UNATTENDED_ACT_RECORD"}"#;
    let (outcome, rows) = attempted(
        application.pool(),
        Owner::Decision {
            uid,
            act,
            caused_at: None,
        },
        "k::unheld",
    )
    .await;
    assert!(
        matches!(outcome, Err(CommitPointError::NoDecision)),
        "{outcome:?}"
    );
    assert!(rows.is_empty(), "no attempt is kept");
}

/// Records three points in `pool`: one left in intent, one moved to
/// `commit pending` and one held, each with a last attempt invented for
/// the case; returns the pending and the held point.
async fn waiting_stored(pool: &sqlx::PgPool) -> (Uuid, Uuid) {
    let subject = subject::key_for(pool, EHR, &lookup(), &kek())
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let mut ids = Vec::new();
    for key in ["k::intent", "k::pending", "k::held"] {
        ids.push(
            commit::record(&mut tx, &subject, &point(EXECUTION, key))
                .await
                .unwrap(),
        );
    }
    let [_intent, pending, held] = ids[..] else {
        panic!("three points")
    };
    let refused = Failure {
        status: Some(503),
        class: Some("unavailable"),
        request_id: Some("req-pending-1"),
    };
    commit::failed(
        &mut tx,
        pending,
        &refused,
        Next::Pending(Duration::from_secs(600)),
    )
    .await
    .unwrap();
    commit::hold(
        &mut tx,
        held,
        &Failure {
            status: Some(401),
            class: Some("unauthorised"),
            request_id: Some("req-held-1"),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (pending, held)
}

#[tokio::test]
async fn the_waiting_points_list_commit_pending_then_held_with_their_last_attempt_only() {
    if !admitted("the_waiting_points_list_commit_pending_then_held_with_their_last_attempt_only") {
        return;
    }
    let (postgres, owner) = migrated().await;
    executions(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool();
    let (pending, held) = waiting_stored(pool).await;
    let listed = waiting::points(pool, &WaitingState::ALL, Window::ALL)
        .await
        .unwrap();
    assert_eq!(
        vec![
            (pending, WaitingState::CommitPending),
            (held, WaitingState::Held)
        ],
        listed
            .iter()
            .map(|point| (point.commit_id, point.state))
            .collect::<Vec<_>>(),
        "an intent does not wait, and commit pending lists first"
    );
    let [first, second] = listed.as_slice() else {
        panic!("two points")
    };
    assert_eq!(
        (Some(503), Some("unavailable"), Some("req-pending-1"), 1),
        (
            first.cdr_status,
            first.refusal_class.as_deref(),
            first.request_id.as_deref(),
            first.attempts
        )
    );
    assert!(
        first
            .next_attempt
            .as_deref()
            .is_some_and(|at| at.ends_with('Z')),
        "a pending point names its next attempt"
    );
    assert_eq!(
        (Some(401), Some("unauthorised"), Some("req-held-1"), None),
        (
            second.cdr_status,
            second.refusal_class.as_deref(),
            second.request_id.as_deref(),
            second.next_attempt.as_deref()
        ),
        "a held point waits for an operator, not a schedule"
    );
    let only_held = waiting::points(pool, &[WaitingState::Held], Window::ALL)
        .await
        .unwrap();
    assert_eq!(
        vec![held],
        only_held
            .iter()
            .map(|point| point.commit_id)
            .collect::<Vec<_>>()
    );
    let paged = waiting::points(pool, &WaitingState::ALL, Window::new(1, 1))
        .await
        .unwrap();
    assert_eq!(
        vec![held],
        paged
            .iter()
            .map(|point| point.commit_id)
            .collect::<Vec<_>>()
    );
    let debug = format!("{listed:?}");
    assert!(
        !debug.contains(EHR) && !debug.contains("14 days"),
        "a listed point names neither the EHR nor the composition"
    );
}
