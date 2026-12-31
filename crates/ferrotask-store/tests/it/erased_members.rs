// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A group execution over two patients, one of whom is erased: the erased
//! patient's member ends as a tombstone in the clear that names no one, the
//! other patient's task runs on, the group's aggregate state treats the
//! erased member as one that ended without succeeding (PROC 2.0.0 draft,
//! "Aggregate state"), the history keeps the erased patient's events as
//! ciphertext under a destroyed key while the chain verifies, and an
//! erasure replayed after a restore ends the member again. Each case says
//! it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::path::Path;
use std::sync::Arc;

use ferrotask_engine::execution::{Act, Loaded};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_store::erasure::{self, Erasure, settle};
use ferrotask_store::executor::task::Transitioning;
use ferrotask_store::executor::{self};
use ferrotask_store::history;
use ferrotask_store::privacy::{Journal, Origin};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, Keyring};
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::executor::{EXECUTION, at, group, nurse, task, work_plan};
use crate::journal_sink::{UNREAD, privacy};
use crate::records;
use crate::support::{SERVICE, admitted, login_as, migrated, run};

/// The EHR the fixture CDR holds for `synthetic-subject-1`, the patient
/// the cases erase.
const ERASED_EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// The EHR the fixture CDR holds for `synthetic-subject-2`, the patient
/// whose task runs on.
const KEPT_EHR: &str = "0b5c1e2d-3f4a-4b6c-8d7e-9f0a1b2c3d4e";

fn cdr() -> FixtureCdr {
    FixtureCdr::from_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ferrotask-testkit/fixtures/cdr"),
    )
    .unwrap()
}

fn lookup() -> Arc<LookupKeys> {
    Arc::new(LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap())
}

fn kek() -> Arc<Kek> {
    Arc::new(Kek::new("kek-1", &[0x4b; 32]).unwrap())
}

fn journal() -> Journal<'static> {
    Journal {
        signer: privacy(),
        view: UNREAD,
    }
}

/// Task `id` whose focus is the plan's parameter `patient`, required or
/// not.
fn focused(id: &str, patient: &str, required: bool) -> Value {
    let mut item = task(id);
    item["focus"] =
        json!({"_type": "CONTEXT_EXPRESSION", "expression": patient, "type": "PARTY_REF"});
    item["required"] = json!(required);
    item
}

/// A group-subject work plan whose body is a parallel group of `erased`,
/// the first patient's task, and `kept`, the second's.
fn round(erased_required: bool) -> WorkPlan {
    let body = group(
        "body",
        "parallel",
        &[
            focused("erased", "first", erased_required),
            focused("kept", "second", true),
        ],
    );
    let mut definition = serde_json::to_value(work_plan(&body)).unwrap();
    definition["subject_kind"] = json!("group");
    for name in ["first", "second"] {
        definition["context"].as_array_mut().unwrap().push(json!({
            "_type": "PARAMETER_VARIABLE", "name": name, "type": "PARTY_REF",
            "patient_derived": false, "is_mandatory": true
        }));
    }
    serde_json::from_value(definition).unwrap()
}

fn party(subject: &str) -> Value {
    json!({
        "_type": "PARTY_REF",
        "namespace": "ferrotask.test",
        "type": "PERSON",
        "id": {"_type": "GENERIC_ID", "value": subject, "scheme": "local"}
    })
}

fn parameters() -> Vec<Supplied> {
    let supplied = |name: &str, r#type: &str, value: Value| Supplied {
        name: name.to_owned(),
        r#type: r#type.to_owned(),
        value,
    };
    vec![
        supplied("target_volume", "Integer", json!(500)),
        supplied("first", "PARTY_REF", party("synthetic-subject-1")),
        supplied("second", "PARTY_REF", party("synthetic-subject-2")),
    ]
}

/// A group execution's recording: no key of its own, each patient's key
/// through `ring`.
fn recording(ring: &Keyring) -> Recording<'_> {
    Recording {
        subject: None,
        service: Some(SERVICE),
        keyring: Some(ring),
    }
}

/// The running case: the owner, the application and privacy roles, and
/// the keyring the application seals with.
struct Case {
    owner: Store,
    application: Store,
    privacy: Store,
    ring: Keyring,
    plan: WorkPlan,
    _containers: Box<dyn std::any::Any>,
}

