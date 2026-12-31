// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An evaluation result a running execution holds: kept past its period
//! until the execution ends, and shredded with the execution it ends by an
//! erasure (docs/architecture.md section 8.4).

use ferrotask_engine::execution::{Act, Ending};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::decision::{self, DecisionError, NewRecord};
use ferrotask_store::erasure::{self, Erasure};
use ferrotask_store::execution::{self, Change};
use ferrotask_store::executor::{self};
use ferrotask_store::privacy::Journal;
use ferrotask_store::retention::purge;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde_json::json;
use uuid::Uuid;

use crate::journal_sink::UNREAD;
use crate::records::{self, EHR};
use crate::support::{admitted, approve_setting, login_as, migrated, run, signed};

use super::performing::GROUP;
use super::{EXECUTION, activate, at, create, nurse, people, recording, sequential};

/// The `uid` of the evaluation result [`EXECUTION`]'s `screen_result`
/// holds, the id of its decision record.
pub(super) const RESULT: Uuid = Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0f0d);

/// Sets `screen_result` of [`EXECUTION`] to the `HIER_OBJECT_ID` of
/// [`RESULT`], as a decision call's `result_variable` receives it.
pub(super) async fn hold_result(store: &Store, key: &SubjectKey) {
    let value = ContextValue {
        uid: "6f1c2d3e-0000-4000-8000-000000000001::screen_result"
            .parse()
            .unwrap(),
        work_plan_execution: EXECUTION.into(),
        variable: "screen_result".to_owned(),
        scope: None,
        state: ValueState::Present,
        value: Some(Box::new(
            json!({"_type": "HIER_OBJECT_ID", "value": RESULT.to_string()}),
        )),
        as_of: at(),
        source: None,
    };
    let mut tx = store.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            values: vec![&value],
            ..Change::default()
        },
        records::pending([crate::events::context(0, "screen_result")]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// Whether the decision record [`RESULT`] is past its retention.
pub(super) async fn result_expired(owner: &Store) -> bool {
    sqlx::query_scalar("SELECT history_expired(h) FROM history h WHERE instance_id = $1")
        .bind(RESULT)
        .fetch_one(owner.pool())
        .await
        .unwrap()
}

/// Signs an anchor over the decision record [`RESULT`], as `signer`.
pub(super) async fn anchor_result(signer: &Store) -> Result<(), sqlx::Error> {
    run(
        signer,
        format!(
            "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, \
             signature, signature_algorithm, hash_algorithm) \
             SELECT instance_id, 1, 1, chain_hash, {}, {}, 'openpgp-v6-id30', 'sha-256' \
             FROM history WHERE instance_id = '{RESULT}'",
            signed().key_id(),
            signed().signature()
        ),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_result_a_running_execution_holds_is_kept_past_its_period_until_the_execution_ends() {
    if !admitted(
        "a_result_a_running_execution_holds_is_kept_past_its_period_until_the_execution_ends",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    decision::write(
        &mut tx,
        &key,
        &NewRecord {
            uid: RESULT,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    hold_result(&store, &key).await;
    let named: Vec<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT variable, names_uid FROM context_value ORDER BY variable")
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        vec![
            ("screen_result".to_owned(), Some(RESULT)),
            ("target_volume".to_owned(), None)
        ],
        named,
        "only the HIER_OBJECT_ID value names a uid"
    );
    approve_setting(&owner, "retention", r#"{"default_days":0}"#).await;

    assert!(
        !result_expired(&owner).await,
        "a running execution holds the result (CDS 3.0.0 draft, The evaluation service)"
    );
    assert!(
        anchor_result(&signer).await.is_err(),
        "a held record is not anchored"
    );
    purge(retention.pool()).await.unwrap();
    assert!(decision::read(store.pool(), &key, RESULT).await.is_ok());

    let (caller, at) = (nurse(), at());
    executor::ending::end(
        store.pool(),
        EXECUTION,
        &Ending::Cancel,
        &people,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&key),
    )
    .await
    .unwrap();
    assert!(
        result_expired(&owner).await,
        "an ended execution holds nothing"
    );
    anchor_result(&signer).await.unwrap();
    purge(retention.pool()).await.unwrap();
    assert!(matches!(
        decision::read(store.pool(), &key, RESULT).await,
        Err(DecisionError::Unknown)
    ));
}

#[tokio::test]
async fn an_erasure_shreds_a_held_result_and_ends_the_execution_that_holds_it() {
    if !admitted("an_erasure_shreds_a_held_result_and_ends_the_execution_that_holds_it") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-1", &[0x6c; 32]).unwrap()]).unwrap();
    let key = subject::key_for(
        store.pool(),
        EHR,
        &lookup,
        &Kek::new("kek-1", &[0x4b; 32]).unwrap(),
    )
    .await
    .unwrap();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    decision::write(
        &mut tx,
        &key,
        &NewRecord {
            uid: RESULT,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    hold_result(&store, &key).await;
    // A group-subject execution, sealed under no subject's key, holds the
    // same result.
    group_result(&owner, &records::definition(&store).await).await;
    approve_setting(&owner, "retention", r#"{"default_days":0}"#).await;
    assert!(
        !result_expired(&owner).await,
        "the running execution holds it"
    );

    let erased = erasure::erase_ehr(
        privacy.pool(),
        EHR,
        &lookup,
        Journal {
            signer: crate::journal_sink::privacy(),
            view: UNREAD,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(erased, Erasure::Erased { .. }),
        "a hold delays no erasure"
    );
    let (keys, values, status): (i64, i64, String) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM subject_key k \
                 JOIN history h ON h.key_id = k.key_id WHERE h.instance_id = $1), \
                (SELECT count(*) FROM context_value WHERE execution_id = $2), \
                (SELECT status FROM work_plan_execution WHERE execution_id = $2)",
    )
    .bind(RESULT)
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        (0, 0, "abandoned".to_owned()),
        (keys, values, status),
        "the record's key is destroyed, the holding value deleted and its execution abandoned"
    );
    let group: (String, Option<Uuid>) = sqlx::query_as(
        "SELECT e.status, v.names_uid FROM work_plan_execution e \
         JOIN context_value v ON v.execution_id = e.execution_id WHERE e.execution_id = $1",
    )
    .bind(GROUP)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        ("active".to_owned(), None),
        group,
        "the group execution runs on and no longer names the erased subject's result"
    );
    assert!(
        result_expired(&owner).await,
        "nothing holds the shredded record, so its normal period applies"
    );
}

/// Stores the group-subject execution [`GROUP`] of `definition`, sealed
/// under no subject's key, holding the result `RESULT`.
async fn group_result(owner: &Store, definition: &[u8; 32]) {
    run(
        owner,
        format!(
            "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, \
             record, {deployed_columns}) VALUES ('{GROUP}', {}, 'group', 'active', '{{}}', {deployed_values}); \
             INSERT INTO context_value (execution_id, variable, value_state, record, names_uid) \
             VALUES ('{GROUP}', 'screen_result', 'present', '{{}}', '{RESULT}')",
            crate::support::bytea(definition),
            deploy = records::DEPLOY,
            deployed_columns = records::DEPLOYED_COLUMNS,
            deployed_values = records::DEPLOYED_VALUES,
        ),
    )
    .await
    .unwrap();
}
