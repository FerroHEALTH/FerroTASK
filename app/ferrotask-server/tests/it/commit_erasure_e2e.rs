// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit lane beside an erasure (`docs/architecture.md` sections 8.5
//! and 9.4): a commit in flight when its subject is erased, and a point
//! nothing opens, which never holds back another patient's.

use std::sync::Arc;

use ferrotask_cdr::commit::point::Outcome;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::EhrId;
use ferrotask_server::commit::{Committer, Discarded, Ended};
use ferrotask_store::commit::State;
use ferrotask_store::erasure::{self, Erasure};
use ferrotask_store::privacy;
use ferrotask_store::subject;
use uuid::Uuid;

use crate::commit_e2e::{Case, case, key};
use crate::commit_lease_e2e::Gated;
use crate::deploy_e2e::run_sql;
use crate::executing::{kek, lookup};
use crate::restore_drill_e2e::{privacy_key, privacy_lane, privacy_store};
use crate::settings_e2e::{admin, admitted};

const OTHER_EHR: &str = "0a7c1f52-6b3d-4e8f-9a10-2b4c6d8e0f13";

/// Writes a point of a second patient and returns its id.
async fn another(case: &Case) -> Uuid {
    let ehr = EhrId::new(OTHER_EHR.to_owned());
    let subject = subject::key_for(
        case.stores.application.pool(),
        ehr.as_str(),
        &lookup(),
        &kek(),
    )
    .await
    .unwrap();
    case.intend_for(&ehr, &subject, &key("other-patient")).await
}

fn committer(case: &Case, cdr: Gated) -> Committer<Gated> {
    Committer::new(
        case.stores.application.clone(),
        cdr,
        "ferrotask",
        Arc::new(kek()),
        Backoff::default(),
    )
    .with_journal(case.stores.lane(&case.stores.application))
    .with_in_flight(2)
}

