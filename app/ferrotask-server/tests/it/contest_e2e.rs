// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The contest service over a migrated store (`docs/architecture.md`
//! section 10.2): only the privacy officer records a contest and only the
//! reviewing role reads the contests awaiting review and records an
//! outcome, and every step, refused or taken, writes its access record.
//! Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ehds_logging::record::Outcome as Logged;
use ferrotask_server::contest::{Contests, Refusal};
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_store::contest::{Outcome, Output};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use uuid::Uuid;

use crate::settings_e2e::{admitted, stores};

const EHR: &str = "5c2e7b63-3d5e-4f90-8b2c-1d3e4f5a6b82";

const DECISION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_e801);

fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// A migrated store holding the decision record [`DECISION`] of [`EHR`],
/// its contest service, and the access records it writes.
async fn contests() -> (
    crate::settings_e2e::Stores,
    Contests,
    Arc<crate::access::Memory>,
) {
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let key = subject::key_for(stores.application.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    decision::write(
        &mut tx,
        &key,
        &NewRecord {
            uid: DECISION,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (log, records) = crate::access::memory();
    let contests = Contests::new(
        stores.application.clone(),
        Arc::new(kek()),
        stores.lane(&stores.application),
        log,
        "ferrotask-service",
    );
    (stores, contests, records)
}

/// The operation, the accessor and the outcome of each access record.
fn steps(records: &crate::access::Memory) -> Vec<(String, String, Logged)> {
    records
        .records()
        .iter()
        .map(|record| {
            (
                record.request.operation.clone(),
                record.accessor.subject.clone(),
                record.outcome,
            )
        })
        .collect()
}

#[tokio::test]
async fn only_the_privacy_officer_contests_and_only_the_reviewing_role_decides() {
    if !admitted("only_the_privacy_officer_contests_and_only_the_reviewing_role_decides") {
        return;
    }
    let (_stores, contests, records) = contests().await;
    let now: jiff::ZonedDateTime = "2027-01-04T15:00:00+00:00[UTC]".parse().unwrap();
    let privacy = Person::new("privacy-1", [Role::PrivacyOfficer]);
    let reviewer = Person::new("reviewer-1", [Role::Reviewer]);
    let statement = "the score does not reflect my history";

    let refused = contests
        .contest(&reviewer, DECISION, Output::Score, statement, &now)
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Forbidden), "{refused:?}");
    let refused = contests
        .contest(&privacy, DECISION, Output::Score, " ", &now)
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::NoStatement), "{refused:?}");
    let contested = contests
        .contest(&privacy, DECISION, Output::Score, statement, &now)
        .await
        .unwrap();

    let refused = contests.open(&privacy).await.unwrap_err();
    assert!(matches!(refused, Refusal::Forbidden), "{refused:?}");
    let open = contests.open(&reviewer).await.unwrap();
    assert_eq!(
        vec![(contested.contest, DECISION, Output::Score)],
        open.iter()
            .map(|open| (open.contest, open.decision_record, open.output))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        Some(statement),
        contests
            .statement(&reviewer, contested.contest)
            .await
            .unwrap()
            .as_deref()
            .map(String::as_str)
    );
    let refused = contests
        .review(&privacy, contested.contest, &Outcome::Upheld, "agreed")
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Forbidden), "{refused:?}");
    let refused = contests
        .review(&reviewer, contested.contest, &Outcome::Upheld, "")
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::NoReason), "{refused:?}");
    contests
        .review(&reviewer, contested.contest, &Outcome::Upheld, "agreed")
        .await
        .unwrap();
    assert_eq!(Vec::<Uuid>::new(), {
        contests
            .open(&reviewer)
            .await
            .unwrap()
            .iter()
            .map(|open| open.contest)
            .collect::<Vec<_>>()
    });

    let step = |operation: &str, subject: &str, outcome: Logged| {
        (operation.to_owned(), subject.to_owned(), outcome)
    };
    assert_eq!(
        vec![
            step("contest_record", "reviewer-1", Logged::MinorFailure),
            step("contest_record", "privacy-1", Logged::MinorFailure),
            step("contest_record", "privacy-1", Logged::Success),
            step("contest_list", "privacy-1", Logged::MinorFailure),
            step("contest_list", "reviewer-1", Logged::Success),
            step("contest_statement", "reviewer-1", Logged::Success),
            step("contest_review", "privacy-1", Logged::MinorFailure),
            step("contest_review", "reviewer-1", Logged::MinorFailure),
            step("contest_review", "reviewer-1", Logged::Success),
            step("contest_list", "reviewer-1", Logged::Success),
        ],
        steps(&records),
        "each step, refused or taken, is recorded naming who took it"
    );
}
