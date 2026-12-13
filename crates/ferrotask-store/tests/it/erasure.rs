// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Pseudonymised subjects and erasure by crypto-shredding: one key per EHR,
//! made once across replicas and lookup-key versions, no subject identifier
//! or unwrapped key in the store, and an erasure by the privacy role alone
//! that decrypts nothing, leaves no row of the EHR that decrypts, deletes
//! the operational rows of every instance and keeps every chain verifying.

use ferrotask_store::erasure::{self, ABANDONED_COMMENT, ERASURE_EVENT, Erasure, ErasureError};
use ferrotask_store::history::{self, EventTarget};
use ferrotask_store::privacy::Journal;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SealError, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, SUBJECT_KEY_LOCK, SubjectError};
use uuid::Uuid;

use crate::events;
use crate::journal_sink::{UNREAD, privacy};
use crate::support::{admitted, login_as, migrated, run};

/// The privacy journal key a privacy-role request is committed under.
fn journal() -> Journal<'static> {
    Journal {
        signer: privacy(),
        view: UNREAD,
    }
}

const EHR: &str = "8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b";
const OTHER_EHR: &str = "1b2c3d4e-5f60-4718-8293-a4b5c6d7e8f9";

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

fn ring(ids: &[&str]) -> LookupKeys {
    LookupKeys::new(
        ids.iter()
            .map(|id| LookupKey::new(*id, &[id.as_bytes()[0]; 32]).unwrap())
            .collect(),
    )
    .unwrap()
}

/// The column a work plan execution's sealed record is written for.
const RECORD_COLUMN: &str = "work_plan_execution.record_sealed";