/// [`EXECUTION`] of [`round`] created and activated, its two members
/// reached and sealed each under its own patient's key.
async fn running(erased_required: bool) -> Case {
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let ring = Keyring::new(application.pool().clone(), kek(), lookup());
    let plan = round(erased_required);
    let definition = records::definition_of(&application, &plan).await;
    let (caller, at) = (nurse(), at());
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let parameters = parameters();
    executor::create(
        application.pool(),
        &Create {
            definition: &plan,
            content_hash: &hex::encode(definition),
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Group,
            subject: &subject,
            ehr_id: None,
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &parameters,
            uid: EXECUTION.into(),
            history_head: Uuid::nil().into(),
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &records::deployed(&application, &definition).await,
        recording(&ring),
    )
    .await
    .unwrap();
    executor::activate(
        application.pool(),
        &cdr(),
        EXECUTION,
        None,
        &plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&ring),
    )
    .await
    .unwrap();
    Case {
        owner,
        application,
        privacy,
        ring,
        plan,
        _containers: Box::new(postgres),
    }
}

/// The item execution of `item`, its state and its record as stored in
/// the clear, if it is.
async fn member(owner: &Store, item: &str) -> (Uuid, String, Option<Value>, Option<Uuid>) {
    sqlx::query_as(
        "SELECT item_execution_id, state, record, key_id FROM item_execution \
         WHERE execution_id = $1 AND item_id = $2",
    )
    .bind(EXECUTION)
    .bind(item)
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

/// The record `uid` rebuilt from [`EXECUTION`]'s history: every event it can
/// still read, those in the clear, applied in order; the events sealed under
/// an erased key stay unreadable.
async fn rebuilt(owner: &Store, uid: Uuid) -> Value {
    let mut record = serde_json::Map::new();
    for row in history::rows(owner.pool(), EXECUTION).await.unwrap() {
        if row.key_id.is_some() {
            continue;
        }
        let Some(event) = history::decode(&row.event_kind, &row.body).unwrap() else {
            continue;
        };
        if ferrotask_engine::history::read::target(&event).map(|target| target.value().to_owned())
            == Some(uid.to_string())
        {
            ferrotask_engine::history::read::apply(&mut record, &event);
        }
    }
    Value::Object(record)
}

/// The nurse's `verb` on the `kept` patient's task.
async fn move_kept(case: &Case, verb: &str) {
    let (uid, ..) = member(&case.owner, "kept").await;
    let key = case.ring.ehr(KEPT_EHR).await.unwrap();
    let read = executor::task::read_task(case.application.pool(), uid, Some(&key))
        .await
        .unwrap();
    let (caller, at) = (nurse(), at());
    let verb = serde_json::from_value(json!(verb)).unwrap();
    executor::task::transition(
        case.application.pool(),
        &cdr(),
        Transitioning {
            task: uid,
            expected: read.row_version,
            verb: &verb,
            definition: &case.plan,
            task_definitions: &[],
            entries: Vec::new(),
            rights: ferrotask_engine::perform::Rights::default(),
            comment: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(&case.ring),
    )
    .await
    .unwrap();
}

/// Runs the step after each member an erasure ended, as `serve`'s
/// scheduler does, and returns how many it took.
async fn settle_all(case: &Case) -> usize {
    let mut taken = 0;
    loop {
        let mut tx = case.application.pool().begin().await.unwrap();
        let Some(erased) = settle::due(&mut tx, 1).await.unwrap().pop() else {
            return taken;
        };
        let now: jiff::ZonedDateTime = "2026-12-11T10:00:00Z[UTC]".parse().unwrap();
        settle::member(&mut tx, &cdr(), erased, &now, recording(&case.ring))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        taken += 1;
    }
}

/// The work plan execution's status and the body group's state.
async fn progress(owner: &Store) -> (String, String) {
    let status: String =
        sqlx::query_scalar("SELECT status FROM work_plan_execution WHERE execution_id = $1")
            .bind(EXECUTION)
            .fetch_one(owner.pool())
            .await
            .unwrap();
    let (_, body, ..) = member(owner, "body").await;
    (status, body)
}

/// Asserts that `erased` is the tombstone of an abandoned member: in the
/// clear, outcome `erased`, and naming no patient.
fn tombstone(erased: &(Uuid, String, Option<Value>, Option<Uuid>)) {
    let (_, state, record, key_id) = erased;
    assert_eq!("abandoned", state, "the erased member ends");
    assert_eq!(&None, key_id, "its tombstone is in the clear");
    let record = record
        .as_ref()
        .expect("the tombstone is stored in the clear");
    assert_eq!("abandoned", record["state"]);
    assert_eq!(
        "erased",
        record["business_status"]["defining_code"]["code_string"]
    );
    assert!(record["end_time"].is_object(), "{record}");
    for personal in ["focus", "ehr_id", "owner", "entries", "reported_entries"] {
        assert!(
            record.get(personal).is_none_or(Value::is_null),
            "{personal}: {record}"
        );
    }
}

#[tokio::test]
async fn an_erased_patient_s_optional_member_ends_and_the_other_patient_s_task_runs_on() {
    if !admitted("an_erased_patient_s_optional_member_ends_and_the_other_patient_s_task_runs_on") {
        return;
    }
    let case = running(false).await;
    let before = member(&case.owner, "erased").await;
    let erased_key = case.ring.ehr(ERASED_EHR).await.unwrap().key_id();
    assert_eq!(
        Some(erased_key),
        before.3,
        "each member is sealed under its own patient's key"
    );
    assert_ne!(
        Some(erased_key),
        member(&case.owner, "kept").await.3,
        "and the other patient's under theirs"
    );

    let outcome = erasure::erase_ehr(case.privacy.pool(), ERASED_EHR, &lookup(), journal())
        .await
        .unwrap();
    assert!(
        matches!(outcome, erasure::Erasure::Erased { .. }),
        "{outcome:?}"
    );
    let erased = member(&case.owner, "erased").await;
    tombstone(&erased);
    assert_eq!(
        erased.2.clone().unwrap(),
        rebuilt(&case.owner, erased.0).await,
        "the history rebuilds the tombstone from its event (rule H1)"
    );
    let (_, kept_state, ..) = member(&case.owner, "kept").await;
    assert_eq!("available", kept_state, "the other patient's task runs on");
    assert_eq!(
        1,
        settle_all(&case).await,
        "the scheduler takes the member once"
    );
    assert_eq!(
        ("active".to_owned(), "available".to_owned()),
        progress(&case.owner).await,
        "an optional erased member is ignored, so the group waits on the other, not yet started"
    );

    move_kept(&case, "commence").await;
    move_kept(&case, "finish").await;
    assert_eq!(
        ("completed".to_owned(), "completed".to_owned()),
        progress(&case.owner).await,
        "the group completes on the other patient's task"
    );

    let rows = history::rows(case.application.pool(), EXECUTION)
        .await
        .unwrap();
    let sealed: Vec<Uuid> = rows.iter().filter_map(|row| row.key_id).collect();
    assert!(
        sealed.contains(&erased_key),
        "the erased patient's events stay in the chain"
    );
    let gone = subject::erased(case.application.pool(), &sealed)
        .await
        .unwrap();
    assert_eq!(
        vec![erased_key],
        gone.into_iter().collect::<Vec<_>>(),
        "and read as placeholders under the destroyed key, the other patient's as events"
    );
    assert!(
        history::verify(case.application.pool(), EXECUTION)
            .await
            .is_ok(),
        "the chain verifies"
    );
    let timers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM timer t JOIN scope s USING (scope_id) \
         WHERE s.record_uid = $1 AND t.disarmed_at IS NULL AND t.fired_at IS NULL",
    )
    .bind(before.0)
    .fetch_one(case.owner.pool())
    .await
    .unwrap();
    assert_eq!(0, timers, "the erased member's timers are disarmed");
}

#[tokio::test]
async fn an_erased_patient_s_required_member_fails_the_group_by_the_aggregate_rule() {
    if !admitted("an_erased_patient_s_required_member_fails_the_group_by_the_aggregate_rule") {
        return;
    }
    let case = running(true).await;
    erasure::erase_ehr(case.privacy.pool(), ERASED_EHR, &lookup(), journal())
        .await
        .unwrap();
    tombstone(&member(&case.owner, "erased").await);
    settle_all(&case).await;
    move_kept(&case, "commence").await;
    move_kept(&case, "finish").await;
    let (_, body) = progress(&case.owner).await;
    assert_ne!(
        "completed", body,
        "a required member that ended without succeeding keeps the group from succeeding"
    );
}

#[tokio::test]
async fn an_erasure_replayed_after_a_restore_ends_the_member_again() {
    if !admitted("an_erasure_replayed_after_a_restore_ends_the_member_again") {
        return;
    }
    let case = running(false).await;
    let key_id = case.ring.ehr(ERASED_EHR).await.unwrap().key_id();
    // The erasure was requested and journalled; the restore lost its
    // effect, and the journal replay wrote the request's entry back.
    let mut tx = case.privacy.pool().begin().await.unwrap();
    ferrotask_store::privacy::request(&mut tx, journal(), key_id, Origin::PrivacyRequest)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    run(
        &case.owner,
        "DELETE FROM erasure_request; \
         INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, \
         window_sink_seq, entered_by) VALUES ('entered', 1, decode(repeat('a3', 32), 'hex'), \
         0, 1, 'replica')"
            .to_owned(),
    )
    .await
    .unwrap();
    assert_eq!(
        "available",
        member(&case.owner, "erased").await.1,
        "the restore lost it"
    );

    let replayed =
        ferrotask_store::erasure_replay::erasure_replay(case.privacy.pool(), journal(), &[])
            .await
            .unwrap();
    assert_eq!(
        vec![key_id],
        replayed.erased,
        "the replay erases the subject again"
    );
    tombstone(&member(&case.owner, "erased").await);
    assert!(
        history::verify(case.application.pool(), EXECUTION)
            .await
            .is_ok(),
        "the chain verifies"
    );
}

#[tokio::test]
async fn an_erasure_waits_for_a_writer_in_the_group_and_both_end() {
    if !admitted("an_erasure_waits_for_a_writer_in_the_group_and_both_end") {
        return;
    }
    let case = running(false).await;
    let key_id = case.ring.ehr(ERASED_EHR).await.unwrap().key_id();
    let mut writer = case.application.pool().begin().await.unwrap();
    sqlx::query("SELECT FROM work_plan_execution WHERE execution_id = $1 FOR UPDATE")
        .bind(EXECUTION)
        .execute(&mut *writer)
        .await
        .unwrap();
    let pool = case.privacy.pool().clone();
    let erasing =
        tokio::spawn(
            async move { erasure::erase_ehr(&pool, ERASED_EHR, &lookup(), journal()).await },
        );
    waits(&case.owner, &erasing).await;
    let added = sqlx::query(
        "INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, \
         item_id, execution_number, parent, state, key_id, record_sealed, seal_algorithm) \
         SELECT gen_random_uuid(), execution_id, plan_execution_id, is_group, item_id, \
         execution_number + 1, parent, state, key_id, record_sealed, seal_algorithm \
         FROM item_execution WHERE execution_id = $1 AND item_id = 'erased'",
    )
    .bind(EXECUTION)
    .execute(&mut *writer)
    .await
    .expect("the writer takes the patient's key while the erasure waits for the group");
    assert_eq!(1, added.rows_affected());
    writer.commit().await.unwrap();
    let erased = erasing.await.unwrap().unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
    let left: (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE key_id = $2 OR record_sealed IS NOT NULL) \
         FROM item_execution WHERE execution_id = $1 AND item_id = 'erased'",
    )
    .bind(EXECUTION)
    .bind(key_id)
    .fetch_one(case.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        (2, 0),
        left,
        "the member the writer added is a tombstone too"
    );
}

/// Returns once `erasing` waits for a lock another transaction holds.
async fn waits<T>(owner: &Store, erasing: &tokio::task::JoinHandle<T>) {
    for _ in 0..100_000 {
        assert!(!erasing.is_finished(), "the erasure waits for the writer");
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE cardinality(pg_blocking_pids(pid)) > 0",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap();
        if blocked > 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the erasure neither waits nor ends");
}
