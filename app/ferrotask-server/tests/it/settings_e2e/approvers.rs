// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approvers the privacy and unattended clinical groups take, and a change refused when its outbox write fails.

use super::*;

#[tokio::test]
async fn privacy_and_unattended_clinical_take_their_own_approvers() {
    if !admitted("privacy_and_unattended_clinical_take_their_own_approvers") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, true);
    let privacy = Person::new("o1", [Role::PrivacyOfficer]);
    let clinician = Person::new("c1", [Role::ClinicalApprover]);
    let seeded = version(&stores.application, Group::DecisionRecord).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::DecisionRecord,
            seeded,
            r#"{"value_snapshots":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    assert!(
        matches!(
            service.approve(&admin("a2"), proposal).await,
            Err(Refusal::Forbidden(Class::Privacy))
        ),
        "not an administrator"
    );
    assert!(
        matches!(
            service.approve(&privacy, proposal).await,
            Ok(Committed::Approved { .. })
        ),
        "the privacy officer"
    );
    let seeded = version(&stores.application, Group::Automation).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Automation,
            seeded,
            r#"{"unattended_clinical":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    assert!(
        matches!(
            service.approve(&admin("a2"), proposal).await,
            Err(Refusal::Forbidden(Class::UnattendedOn))
        ),
        "an administrator alone never turns A2b on"
    );
    let Committed::Approved { version: on } = service.approve(&clinician, proposal).await.unwrap()
    else {
        panic!("a clinical approver");
    };
    let off = service
        .propose(
            &clinician,
            Group::Automation,
            on,
            r#"{"unattended_clinical":false}"#,
        )
        .await
        .unwrap();
    assert!(
        matches!(off, Committed::Approved { .. }),
        "turning A2b off takes one person, at once: {off:?}"
    );
}

/// A journal key that never signs.
struct Failing;

impl JournalSigner for Failing {
    fn role(&self) -> SigningRole {
        SigningRole::Application
    }

    fn fingerprint(&self) -> [u8; 32] {
        [0; 32]
    }

    fn sign(&self, _entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        Err("the key is unavailable".into())
    }
}

#[tokio::test]
async fn a_failed_outbox_write_refuses_the_change() {
    if !admitted("a_failed_outbox_write_refuses_the_change") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let failing = SettingsService::new(
        stores.application.clone(),
        stores.lane_signing(&stores.application, Arc::new(Failing)),
        "ferrotask-admin",
        CdrDeclaration::new(Declaration::Undeclared),
        crate::access::memory().0,
    );
    let seeded = version(&stores.application, Group::Journal).await;
    let refused = failing
        .propose(
            &admin("a1"),
            Group::Journal,
            seeded,
            r#"{"publish_interval_seconds":5}"#,
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Store(_)), "{refused:?}");
    assert_eq!(12, count(&stores.owner, "setting").await, "no row");
    assert_eq!(1, count(&stores.owner, "journal_outbox").await, "no entry");
    assert_eq!(
        seeded,
        version(&stores.application, Group::Journal).await,
        "the value stands"
    );
}
