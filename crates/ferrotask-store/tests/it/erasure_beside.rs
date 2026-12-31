// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An erasure beside a writer that holds the subject's key
//! (`docs/architecture.md` section 8.5, "Writers and the erasure"): the
//! erasure waits for what the writer has open and takes it along, and
//! nothing is written under the key once it is destroyed.

use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::commit::{self, NewPoint, Owner};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::erasure::{self, Erasure, ErasureError};
use ferrotask_store::privacy::Journal;
use ferrotask_store::reevaluation;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::journal_sink::{UNREAD, application, privacy};
use crate::support::{admitted, login_as, migrated, run};

const EHR: &str = "3c1d5e7f-2a4b-4c6d-8e0f-91a2b3c4d5e6";
/// The content hash of `{}`.
const ARTEFACT: [u8; 32] = [
    0x44, 0x13, 0x6f, 0xa3, 0x55, 0xb3, 0x67, 0x8a, 0x11, 0x46, 0xad, 0x16, 0xf7, 0xe8, 0x64, 0x9e,
    0x94, 0xfb, 0x4f, 0xc2, 0x1f, 0xe7, 0x7e, 0x83, 0x10, 0xc0, 0x60, 0xf6, 0x1c, 0xaa, 0xff, 0x8a,
];

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// The roles of a case and its one subject's key.
struct Case {
    _postgres: ferrotask_testkit::containers::Postgres,
    owner: Store,
    application: Store,
    privacy: Store,
    key: SubjectKey,
}

async fn case() -> Case {
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    run(
        &application,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{}', 'hex'), 'cds', 'module', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex::encode(ARTEFACT)
        ),
    )
    .await
    .unwrap();
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let key = subject::key_for(application.pool(), EHR, &lookup(), &kek)
        .await
        .unwrap();
    Case {
        _postgres: postgres,
        owner,
        application,
        privacy,
        key,
    }
}

/// Keeps a decision record and its commit point under `key` inside `tx`, as
/// a re-evaluation does.
async fn keep(tx: &mut PgConnection, key: &SubjectKey) -> Result<Uuid, commit::CommitPointError> {
    let uid = Uuid::now_v7();
    decision::write(
        tx,
        key,
        &NewRecord {
            uid,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{}",
        },
    )
    .await
    .unwrap();
    commit::record(
        tx,
        key,
        &NewPoint {
            owner: Owner::Decision {
                uid,
                act: b"{}",
                caused_at: None,
            },
            artefact_hash: &ARTEFACT,
            key: &format!("{uid}::/outputs/score::0"),
            template_id: "ferrotask.score.v1",
            ehr_id: EHR,
            composition: b"{}",
            description: None,
        },
    )
    .await
}

impl Case {
    fn erasing(&self) -> tokio::task::JoinHandle<Result<Erasure, ErasureError>> {
        let pool = self.privacy.pool().clone();
        tokio::spawn(async move {
            let journal = Journal {
                signer: privacy(),
                view: UNREAD,
            };
            erasure::erase_ehr(&pool, EHR, &lookup(), journal).await
        })
    }

