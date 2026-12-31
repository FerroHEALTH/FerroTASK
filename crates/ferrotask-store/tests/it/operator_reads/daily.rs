// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The counts of each of the last days: the executions created, the commit
//! points committed and the cards issued and accepted.

use ferrotask_store::daily;
use ferrotask_store::store::Store;

use crate::support::{admitted, login_as, migrated, run};

use super::{MODULE, PLAN, erase, subject_keys, upload};

/// Writes, invented for the case, an execution created a day ago, one two
/// days ago, one thirty days ago and one a day ago under a subject key an
/// erasure destroyed; a point committed a day ago and one still in
/// `intent`; and two cards issued a day ago, one accepted, and one issued
/// thirty days ago.
async fn happened(owner: &Store) {
    upload(owner, &PLAN, "tp", "org.example::plan").await;
    subject_keys(owner).await;
    upload(owner, &MODULE, "cds", "org.example::module").await;
    for (n, kind, ago) in [
        (1, "group", 1),
        (2, "group", 2),
        (3, "group", 30),
        (4, "individual", 1),
    ] {
        let (record, sealed) = if kind == "individual" {
            (
                "NULL",
                "decode(repeat('ab', 29), 'hex'), '00000000-0000-4000-8000-00000000dead', 'aes-256-gcm'",
            )
        } else {
            ("'{}'::json", "NULL, NULL, NULL")
        };
        run(
            owner,
            format!(
                "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, \
                 record_sealed, key_id, seal_algorithm, created_at, {deployed_columns}) \
                 VALUES ('00000000-0000-4000-8000-0000000da70{n}', decode('{}', 'hex'), '{kind}', 'active', {record}, {sealed}, \
                 clock_timestamp() - interval '{ago} days', {deployed_values})",
                hex::encode(PLAN),
                deploy = crate::records::DEPLOY,
                deployed_columns = crate::records::DEPLOYED_COLUMNS,
                deployed_values = crate::records::DEPLOYED_VALUES,
            ),
        )
        .await
        .unwrap();
    }
    erase(owner).await;
    for (n, state, uid) in [
        (1, "committed", "decode(repeat('ab', 29), 'hex')"),
        (2, "intent", "NULL"),
    ] {
        run(
            owner,
            format!(
                "INSERT INTO commit_point (commit_id, execution_id, artefact_hash, commit_key, template_id, key_id, \
                 ehr_id_sealed, composition_sealed, commit_state, composition_uid_sealed, seal_algorithm, updated_at) \
                 VALUES ('00000000-0000-4000-8000-0000000dc70{n}', '00000000-0000-4000-8000-0000000da701', \
                 decode('{}', 'hex'), 'daily-{n}', 'org.example.note.v1', '00000000-0000-4000-8000-00000000beef', \
                 decode(repeat('ab', 29), 'hex'), decode(repeat('ab', 29), 'hex'), '{state}', {uid}, 'aes-256-gcm', \
                 clock_timestamp() - interval '1 day')",
                hex::encode(PLAN)
            ),
        )
        .await
        .unwrap();
    }
    for (card, ago) in [(1, 1), (2, 1), (3, 30)] {
        run(
            owner,
            format!(
                "INSERT INTO hook_card (card_uuid, decision_uid, card_name, artefact_hash, service_id, client_iss, \
                 hook_instance, cdr_subject, issued_at) \
                 VALUES ('00000000-0000-4000-8000-0000000dca0{card}', '00000000-0000-4000-8000-0000000dcb0{card}', 'card', \
                 decode('{}', 'hex'), 'demo', 'https://epd.example', 'hook-{card}', 'clinician-1', \
                 clock_timestamp() - interval '{ago} days')",
                hex::encode(MODULE)
            ),
        )
        .await
        .unwrap();
    }
    run(
        owner,
        "INSERT INTO hook_feedback (card_uuid, outcome, accepted_suggestions, outcome_at) \
         VALUES ('00000000-0000-4000-8000-0000000dca01', 'accepted', \
         ARRAY['00000000-0000-4000-8000-0000000000b1']::uuid[], clock_timestamp())",
    )
    .await
    .unwrap();
}

/// The sums of `started`, `committed`, `cards` and `accepted` over the days
/// of `counts`.
fn sums(counts: &ferrotask_operator_api::governance::DailyCounts) -> (i64, i64, i64, i64) {
    counts.days.iter().fold((0, 0, 0, 0), |sum, day| {
        (
            sum.0 + day.started,
            sum.1 + day.committed,
            sum.2 + day.cards,
            sum.3 + day.accepted,
        )
    })
}

#[tokio::test]
async fn each_day_counts_the_executions_created_the_points_committed_and_the_cards() {
    if !admitted("each_day_counts_the_executions_created_the_points_committed_and_the_cards") {
        return;
    }
    let (postgres, owner) = migrated().await;
    happened(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let week = daily::counted(application.pool(), "UTC", 7).await.unwrap();
    assert_eq!(7, week.days.len(), "{week:?}");
    assert_eq!("UTC", week.time_zone);
    assert!(week.measured_at.ends_with('Z'), "{week:?}");
    assert!(
        week.days.windows(2).all(|pair| pair[0].day < pair[1].day),
        "the days run oldest first: {week:?}"
    );
    assert_eq!(
        (2, 1, 2, 1),
        sums(&week),
        "the week holds the executions of one and two days ago, the one committed point and the \
         two recent cards, one accepted; an erased subject's execution and a point in intent do \
         not count: {week:?}"
    );
    let quarter = daily::counted(application.pool(), "Europe/Amsterdam", 90)
        .await
        .unwrap();
    assert_eq!(90, quarter.days.len());
    assert_eq!("Europe/Amsterdam", quarter.time_zone);
    assert_eq!(
        (3, 1, 3, 1),
        sums(&quarter),
        "ninety days reach the execution and the card of thirty days ago: {quarter:?}"
    );
}

#[tokio::test]
async fn a_time_zone_the_database_does_not_know_and_no_day_are_refused() {
    if !admitted("a_time_zone_the_database_does_not_know_and_no_day_are_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    daily::counted(application.pool(), "Mars/Olympus_Mons", 7)
        .await
        .unwrap_err();
    assert!(matches!(
        daily::counted(application.pool(), "UTC", 0).await,
        Err(sqlx::Error::RowNotFound)
    ));
}
