// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each settings step with its journal entry: the seed, an operational change, a security change and its second administrator, a withdrawal, a refusal, concurrent proposals and a changed cluster identity.

use super::*;

#[tokio::test]
async fn migrate_seeds_every_group_once_under_one_journal_entry() {
    if !admitted("migrate_seeds_every_group_once_under_one_journal_entry") {
        return;
    }
    let stores = stores().await;
    let report = run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    assert_eq!(Group::ALL.to_vec(), report.seeded, "every group seeded");
    assert_eq!(
        12,
        count(&stores.owner, "setting").await,
        "one row per group"
    );
    assert_eq!(
        1,
        count(&stores.owner, "journal_outbox").await,
        "one journalled change"
    );
    let published = report
        .published
        .expect("migrate publishes before it returns");
    assert_eq!(
        vec![1],
        published.published.appended,
        "the seed entry is in the sink"
    );
    assert_eq!(
        0,
        count_where(&stores.owner, "journal_outbox", "published_at IS NULL").await,
        "no unpublished row"
    );
    let again = run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    assert!(
        again.seeded.is_empty() && again.migrated.is_empty(),
        "a rerun does nothing"
    );
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let snapshot = cache.current().unwrap();
    assert_eq!(
        Group::ALL.len(),
        snapshot.defaults().len(),
        "every group at its default"
    );
    let (role, proposer): (String, String) = sqlx::query_as(
        "SELECT o.signing_role, s.proposer FROM setting s JOIN journal_outbox o ON o.entry_hash = s.journal_entry LIMIT 1",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        ("application", MIGRATE),
        (role.as_str(), proposer.as_str()),
        "signed under the application key"
    );
}

#[tokio::test]
async fn an_operational_change_is_effective_at_once_and_a_stale_version_refused() {
    if !admitted("an_operational_change_is_effective_at_once_and_a_stale_version_refused") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let committed = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":4,"per_api_client":4}"#,
        )
        .await
        .unwrap();
    let Committed::Approved { version: new } = committed else {
        panic!("at once, not {committed:?}");
    };
    assert_eq!(
        new,
        version(&stores.application, Group::Limits).await,
        "the current row"
    );
    let stale = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":2,"per_api_client":2}"#,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(stale, Refusal::Stale { current, .. } if current == new),
        "412: {stale:?}"
    );
    let invalid = service
        .propose(
            &admin("a1"),
            Group::Limits,
            new,
            r#"{"per_cds_client":0,"per_api_client":0}"#,
        )
        .await
        .unwrap_err();
    let Refusal::Invalid(invalid) = invalid else {
        panic!("422, not {invalid:?}");
    };
    assert_eq!(2, invalid.errors.len(), "every failing field");
    assert_eq!(
        2,
        count(&stores.owner, "journal_outbox").await,
        "nothing stored for a refusal"
    );
}

#[tokio::test]
async fn a_security_change_waits_for_a_second_administrator() {
    if !admitted("a_security_change_waits_for_a_second_administrator") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Cdr).await;
    let value = r#"{"base_url":"https://cdr.example/openehr/v1"}"#;
    let clinician = Person::new("c1", [Role::ClinicalApprover]);
    assert!(
        matches!(
            service.propose(&clinician, Group::Cdr, seeded, value).await,
            Err(Refusal::Forbidden(Class::Security))
        ),
        "a clinician does not propose a security change"
    );
    let Committed::Proposed { proposal } = service
        .propose(&admin("a1"), Group::Cdr, seeded, value)
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    assert_eq!(
        seeded,
        version(&stores.application, Group::Cdr).await,
        "not yet effective"
    );
    assert!(
        matches!(
            service.approve(&admin("a1"), proposal).await,
            Err(Refusal::Forbidden(_))
        ),
        "never the proposer"
    );
    assert!(
        matches!(
            service.approve(&clinician, proposal).await,
            Err(Refusal::Forbidden(_))
        ),
        "not a clinician"
    );
    assert!(
        matches!(
            service.withdraw(&admin("a2"), proposal).await,
            Err(Refusal::Forbidden(_))
        ),
        "only the proposer withdraws"
    );
    let Committed::Approved { version: new } =
        service.approve(&admin("a2"), proposal).await.unwrap()
    else {
        panic!("approved");
    };
    assert_eq!(
        new,
        version(&stores.application, Group::Cdr).await,
        "effective on approval"
    );
    assert!(
        matches!(
            service.approve(&admin("a3"), proposal).await,
            Err(Refusal::NoProposal)
        ),
        "decided once"
    );
}