/// Erases the case's patient as the privacy role's job does.
async fn erase(case: &Case) {
    let store = privacy_store(&case.stores).await;
    let lane = privacy_lane(&case.stores, &store, &privacy_key());
    let erased = erasure::erase_ehr(
        store.pool(),
        case.ehr.as_str(),
        &lookup(),
        privacy::Journal {
            signer: lane.signer(),
            view: lane.view(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
}

#[tokio::test]
async fn a_commit_that_reaches_the_cdr_after_the_erasure_is_journalled_and_never_written_again() {
    if !admitted(
        "a_commit_that_reaches_the_cdr_after_the_erasure_is_journalled_and_never_written_again",
    ) {
        return;
    }
    let case = case().await;
    let erased = case.intend(&key("erased-patient")).await;
    let other = another(&case).await;
    let cdr = Gated::new();
    let committer = committer(&case, cdr.clone());
    let drive = async {
        cdr.until("both commits hold their CDR call", |cdr| cdr.held() == 2)
            .await;
        erase(&case).await;
        cdr.gate.add_permits(2);
    };
    let (pass, ()) = tokio::join!(committer.pass(), drive);
    assert_eq!(2, pass.unwrap().len());
    assert_eq!(2, cdr.commits(), "both compositions reached the CDR");
    assert_eq!(State::Committed, case.state(other).await);

    let told: Vec<String> = sqlx::query_scalar(
        "SELECT convert_from(entry, 'UTF8') FROM journal_outbox \
         WHERE convert_from(entry, 'UTF8')::jsonb -> 'entry' ->> 'type' = 'commit_after_erasure'",
    )
    .fetch_all(case.stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(1, told.len(), "one entry for the one commit: {told:?}");
    assert!(told[0].contains(&erased.to_string()), "{}", told[0]);
    assert!(!told[0].contains(case.ehr.as_str()), "{}", told[0]);

    assert!(committer.pass().await.unwrap().is_empty());
    assert_eq!(2, cdr.commits(), "nothing is written a second time");
}

#[tokio::test]
async fn a_point_whose_key_is_gone_is_set_aside_and_the_others_are_committed() {
    if !admitted("a_point_whose_key_is_gone_is_set_aside_and_the_others_are_committed") {
        return;
    }
    let case = case().await;
    let unreadable = case.intend(&key("unreadable")).await;
    // A store that holds such a point from before the foreign key.
    run_sql(
        &case.stores.owner,
        format!(
            "ALTER TABLE commit_point DROP CONSTRAINT IF EXISTS commit_point_key_id_fkey; \
             UPDATE commit_point SET next_attempt_at = clock_timestamp() - interval '1 hour' \
             WHERE commit_id = '{unreadable}'; \
             DELETE FROM subject_key WHERE key_id = \
               (SELECT key_id FROM commit_point WHERE commit_id = '{unreadable}')"
        ),
    )
    .await;
    let other = another(&case).await;
    let cdr = Gated::new();
    cdr.gate.add_permits(1);
    let committer = committer(&case, cdr.clone()).with_in_flight(1);
    let pass = committer.pass().await.unwrap();
    assert!(
        matches!(
            pass.as_slice(),
            [one] if one.commit_id == other
                && matches!(one.result, Ok(Ended::Commit(Outcome::Committed { .. })))
        ),
        "{pass:?}"
    );
    let aside = ferrotask_store::commit::point(case.stores.application.pool(), unreadable)
        .await
        .unwrap();
    assert_eq!(
        (State::Held, Some("key_destroyed")),
        (aside.state, aside.refusal_class.as_deref()),
        "an operator sees it held, with its reason"
    );
    let discarded = case
        .held()
        .discard(&admin("administrator-1"), unreadable, "nothing opens it")
        .await
        .unwrap();
    assert!(
        matches!(discarded, Discarded::Discarded(_)),
        "an operator can clear it: {discarded:?}"
    );
}

#[tokio::test]
async fn a_damaged_point_of_a_living_patient_is_held_until_an_operator_decides() {
    if !admitted("a_damaged_point_of_a_living_patient_is_held_until_an_operator_decides") {
        return;
    }
    let case = case().await;
    let damaged = case.intend(&key("damaged")).await;
    run_sql(
        &case.stores.owner,
        format!(
            "UPDATE commit_point SET composition_sealed = decode(repeat('ab', 40), 'hex') \
             WHERE commit_id = '{damaged}'"
        ),
    )
    .await;
    let other = another(&case).await;
    let cdr = Gated::new();
    cdr.gate.add_permits(1);
    let committer = committer(&case, cdr.clone());
    committer.pass().await.unwrap();
    assert_eq!(State::Committed, case.state(other).await);
    assert!(committer.pass().await.unwrap().is_empty());
    let aside = ferrotask_store::commit::point(case.stores.application.pool(), damaged)
        .await
        .unwrap();
    assert_eq!(
        (State::Held, Some("unreadable")),
        (aside.state, aside.refusal_class.as_deref()),
        "it stays held, apart from a point whose patient was erased"
    );
}

#[tokio::test]
async fn a_wrong_key_encryption_key_stops_the_claims_and_sets_no_point_aside() {
    if !admitted("a_wrong_key_encryption_key_stops_the_claims_and_sets_no_point_aside") {
        return;
    }
    let case = case().await;
    let points = [case.intend(&key("first")).await, another(&case).await];
    let cdr = Gated::new();
    let wrong = ferrotask_store::seal::Kek::new(kek().id(), &[0x99; 32]).unwrap();
    let refused = Committer::new(
        case.stores.application.clone(),
        cdr.clone(),
        "ferrotask",
        Arc::new(wrong),
        Backoff::default(),
    )
    .pass()
    .await
    .unwrap_err();
    assert!(
        matches!(refused, ferrotask_server::commit::CommitError::WrongKek(_)),
        "the lane says which key is wrong: {refused:?}"
    );
    for point in points {
        assert_eq!(
            State::Intent,
            case.state(point).await,
            "every point stays due"
        );
    }
    cdr.gate.add_permits(2);
    let pass = committer(&case, cdr.clone()).pass().await.unwrap();
    assert_eq!(2, pass.len(), "the right key commits both, with no release");
    assert_eq!(2, cdr.commits());
}
