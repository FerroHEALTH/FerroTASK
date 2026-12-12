// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery lane's journal replay after a restore (`docs/architecture.md`
//! section 25.1, step 2): a halt committed after the restore point is read
//! back from the sink, verified against the configured journal
//! certificates, applied under its original sequence, and holds after the
//! lift. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::keys::journal_user_id;
use ferrotask_server::halt::{HaltService, Refusal};
use ferrotask_server::recovery::replay_window;
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_store::halt::Scope;
use ferrotask_store::journal::SigningRole;
use ferrotask_store::journal::publish::SegmentPolicy;
use ferrotask_store::journal::replay::{Keyring, Replayed};
use ferrotask_store::recovery;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use wiremock::MockServer;

use crate::halt_e2e::SignerKey;
use crate::recovery_e2e::adapter;
use crate::restored::{copy, maintenance, restore};
use crate::settings_e2e::{admin, admitted, key, stores};

const POLICY: SegmentPolicy = SegmentPolicy {
    interval_months: 1,
    period_days: 1095,
};

#[tokio::test]
async fn a_halt_of_the_lost_window_is_replayed_from_the_sink_and_holds_after_the_lift() {
    if !admitted("a_halt_of_the_lost_window_is_replayed_from_the_sink_and_holds_after_the_lift") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: a global halt, published to the sink.
    let halts = HaltService::new(
        stores.application.clone(),
        std::sync::Arc::clone(&lane),
        crate::access::memory().0,
    );
    halts
        .halt(
            &Person::new("clinician-1", [Role::ClinicalApprover]),
            Scope::Global,
            "a recall of the guideline",
        )
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    let signer =
        SignerKey(Key::generate(&[journal_user_id(SigningRole::Signer).as_str()]).unwrap());
    let sink = Sink::File(FileSink::new(stores.sink.path()));
    ferrotask_store::restore::restore_anchor(stores.owner.pool(), &sink, &signer, &signer, POLICY)
        .await
        .unwrap();
    let lane = stores.lane(&stores.application);
    lane.check().await.unwrap();
    let halts = HaltService::new(
        stores.application.clone(),
        std::sync::Arc::clone(&lane),
        crate::access::memory().0,
    );
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(matches!(refused, Refusal::ReplayPending), "{refused:?}");

    let privacy = Key::generate(&[journal_user_id(SigningRole::Privacy).as_str()]).unwrap();
    let keyring = Keyring::new(
        key().certificate().clone(),
        privacy.certificate().clone(),
        signer.0.certificate().clone(),
    );
    let server = MockServer::start().await;
    let cdr = adapter(&server);
    let mut done = None;
    let report = replay_window(&stores.application, &sink, &keyring, &cdr, &mut done)
        .await
        .unwrap()
        .expect("the window holds the halt");
    assert_eq!(
        vec![Replayed::Applied],
        report
            .entries
            .iter()
            .map(|(_, replayed)| *replayed)
            .collect::<Vec<_>>()
    );
    assert!(
        recovery::report(stores.application.pool())
            .await
            .unwrap()
            .unwrap()
            .replayed
    );
    assert!(
        replay_window(&stores.application, &sink, &keyring, &cdr, &mut done)
            .await
            .unwrap()
            .is_none(),
        "once per safe mode"
    );

    halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    let in_force = halts.in_force().await.unwrap();
    assert!(!in_force.safe_mode);
    assert!(
        in_force.global,
        "the replayed halt stays on until it is released"
    );
}
