// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt service against the store: only a clinical approver or an
//! administrator sets, releases or lifts, each step takes effect at once,
//! and safe mode lifts only once its journal replay is complete.

use ferrotask_server::halt::{HaltService, Refusal};
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_store::halt::Scope;
use ferrotask_store::journal::SinkHead;
use ferrotask_store::journal::enter_safe_mode;

use crate::settings_e2e::{admin, admitted, stores};

fn service(stores: &crate::settings_e2e::Stores) -> HaltService {
    HaltService::new(stores.application.clone(), stores.lane(&stores.application))
}

#[tokio::test]
async fn only_a_clinical_approver_or_an_administrator_halts_and_the_halt_holds_at_once() {
    if !admitted("only_a_clinical_approver_or_an_administrator_halts_and_the_halt_holds_at_once") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let halts = service(&stores);
    let privacy = Person::new("privacy-1", [Role::PrivacyOfficer]);
    let refused = halts
        .halt(&privacy, Scope::Global, "recall")
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Forbidden), "{refused:?}");
    let clinician = Person::new("clinician-1", [Role::ClinicalApprover]);
    let refused = halts
        .halt(&clinician, Scope::Global, " ")
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::NoReason), "{refused:?}");
    halts
        .halt(&clinician, Scope::Global, "a recall of the guideline")
        .await
        .unwrap();
    assert!(
        halts.in_force().await.unwrap().all(),
        "every evaluation is refused from here"
    );
    halts
        .release(&admin("admin-1"), Scope::Global, "the recall is over")
        .await
        .unwrap();
    assert!(
        !halts.in_force().await.unwrap().all(),
        "released with no restart"
    );
}

#[tokio::test]
async fn safe_mode_lifts_through_the_halt_service_once_its_replay_is_complete() {
    if !admitted("safe_mode_lifts_through_the_halt_service_once_its_replay_is_complete") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let halts = service(&stores);
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(
        matches!(refused, Refusal::SafeMode),
        "nothing to lift: {refused:?}"
    );

    // A sink entry the store lacks opens a replay window the store has not
    // replayed.
    let behind = SinkHead {
        seq: 5,
        entry_hash: [0x11; 32],
    };
    enter_safe_mode(
        stores.application.pool(),
        stores.lane(&stores.application).signer(),
        Some(behind),
    )
    .await
    .unwrap();
    assert!(
        halts.in_force().await.unwrap().safe_mode,
        "safe mode holds the global halt"
    );
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(matches!(refused, Refusal::ReplayPending), "{refused:?}");
    let refused = halts
        .lift_safe_mode(&Person::new("privacy-1", [Role::PrivacyOfficer]))
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Forbidden), "{refused:?}");
}
