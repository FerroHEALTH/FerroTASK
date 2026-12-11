// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision records in the history (`docs/architecture.md` sections 8.4 and
//! 8.5): one sealed row in a chain of its own, opened only under the
//! subject's key.

use ferrotask_store::decision::{DecisionError, NewRecord, read, write};
use ferrotask_store::history::BODY_COLUMN;
use ferrotask_store::history::{self, ArtefactKind, DECISION_RECORD};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use uuid::Uuid;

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
            artefact_kind: ArtefactKind::Gdl2,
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
    let subject = SubjectKey::generate().unwrap();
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
    let subject = SubjectKey::generate().unwrap();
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
            read(application.pool(), &SubjectKey::generate().unwrap(), uid).await,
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