    /// Returns once `erasing` waits for a lock another transaction holds,
    /// or has ended.
    async fn waits_or_ended(
        &self,
        erasing: &tokio::task::JoinHandle<Result<Erasure, ErasureError>>,
    ) {
        for _ in 0..100_000 {
            if erasing.is_finished() || self.blocked().await > 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the erasure neither waits nor ends");
    }

    async fn blocked(&self) -> i64 {
        self.count(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE cardinality(pg_blocking_pids(pid)) > 0",
        )
        .await
    }

    async fn count(&self, statement: &'static str) -> i64 {
        sqlx::query_scalar(statement)
            .fetch_one(self.owner.pool())
            .await
            .unwrap()
    }

    /// Asserts that the subject is erased and no commit point is left.
    async fn nothing_left(&self) {
        assert_eq!(0, self.count("SELECT count(*) FROM subject_key").await);
        assert_eq!(
            0,
            self.count("SELECT count(*) FROM commit_point").await,
            "no point is left under a destroyed key"
        );
    }
}

#[tokio::test]
async fn a_point_written_beside_an_erasure_goes_with_it() {
    if !admitted("a_point_written_beside_an_erasure_goes_with_it") {
        return;
    }
    let case = case().await;
    let mut writer = case.application.pool().begin().await.unwrap();
    keep(&mut writer, &case.key).await.unwrap();
    let erasing = case.erasing();
    case.waits_or_ended(&erasing).await;
    writer.commit().await.unwrap();
    let erased = erasing.await.unwrap().unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
    case.nothing_left().await;
}

#[tokio::test]
async fn a_re_evaluation_under_way_keeps_its_result_and_the_erasure_after_it_takes_it() {
    if !admitted("a_re_evaluation_under_way_keeps_its_result_and_the_erasure_after_it_takes_it") {
        return;
    }
    let case = case().await;
    let mut marking = case.application.pool().begin().await.unwrap();
    reevaluation::mark(&mut marking, &[(case.key.key_id(), ARTEFACT.as_slice())])
        .await
        .unwrap();
    marking.commit().await.unwrap();

    // The drain holds the mark while it evaluates, and keeps the result in
    // a transaction of its own.
    let mut drain = case.application.pool().begin().await.unwrap();
    let marks = reevaluation::take(&mut drain, 16).await.unwrap();
    assert_eq!(1, marks.len());
    let erasing = case.erasing();
    case.waits_or_ended(&erasing).await;
    // The waiting erasure does not hold back the re-evaluation it waits for.
    let mut keeping = case.application.pool().begin().await.unwrap();
    keep(&mut keeping, &case.key).await.unwrap();
    keeping.commit().await.unwrap();
    reevaluation::done(&mut drain, marks[0].id).await.unwrap();
    drain.commit().await.unwrap();
    let erased = erasing.await.unwrap().unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
    case.nothing_left().await;
}

#[tokio::test]
async fn no_point_is_written_under_a_destroyed_key() {
    if !admitted("no_point_is_written_under_a_destroyed_key") {
        return;
    }
    let case = case().await;
    case.erasing().await.unwrap().unwrap();
    let mut late = case.application.pool().begin().await.unwrap();
    let refused = keep(&mut late, &case.key).await;
    assert!(
        matches!(
            refused,
            Err(commit::CommitPointError::KeyUnavailable(key)) if key == case.key.key_id()
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn no_execution_is_created_under_a_destroyed_key() {
    if !admitted("no_execution_is_created_under_a_destroyed_key") {
        return;
    }
    let case = case().await;
    case.erasing().await.unwrap().unwrap();
    let late = run(
        &case.application,
        format!(
            "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, key_id, \
             record_sealed, seal_algorithm, {columns}) \
             VALUES (gen_random_uuid(), decode('{artefact}', 'hex'), 'individual', 'active', '{key}', \
             decode(repeat('cc', 40), 'hex'), 'aes-256-gcm', {values})",
            deploy = crate::records::DEPLOY,
            columns = crate::records::DEPLOYED_COLUMNS,
            values = crate::records::DEPLOYED_VALUES,
            artefact = hex::encode(ARTEFACT),
            key = case.key.key_id(),
        ),
    )
    .await;
    assert!(late.is_err(), "the store refuses a record nothing can open");
    assert_eq!(
        0,
        case.count("SELECT count(*) FROM work_plan_execution").await
    );
}

#[tokio::test]
async fn a_halt_is_journalled_while_an_erasure_waits_for_a_re_evaluation() {
    if !admitted("a_halt_is_journalled_while_an_erasure_waits_for_a_re_evaluation") {
        return;
    }
    let case = case().await;
    let mut marking = case.application.pool().begin().await.unwrap();
    reevaluation::mark(&mut marking, &[(case.key.key_id(), ARTEFACT.as_slice())])
        .await
        .unwrap();
    marking.commit().await.unwrap();
    let mut drain = case.application.pool().begin().await.unwrap();
    assert_eq!(1, reevaluation::take(&mut drain, 16).await.unwrap().len());
    let erasing = case.erasing();
    case.waits_or_ended(&erasing).await;

    let entry = serde_json::value::RawValue::from_string(r#"{"type":"halt"}"#.to_owned()).unwrap();
    let mut halting = case.application.pool().begin().await.unwrap();
    let halted = ferrotask_store::journal::append(&mut halting, application(), &entry, UNREAD)
        .await
        .unwrap();
    halting.commit().await.unwrap();
    assert_eq!(
        1, halted.seq,
        "the halt is the first entry, before the erasure's"
    );

    drain.commit().await.unwrap();
    let erased = erasing.await.unwrap().unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
}

#[tokio::test]
async fn a_halt_is_journalled_while_an_erasure_waits_for_a_discard() {
    if !admitted("a_halt_is_journalled_while_an_erasure_waits_for_a_discard") {
        return;
    }
    let case = case().await;
    let mut keeping = case.application.pool().begin().await.unwrap();
    let point = keep(&mut keeping, &case.key).await.unwrap();
    keeping.commit().await.unwrap();
    // A discard holds its point's row while it asks the CDR.
    let mut discard = case.application.pool().begin().await.unwrap();
    sqlx::query("SELECT FROM commit_point WHERE commit_id = $1 FOR UPDATE")
        .bind(point)
        .execute(&mut *discard)
        .await
        .unwrap();
    let erasing = case.erasing();
    case.waits_or_ended(&erasing).await;
    assert!(!erasing.is_finished(), "the erasure waits for the discard");

    let entry = serde_json::value::RawValue::from_string(r#"{"type":"halt"}"#.to_owned()).unwrap();
    let mut halting = case.application.pool().begin().await.unwrap();
    // A journal the erasure held would never come free here, so the halt gives up instead of hanging.
    sqlx::query("SET LOCAL lock_timeout = '10s'")
        .execute(&mut *halting)
        .await
        .unwrap();
    let halted = ferrotask_store::journal::append(&mut halting, application(), &entry, UNREAD)
        .await
        .expect("the journal is free");
    halting.commit().await.unwrap();
    assert_eq!(1, halted.seq, "the halt comes before the erasure's request");

    discard.commit().await.unwrap();
    let erased = erasing.await.unwrap().unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
    case.nothing_left().await;
}
