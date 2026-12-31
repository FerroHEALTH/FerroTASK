// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision records in the history (`docs/architecture.md` sections 8.4 and
//! 8.5): one sealed row in a chain of its own, opened only under the
//! subject's key.

use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::decision::{DecisionError, NewRecord, open, read, write};
use ferrotask_store::erasure;
use ferrotask_store::history::BODY_COLUMN;
use ferrotask_store::history::{self, DECISION_RECORD};
use ferrotask_store::privacy::Journal;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use uuid::Uuid;

use crate::journal_sink::{UNREAD, privacy};
use crate::support::{admitted, login_as, migrated};

const RECORD: &[u8] =
    br#"{"inputs":[{"ehr_id":"7d44b88c-4199-4bad-97dc-d78268e01398","path":"/data"}]}"#;

async fn write_one(store: &Store, subject: &SubjectKey, uid: Uuid) -> Result<(), DecisionError> {
    let mut tx = store.pool().begin().await.unwrap();
    write(
        &mut tx,
        subject,
        &NewRecord {
            uid,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: RECORD,
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(())
}

#[tokio::test]
async fn a_decision_record_is_one_sealed_row_in_its_own_chain() {
    if !admitted("a_decision_record_is_one_sealed_row_in_its_own_chain") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let subject = crate::support::subject_key(&application).await;
    let uid = Uuid::from_u128(0x0de0);
    write_one(&application, &subject, uid).await.unwrap();

    let rows = history::rows(application.pool(), uid).await.unwrap();
    assert_eq!(1, rows.len(), "one row");
    let row = &rows[0];
    assert_eq!(DECISION_RECORD, row.event_kind);
    assert_eq!(
        Some(subject.key_id()),
        row.key_id,
        "sealed under the subject's key"
    );
    assert!(
        !row.body
            .windows(36)
            .any(|window| window == b"7d44b88c-4199-4bad-97dc-d78268e01398"),
        "the EHR id is never stored in the clear"
    );
    assert!(
        history::verify(application.pool(), uid)
            .await
            .unwrap()
            .is_some(),
        "the record's chain verifies"
    );
    assert_eq!(
        RECORD,
        read(application.pool(), &subject, uid)
            .await
            .unwrap()
            .as_slice(),
        "the subject's key opens the record"
    );
    assert_eq!("history.body", BODY_COLUMN);
}

#[tokio::test]
async fn a_record_id_is_written_once_and_read_only_under_its_key() {
    if !admitted("a_record_id_is_written_once_and_read_only_under_its_key") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let subject = crate::support::subject_key(&application).await;
    let uid = Uuid::from_u128(0x0de1);
    write_one(&application, &subject, uid).await.unwrap();
    assert!(
        matches!(
            write_one(&application, &subject, uid).await,
            Err(DecisionError::Taken)
        ),
        "a second record under one id is refused"
    );
    assert_eq!(
        1,
        history::rows(application.pool(), uid).await.unwrap().len(),
        "the refused write left nothing"
    );
    assert!(
        matches!(
            read(
                application.pool(),
                &crate::support::subject_key(&application).await,
                uid
            )
            .await,
            Err(DecisionError::OtherKey)
        ),
        "another subject's key does not read it"
    );
    assert!(
        matches!(
            read(application.pool(), &subject, Uuid::from_u128(0x0de2)).await,
            Err(DecisionError::Unknown)
        ),
        "an unknown id is refused"
    );
}

// NOTE: CDS 3.0.0 draft master10, The evaluation service: a result is read back by its
// uid alone, and an erasure shreds it with the subject's key.
#[tokio::test]
async fn a_record_opens_by_its_uid_under_its_own_key_until_the_subject_is_erased() {
    if !admitted("a_record_opens_by_its_uid_under_its_own_key_until_the_subject_is_erased") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy_role = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap();
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let ehr = "7d44b88c-4199-4bad-97dc-d78268e01398";
    let subject = subject::key_for(application.pool(), ehr, &lookup, &kek)
        .await
        .unwrap();
    let uid = Uuid::from_u128(0x0de3);
    write_one(&application, &subject, uid).await.unwrap();
    assert_eq!(
        Some(RECORD),
        open(application.pool(), uid, &kek)
            .await
            .unwrap()
            .as_deref()
            .map(Vec::as_slice),
        "the record opens under the key it names"
    );
    assert!(
        open(application.pool(), Uuid::from_u128(0x0de4), &kek)
            .await
            .unwrap()
            .is_none(),
        "no record is stored under an unknown uid"
    );
    erasure::erase_ehr(
        privacy_role.pool(),
        ehr,
        &lookup,
        Journal {
            signer: privacy(),
            view: UNREAD,
        },
    )
    .await
    .unwrap();
    assert!(
        open(application.pool(), uid, &kek).await.unwrap().is_none(),
        "an erased subject's record no longer opens"
    );
}