#[tokio::test]
async fn a_proposal_is_withdrawn_by_its_proposer_or_refused() {
    if !admitted("a_proposal_is_withdrawn_by_its_proposer_or_refused") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let new = version(&stores.application, Group::Cdr).await;
    let Committed::Proposed { proposal: second } = service
        .propose(
            &admin("a1"),
            Group::Cdr,
            new,
            r#"{"base_url":"https://cdr2.example/openehr/v1"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a second proposal");
    };
    assert_eq!(
        Committed::Withdrawn,
        service.withdraw(&admin("a1"), second).await.unwrap(),
        "withdrawn"
    );
    let Committed::Proposed { proposal: third } = service
        .propose(
            &admin("a1"),
            Group::Cdr,
            new,
            r#"{"base_url":"https://cdr3.example/openehr/v1"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a third proposal");
    };
    assert_eq!(
        Committed::Refused,
        service.refuse(&admin("a2"), third).await.unwrap(),
        "refused"
    );
    assert_eq!(
        new,
        version(&stores.application, Group::Cdr).await,
        "neither took effect"
    );
}

#[tokio::test]
async fn a_refusal_names_its_refuser_in_the_row_and_the_signed_entry() {
    if !admitted("a_refusal_names_its_refuser_in_the_row_and_the_signed_entry") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Cdr).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Cdr,
            seeded,
            r#"{"base_url":"https://cdr2.example/openehr/v1"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    service.refuse(&admin("a2"), proposal).await.unwrap();
    let (proposer, approver, refuser, entry): (String, Option<String>, Option<String>, Vec<u8>) =
        sqlx::query_as(
            "SELECT s.proposer, s.approver, s.refuser, o.entry FROM setting s \
             JOIN journal_outbox o ON o.seq = s.journal_seq WHERE s.state = 'refused'",
        )
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        ("a1", None, Some("a2")),
        (proposer.as_str(), approver.as_deref(), refuser.as_deref()),
        "the row names the refuser"
    );
    let frame = String::from_utf8(entry).unwrap();
    assert!(
        frame.contains(r#""refuser":"a2""#),
        "the signed entry names the refuser"
    );
}

#[tokio::test]
async fn concurrent_proposals_on_one_version_take_one_and_refuse_the_rest() {
    if !admitted("concurrent_proposals_on_one_version_take_one_and_refuse_the_rest") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let racers: Vec<_> = (1..=6)
        .map(|n| {
            let service = service.clone();
            tokio::spawn(async move {
                service
                    .propose(
                        &admin("a1"),
                        Group::Limits,
                        seeded,
                        &format!(r#"{{"per_cds_client":{n},"per_api_client":4}}"#),
                    )
                    .await
            })
        })
        .collect();
    let mut approved = Vec::new();
    let mut stale = 0;
    for racer in racers {
        match racer.await.unwrap() {
            Ok(Committed::Approved { version }) => approved.push(version),
            Err(Refusal::Stale { current, .. }) => {
                assert!(current > seeded, "names the winner's version");
                stale += 1;
            }
            other => panic!("approved or stale, not {other:?}"),
        }
    }
    assert_eq!(1, approved.len(), "one write takes the version");
    assert_eq!(5, stale, "every other is stale");
    let seqs: Vec<i64> = sqlx::query_scalar("SELECT seq FROM journal_outbox ORDER BY seq")
        .fetch_all(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        vec![1, 2],
        seqs,
        "one entry each for the seed and the winner"
    );
}

#[tokio::test]
async fn a_changed_cluster_identity_refuses_the_change_and_enters_safe_mode() {
    if !admitted("a_changed_cluster_identity_refuses_the_change_and_enters_safe_mode") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE journal_head SET cluster_system_identifier = cluster_system_identifier + 1",
    )
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let refused = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":4,"per_api_client":4}"#,
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::SafeMode), "{refused:?}");
    assert_eq!(
        1,
        count(&stores.owner, "safe_mode").await,
        "safe mode entered"
    );
    assert_eq!(12, count(&stores.owner, "setting").await, "no settings row");
    let again = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":4,"per_api_client":4}"#,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(again, Refusal::SafeMode),
        "still refused: {again:?}"
    );
    assert_eq!(1, count(&stores.owner, "safe_mode").await, "entered once");
}
