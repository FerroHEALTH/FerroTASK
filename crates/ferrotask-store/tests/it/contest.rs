// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Contests of an A2b output under GDPR Art 22(3) through the store
//! (`docs/architecture.md` sections 8.5 and 10.2): the statement joins the decision record sealed under the
//! EHR's key and leaves with the key, each contest waits on the reviewing
//! role's worklist until its outcome is recorded, and contests and outcomes
//! survive a restore through the journal replay. Each case says it skipped
//! and returns at once without `FERROTASK_E2E=1`.

use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::contest::{
    self, CONTEST_EVENT, ContestError, Contested, Contesting, OUTCOME_EVENT, Outcome, Output,
    Reviewing,
};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::erasure;
use ferrotask_store::history::{self};
use ferrotask_store::journal::publish::publish;
use ferrotask_store::journal::replay::{Replayed, replay};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::privacy::Journal;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use uuid::Uuid;

use crate::journal_sink::{POLICY, UNREAD, application, highest, keyring, privacy, sink};
use crate::records::EHR;
use crate::support::{Served, admitted, application_store, login_as, migrated, run};

/// The decision record whose `score` the cases contest.
const DECISION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d701);

const STATEMENT: &str = "I was not told a score would be recorded without a clinician";

fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// A migrated store's application role with the subject key of [`EHR`].
async fn keyed() -> (Store, SubjectKey, impl Sized) {
    let (postgres, owner, store) = application_store().await;
    let key = subject::key_for(store.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    (store, key, (postgres, owner))
}

/// Writes the decision record `uid` sealed under `key`.
async fn record(store: &Store, key: &SubjectKey, uid: Uuid) {
    let mut tx = store.pool().begin().await.unwrap();
    decision::write(
        &mut tx,
        key,
        &NewRecord {
            uid,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{\"evaluation\": \"synthetic\"}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn contest_of(
    store: &Store,
    uid: Uuid,
    output: Output,
    statement: &str,
) -> Result<Contested, ContestError> {
    let mut tx = store.pool().begin().await.unwrap();
    let contested = contest::contest(
        &mut tx,
        &kek(),
        application(),
        UNREAD,
        &Contesting {
            decision_record: uid,
            output,
            statement,
            by: "privacy-officer-a",
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(contested)
}

async fn review_of(store: &Store, id: Uuid, outcome: &Outcome) -> Result<i64, ContestError> {
    let mut tx = store.pool().begin().await.unwrap();
    let appended = contest::review(
        &mut tx,
        &kek(),
        application(),
        UNREAD,
        &Reviewing {
            contest: id,
            outcome,
            reviewer: "reviewer-a",
            reason: "the score was computed on stale inputs",
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(appended.seq)
}

async fn open(store: &Store) -> Vec<(Uuid, Output)> {
    let mut conn = store.pool().acquire().await.unwrap();
    contest::open_contests(&mut conn)
        .await
        .unwrap()
        .into_iter()
        .map(|open| (open.contest, open.output))
        .collect()
}

async fn statement(store: &Store, id: Uuid) -> Option<String> {
    let mut conn = store.pool().acquire().await.unwrap();
    contest::statement(&mut conn, &kek(), id)
        .await
        .unwrap()
        .map(|opened| opened.as_str().to_owned())
}

/// The event kinds on the chain of the decision record `uid`.
async fn chain(store: &Store, uid: Uuid) -> Vec<String> {
    history::rows(store.pool(), uid)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.event_kind)
        .collect()
}

/// Asserts that each journal entry of a contest or outcome carries its
/// statement or reason only as the ciphertext the decision record's chain
/// holds.
async fn sealed_in_journal(store: &Store) {
    let sealed: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT body FROM history WHERE instance_id = $1 AND event_kind <> 'decision_record' \
         ORDER BY seq",
    )
    .bind(DECISION)
    .fetch_all(store.pool())
    .await
    .unwrap();
    let entries: Vec<Vec<u8>> = sqlx::query_scalar("SELECT entry FROM journal_outbox ORDER BY seq")
        .fetch_all(store.pool())
        .await
        .unwrap();
    for body in &sealed {
        let carried = hex::encode(body);
        assert_eq!(
            1,
            entries
                .iter()
                .filter(|entry| String::from_utf8_lossy(entry).contains(&carried))
                .count(),
            "each entry carries the statement or reason only as the ciphertext the chain holds"
        );
    }
    assert!(
        entries.iter().all(
            |entry| !String::from_utf8_lossy(entry).contains("stale inputs")
                && !String::from_utf8_lossy(entry).contains(STATEMENT)
        ),
        "no entry carries the statement or the reason in the clear"
    );
}

#[tokio::test]
async fn a_contested_score_waits_on_the_reviewing_role_s_worklist_until_its_outcome() {
    if !admitted("a_contested_score_waits_on_the_reviewing_role_s_worklist_until_its_outcome") {
        return;
    }
    let (store, key, _containers) = keyed().await;
    record(&store, &key, DECISION).await;
    let contested = contest_of(&store, DECISION, Output::Score, STATEMENT)
        .await
        .unwrap();
    assert_eq!(
        vec!["decision_record".to_owned(), CONTEST_EVENT.to_owned()],
        chain(&store, DECISION).await,
        "the statement joins the decision record"
    );
    assert_eq!(
        Some(STATEMENT.to_owned()),
        statement(&store, contested.contest).await
    );
    assert_eq!(
        vec![(contested.contest, Output::Score)],
        open(&store).await,
        "the contest waits on the reviewing role's worklist"
    );
    review_of(&store, contested.contest, &Outcome::Upheld)
        .await
        .unwrap();
    assert_eq!(Vec::<(Uuid, Output)>::new(), open(&store).await);
    assert_eq!(
        vec![
            "decision_record".to_owned(),
            CONTEST_EVENT.to_owned(),
            OUTCOME_EVENT.to_owned()
        ],
        chain(&store, DECISION).await,
        "the reviewer's reason joins the decision record"
    );
    sealed_in_journal(&store).await;
}

#[tokio::test]
async fn a_contest_is_refused_for_what_it_cannot_contest_and_an_outcome_is_given_once() {
    if !admitted("a_contest_is_refused_for_what_it_cannot_contest_and_an_outcome_is_given_once") {
        return;
    }
    let (store, key, _containers) = keyed().await;
    assert!(matches!(
        contest_of(&store, DECISION, Output::Score, STATEMENT).await,
        Err(ContestError::UnknownDecision)
    ));
    record(&store, &key, DECISION).await;
    let contested_score = contest_of(&store, DECISION, Output::Score, STATEMENT)
        .await
        .unwrap();
    assert!(matches!(
        contest_of(&store, DECISION, Output::Score, STATEMENT).await,
        Err(ContestError::Contested)
    ));
    assert!(matches!(
        review_of(&store, Uuid::from_u128(9), &Outcome::Upheld).await,
        Err(ContestError::UnknownContest)
    ));
    review_of(
        &store,
        contested_score.contest,
        &Outcome::Superseded("8849182c-82ad-4088-a07f-48ead4180515::ehr.example::1".to_owned()),
    )
    .await
    .unwrap();
    assert!(matches!(
        review_of(&store, contested_score.contest, &Outcome::Upheld).await,
        Err(ContestError::Reviewed)
    ));
    let recorded: (String, Option<String>, String) = sqlx::query_as(
        "SELECT outcome, superseding_entry, reviewer FROM contest_outcome WHERE contest_id = $1",
    )
    .bind(contested_score.contest)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        (
            "superseded".to_owned(),
            Some("8849182c-82ad-4088-a07f-48ead4180515::ehr.example::1".to_owned()),
            "reviewer-a".to_owned()
        ),
        recorded,
        "the outcome names the superseding entry and the reviewer"
    );
}

#[tokio::test]
async fn an_erasure_shreds_the_statement_with_the_key() {
    if !admitted("an_erasure_shreds_the_statement_with_the_key") {
        return;
    }
    let (postgres, owner, store) = application_store().await;
    let privacy_role = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let key = subject::key_for(store.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    record(&store, &key, DECISION).await;
    let contested = contest_of(&store, DECISION, Output::Score, STATEMENT)
        .await
        .unwrap();
    assert_eq!(
        Some(STATEMENT.to_owned()),
        statement(&store, contested.contest).await
    );
    erasure::erase_ehr(
        privacy_role.pool(),
        EHR,
        &lookup(),
        Journal {
            signer: privacy(),
            view: UNREAD,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        None,
        statement(&store, contested.contest).await,
        "the statement leaves with the key"
    );
    assert!(matches!(
        review_of(&store, contested.contest, &Outcome::Upheld).await,
        Err(ContestError::Erased)
    ));
}

/// A store holding the subject key `row` copied from another store and the
/// decision record [`DECISION`] under it: the state a restore brings back
/// from before the window.
async fn restored_state(store: &Store, row: &str) -> SubjectKey {
    run(
        store,
        format!(
            "INSERT INTO subject_key SELECT * FROM json_populate_record(NULL::subject_key, '{row}')"
        ),
    )
    .await
    .unwrap();
    let key = subject::key_for(store.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    record(store, &key, DECISION).await;
    key
}

#[tokio::test]
async fn contests_and_outcomes_survive_a_restore_through_the_journal_replay() {
    if !admitted("contests_and_outcomes_survive_a_restore_through_the_journal_replay") {
        return;
    }
    let (_directory, sink) = sink();
    let (store, key, _containers) = keyed().await;
    record(&store, &key, DECISION).await;
    let contested = contest_of(&store, DECISION, Output::Score, STATEMENT)
        .await
        .unwrap();
    review_of(&store, contested.contest, &Outcome::Upheld)
        .await
        .unwrap();
    assert_eq!(
        ferrotask_store::journal::publish::Outcome::Clean,
        publish(store.pool(), &sink, POLICY).await.unwrap().outcome
    );
    let row: String = sqlx::query_scalar("SELECT row_to_json(k)::text FROM subject_key k")
        .fetch_one(store.pool())
        .await
        .unwrap();

    let (postgres, owner) = migrated().await;
    let same = login_as(&postgres, &owner, "ferrotask_application").await;
    let restored_key = restored_state(&same, &row.replace('\'', "''")).await;
    assert_eq!(key.key_id(), restored_key.key_id());
    enter_safe_mode(same.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let report = replay(same.pool(), &sink, &keyring(), &Served::default())
        .await
        .unwrap();
    assert_eq!(
        vec![Replayed::Applied, Replayed::Applied],
        report
            .entries
            .iter()
            .map(|(_, replayed)| *replayed)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec![
            "decision_record".to_owned(),
            CONTEST_EVENT.to_owned(),
            OUTCOME_EVENT.to_owned()
        ],
        chain(&same, DECISION).await
    );
    assert_eq!(
        Some(STATEMENT.to_owned()),
        statement(&same, contested.contest).await
    );
    assert_eq!(
        Vec::<(Uuid, Output)>::new(),
        open(&same).await,
        "the outcome holds again"
    );
}