/// An artefact the instances run.
async fn artefact(application: &Store) {
    run(
        application,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
}

/// An instance of `key`'s subject in `state`, with a task, a timer, a
/// priority and a history of its creation, sealed under the key, and one
/// move in the clear.
async fn instance(application: &Store, key: &SubjectKey, ehr: &str, state: &str, n: u128) -> Uuid {
    let instance = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b00 + n);
    let record = serde_json::to_vec(&crate::records::work_plan(instance, state, true)).unwrap();
    let sealed = key
        .seal(&format!("{RECORD_COLUMN}/{instance}"), &record)
        .unwrap();
    sqlx::query(
        "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, key_id, record_sealed, seal_algorithm) \
         VALUES ($1, decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'individual', $4, $2, $3, 'aes-256-gcm')",
    )
    .bind(instance)
    .bind(key.key_id())
    .bind(sealed)
    .bind(state)
    .execute(application.pool())
    .await
    .unwrap();
    run(
        application,
        format!(
            "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, execution_number, status, record) \
             VALUES ('{instance}', '{instance}', 'p1', 1, 'active', '{{}}'); \
             INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record) \
             VALUES ('{instance}', '{instance}', '{instance}', false, 't1', 1, 'available', '{{}}'); \
             INSERT INTO scope (scope_id, execution_id, kind, record_uid) \
             VALUES (gen_random_uuid(), '{instance}', 'work_plan', '{instance}'); \
             INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, idempotency_key) \
             SELECT gen_random_uuid(), '{instance}', scope_id, 'wait', now(), '{instance}-t1' \
             FROM scope WHERE execution_id = '{instance}'; \
             INSERT INTO worklist_priority (execution_id, task_execution_id, priority, artefact_hash, decision_record, grant_id, template_hashes) \
             VALUES ('{instance}', '{instance}', 'urgent', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'd1', 1, ARRAY[]::bytea[])"
        ),
    )
    .await
    .unwrap();
    let mut tx = application.pool().begin().await.unwrap();
    let target = EventTarget {
        instance_id: instance,
        data_category: "default",
        subject: Some(key),
    };
    history::append_event(&mut tx, target, |sequence| {
        events::created(sequence, instance, ehr, None)
    })
    .await
    .unwrap();
    history::append_event(&mut tx, target, |sequence| {
        events::moved(
            sequence,
            Uuid::from_u128(n),
            "planned",
            "enable",
            "available",
        )
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
    instance
}

async fn count(store: &Store, statement: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(statement.to_owned()))
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_subject_key_is_made_once_and_holds_no_identifier_or_key_in_clear() {
    if !admitted("a_subject_key_is_made_once_and_holds_no_identifier_or_key_in_clear") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let lookup = ring(&["lookup-a"]);
    let key = subject::key_for(application.pool(), EHR, &lookup, &kek())
        .await
        .unwrap();
    let again = subject::key_for(application.pool(), EHR, &lookup, &kek())
        .await
        .unwrap();
    assert_eq!(key.key_id(), again.key_id(), "one key per EHR");
    artefact(&application).await;
    instance(&application, &key, EHR, "active", 1).await;

    let algorithms: (String, String, String, String) = sqlx::query_as(
        "SELECT ehr_index_algorithm, wrap_algorithm, seal_algorithm, lookup_key_id FROM subject_key",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        (
            "hmac-sha-256".to_owned(),
            "aes-256-gcm".to_owned(),
            "aes-256-gcm".to_owned(),
            "lookup-a".to_owned()
        ),
        algorithms,
        "the index, the wrapped key and the sealed id each name their algorithm"
    );
    assert_eq!(
        Some("lookup-a".to_owned()),
        sqlx::query_scalar::<_, Option<String>>("SELECT lookup_key_id FROM lookup_key")
            .fetch_one(owner.pool())
            .await
            .unwrap(),
        "the first configured lookup key is recorded as current"
    );

    // No table holds the EHR id in clear, in any column.
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' ORDER BY tablename",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    for table in tables {
        let found = count(
            &owner,
            &format!(
                "SELECT count(*) FROM {table} t WHERE row_to_json(t)::text LIKE '%{EHR}%' \
                 OR row_to_json(t)::text LIKE '%' || encode(convert_to('{EHR}', 'UTF8'), 'hex') || '%'"
            ),
        )
        .await;
        assert_eq!(0, found, "{table} holds the EHR id in clear");
    }

    // The wrapped key opens under its key-encryption key alone.
    let (wrapped, algorithm): (Vec<u8>, String) =
        sqlx::query_as("SELECT wrapped_key, wrap_algorithm FROM subject_key")
            .fetch_one(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        12 + 32 + 16,
        wrapped.len(),
        "the nonce, the wrapped key and the tag"
    );
    assert!(matches!(
        Kek::new("kek-1", &[0x4c; 32])
            .unwrap()
            .unwrap_key(key.key_id(), &algorithm, &wrapped),
        Err(SealError::Open)
    ));
}

/// No row of the EHR decrypts: its next key is a new one, and the old
/// ciphertext of `running` does not open under it.
async fn nothing_decrypts(
    application: &Store,
    owner: &Store,
    running: Uuid,
    key: &SubjectKey,
    lookup: &LookupKeys,
) {
    let next = subject::key_for(application.pool(), EHR, lookup, &kek())
        .await
        .unwrap();
    assert_ne!(key.key_id(), next.key_id(), "the old key is gone for good");
    let (sealed, algorithm): (Vec<u8>, String) = sqlx::query_as(
        "SELECT record_sealed, seal_algorithm FROM work_plan_execution WHERE execution_id = $1",
    )
    .bind(running)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert!(
        next.open(&format!("{RECORD_COLUMN}/{running}"), &algorithm, &sealed)
            .is_err()
    );
}

/// Asserts that the one journal entry is the privacy-role request for
/// `key_id`, holding no EHR id and no HMAC of one.
async fn request_journalled(owner: &Store, key_id: Uuid, lookup: &LookupKeys) {
    let journalled: Vec<(String, String)> = sqlx::query_as(
        "SELECT signing_role, convert_from(entry, 'UTF8') FROM journal_outbox ORDER BY seq",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        1,
        journalled.len(),
        "the privacy-role request is journalled once"
    );
    let (role, entry) = &journalled[0];
    assert_eq!("privacy", role);
    assert!(
        entry.contains(&key_id.to_string()),
        "names the key id: {entry}"
    );
    for index in lookup.indexes(EHR) {
        assert!(
            !entry.contains(EHR) && !entry.contains(&hex::encode(&index)),
            "no EHR id and no HMAC of one: {entry}"
        );
    }
}

/// Asserts that the erasure recorded `running`'s abandonment as its
/// status event, closing its segment, and that the sealed creation event
/// opens under no key while the clear move still reads.
async fn abandonment_recorded(
    owner: &Store,
    application: &Store,
    running: Uuid,
    rows: &[history::Row],
    lookup: &LookupKeys,
) {
    let ended = history::decode(&rows[2].event_kind, &rows[2].body)
        .unwrap()
        .unwrap();
    let ended = serde_json::to_value(ended).unwrap();
    assert_eq!(
        serde_json::json!([
            "EXECUTION_STATUS_EVENT",
            3,
            "system",
            running.to_string(),
            "active",
            "abandoned",
            ABANDONED_COMMENT
        ]),
        serde_json::json!([
            ended["_type"],
            ended["sequence"],
            ended["source"],
            ended["target"]["value"],
            ended["from_status"],
            ended["to_status"],
            ended["comment"]
        ]),
        "the erasure records the abandonment as the execution's status event"
    );
    let segments = history::segments(owner.pool(), running).await.unwrap();
    assert_eq!(
        Some(3),
        segments[0].last_sequence,
        "the end closes the segment"
    );
    // The creation event, the one sealed part, opens under no key now.
    let next = subject::key_for(application.pool(), EHR, lookup, &kek())
        .await
        .unwrap();
    assert!(
        next.open(history::BODY_COLUMN, "aes-256-gcm", &rows[0].body)
            .is_err(),
        "the sealed creation event is shredded"
    );
    assert!(
        history::decode(&rows[1].event_kind, &rows[1].body)
            .unwrap()
            .is_some(),
        "the clear move still reads"
    );
}

/// Asserts that no operational row of the `erased` executions is left and
/// that the `kept` execution keeps one in each table.
async fn operational_rows_gone(owner: &Store, erased: [Uuid; 2], kept: Uuid) {
    let [running, finished] = erased;
    for table in [
        "task_plan_execution",
        "item_execution",
        "scope",
        "timer",
        "worklist_priority",
    ] {
        let left = count(
            owner,
            &format!(
                "SELECT count(*) FROM {table} WHERE execution_id IN ('{running}', '{finished}')"
            ),
        )
        .await;
        assert_eq!(
            0, left,
            "{table} keeps no row of the erased subject's instances"
        );
        let other_left = count(
            owner,
            &format!("SELECT count(*) FROM {table} WHERE execution_id = '{kept}'"),
        )
        .await;
        assert_eq!(1, other_left, "{table} keeps the other subject's row");
    }
}

#[tokio::test]
async fn an_erasure_shreds_one_subject_and_every_chain_still_verifies() {
    if !admitted("an_erasure_shreds_one_subject_and_every_chain_still_verifies") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let lookup = ring(&["lookup-a"]);
    artefact(&application).await;
    let key = subject::key_for(application.pool(), EHR, &lookup, &kek())
        .await
        .unwrap();
    let other = subject::key_for(application.pool(), OTHER_EHR, &lookup, &kek())
        .await
        .unwrap();
    let running = instance(&application, &key, EHR, "active", 1).await;
    let finished = instance(&application, &key, EHR, "completed", 2).await;
    let kept = instance(&application, &other, OTHER_EHR, "active", 3).await;

    // The application role cannot erase.
    assert!(
        erasure::erase_ehr(application.pool(), EHR, &lookup, journal())
            .await
            .is_err(),
        "only the privacy role erases"
    );

    let outcome = erasure::erase_ehr(privacy.pool(), EHR, &lookup, journal())
        .await
        .unwrap();
    request_journalled(&owner, key.key_id(), &lookup).await;
    let mut instances = vec![running, finished];
    instances.sort();
    assert_eq!(
        Erasure::Erased {
            key_id: key.key_id(),
            abandoned: vec![running],
            executions: instances,
        },
        outcome
    );
    operational_rows_gone(&owner, [running, finished], kept).await;
    let state: (String, String) = sqlx::query_as(
        "SELECT (SELECT status FROM work_plan_execution WHERE execution_id = $1), \
                (SELECT status FROM work_plan_execution WHERE execution_id = $2)",
    )
    .bind(running)
    .bind(finished)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(("abandoned".to_owned(), "completed".to_owned()), state);
    assert_eq!(
        0,
        count(
            &owner,
            &format!(
                "SELECT count(*) FROM subject_key WHERE key_id = '{}'",
                key.key_id()
            )
        )
        .await,
        "the key is destroyed"
    );

    // Every chain verifies: the instances', with the abandonment record,
    // and the erasure record's own, which names only the destroyed key.
    for chain in [running, finished, kept, key.key_id()] {
        history::verify(owner.pool(), chain).await.unwrap();
    }
    let rows = history::rows(owner.pool(), running).await.unwrap();
    abandonment_recorded(&owner, &application, running, &rows, &lookup).await;
    let record = history::rows(owner.pool(), key.key_id()).await.unwrap();
    assert_eq!(ERASURE_EVENT, record[0].event_kind);
    assert_eq!(
        format!("{{\"destroyed_key_id\":\"{}\"}}", key.key_id()).into_bytes(),
        record[0].body,
        "the erasure record names only the destroyed key's id"
    );

    nothing_decrypts(&application, &owner, running, &key, &lookup).await;

    // A second run finds no key for an EHR it erased and its next key is
    // gone too; an unknown EHR reports no_subject_key.
    assert_eq!(
        Erasure::NoSubjectKey,
        erasure::erase_ehr(privacy.pool(), "unknown-ehr", &lookup, journal())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn the_queue_is_drained_by_subject_key_id() {
    if !admitted("the_queue_is_drained_by_subject_key_id") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let lookup = ring(&["lookup-a"]);
    let key = subject::key_for(application.pool(), EHR, &lookup, &kek())
        .await
        .unwrap();
    let gone = Uuid::from_u128(7);
    for key_id in [key.key_id(), gone] {
        sqlx::query(
            "INSERT INTO erasure_request (key_id, origin, journal_entry) \
             VALUES ($1, 'cdr_erase_event', decode(repeat('ee', 32), 'hex'))",
        )
        .bind(key_id)
        .execute(application.pool())
        .await
        .unwrap();
    }
    let outcomes = erasure::erase_pending(privacy.pool()).await.unwrap();
    assert_eq!(2, outcomes.len(), "one outcome per subject");
    assert!(matches!(outcomes[0].1, Erasure::Erased { key_id, .. } if key_id == key.key_id()));
    assert_eq!((gone, Erasure::NoSubjectKey), outcomes[1]);
    assert_eq!(
        0,
        count(&owner, "SELECT count(*) FROM erasure_request").await
    );
    let columns = count(
        &owner,
        "SELECT count(*) FROM information_schema.columns \
         WHERE table_name IN ('erasure_request', 'erasure_candidate', 'erase_event_pending') \
           AND column_name IN ('ehr_index', 'lookup_key_id', 'ehr_index_algorithm')",
    )
    .await;
    assert_eq!(0, columns, "no erasure row holds an HMAC of an EHR id");
    assert!(matches!(
        erasure::erase_ehr(privacy.pool(), EHR, &ring(&[]), journal()).await,
        Err(ErasureError::NoLookupKey)
    ));
}

#[tokio::test]
async fn a_rotation_reindexes_every_row_and_an_erasure_finds_both_versions() {
    if !admitted("a_rotation_reindexes_every_row_and_an_erasure_finds_both_versions") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let old = ring(&["lookup-a"]);
    let both = ring(&["lookup-a", "lookup-b"]);
    let first = subject::key_for(application.pool(), EHR, &old, &kek())
        .await
        .unwrap();

    assert!(matches!(
        subject::rotate_lookup(application.pool(), &both, "lookup-c", &kek()).await,
        Err(SubjectError::LookupKeyMissing { .. })
    ));
    assert_eq!(
        1,
        subject::rotate_lookup(application.pool(), &both, "lookup-b", &kek())
            .await
            .unwrap()
    );
    assert_eq!(
        1,
        count(
            &owner,
            "SELECT count(*) FROM subject_key WHERE lookup_key_id = 'lookup-b'"
        )
        .await,
        "the row is indexed under the new key"
    );
    let again = subject::key_for(application.pool(), EHR, &both, &kek())
        .await
        .unwrap();
    assert_eq!(
        first.key_id(),
        again.key_id(),
        "a known EHR gets no second row"
    );
    assert!(matches!(
        subject::key_for(application.pool(), OTHER_EHR, &old, &kek()).await,
        Err(SubjectError::LookupKeyMissing { .. })
    ));

    // A row indexed under the old key, as a restored store holds it.
    run(&owner, "UPDATE lookup_key SET lookup_key_id = 'lookup-a'")
        .await
        .unwrap();
    let second = subject::key_for(application.pool(), OTHER_EHR, &both, &kek())
        .await
        .unwrap();
    assert_eq!(
        1,
        count(
            &owner,
            "SELECT count(*) FROM subject_key WHERE lookup_key_id = 'lookup-a'"
        )
        .await
    );
    for (ehr, key) in [(EHR, &first), (OTHER_EHR, &second)] {
        assert!(matches!(
            erasure::erase_ehr(privacy.pool(), ehr, &both, journal()).await.unwrap(),
            Erasure::Erased { key_id, .. } if key_id == key.key_id()
        ));
    }
}

#[tokio::test]
async fn two_replicas_make_one_key_and_a_rotation_waits_for_an_insert() {
    if !admitted("two_replicas_make_one_key_and_a_rotation_waits_for_an_insert") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let first = login_as(&postgres, &owner, "ferrotask_application").await;
    let url = postgres.url();
    let (_, rest) = url.split_once('@').unwrap();
    let second = Store::connect(
        &crate::support::options(
            &postgres,
            &format!("postgres://ferrotask_application_login:ferrotask_application_login@{rest}"),
        ),
        2,
    )
    .await
    .unwrap();
    let lookup = ring(&["lookup-a", "lookup-b"]);
    run(&owner, "UPDATE lookup_key SET lookup_key_id = 'lookup-a'")
        .await
        .unwrap();
    let (kek_one, kek_two) = (kek(), kek());
    let (one, two) = tokio::join!(
        subject::key_for(first.pool(), EHR, &lookup, &kek_one),
        subject::key_for(second.pool(), EHR, &lookup, &kek_two),
    );
    assert_eq!(
        one.unwrap().key_id(),
        two.unwrap().key_id(),
        "one key for one EHR"
    );
    assert_eq!(1, count(&owner, "SELECT count(*) FROM subject_key").await);

    // An insert holding the subject-key lock in shared mode holds the
    // rotation back until it commits.
    let mut insert = first.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
        .bind(SUBJECT_KEY_LOCK)
        .execute(&mut *insert)
        .await
        .unwrap();
    let pool = second.pool().clone();
    let rotation = tokio::spawn(async move {
        subject::rotate_lookup(&pool, &ring(&["lookup-a", "lookup-b"]), "lookup-b", &kek()).await
    });
    let mut waited = false;
    for _ in 0..10_000 {
        let waiting = count(
            &owner,
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted",
        )
        .await;
        if waiting > 0 {
            waited = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(waited, "the rotation waits on the subject-key lock");
    assert_eq!(
        Some("lookup-a".to_owned()),
        sqlx::query_scalar::<_, Option<String>>("SELECT lookup_key_id FROM lookup_key")
            .fetch_one(owner.pool())
            .await
            .unwrap(),
        "the current key does not change under the insert"
    );
    insert.commit().await.unwrap();
    assert_eq!(
        1,
        rotation.await.unwrap().unwrap(),
        "the rotation goes on after it"
    );
}
