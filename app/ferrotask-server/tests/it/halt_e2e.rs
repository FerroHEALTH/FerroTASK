// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt service against the store: only a clinical approver or an
//! administrator sets, releases or lifts, each step takes effect at once,
//! and safe mode lifts only once its journal replay is complete and, after
//! a restore, its restore epoch is written.

use std::sync::Arc;

use ehds_logging::record::Outcome;
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::halt::{HaltService, Refusal};
use ferrotask_server::settings::rights::Person;
use ferrotask_store::halt::Scope;
use ferrotask_store::journal::SinkHead;
use ferrotask_store::journal::replay::Keyring;
use ferrotask_store::journal::safe_mode::enter_safe_mode;

use crate::settings_e2e::{admin, admitted, certificates, seeded};

/// A signer key that signs both the anchor records and the signer's
/// journal entries.
pub(crate) struct SignerKey(pub(crate) ferrohealth_openpgp_pq::key::Key);

impl SignerKey {
    fn sign_frame(
        &self,
        frame: &[u8],
    ) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
        let signature = self
            .0
            .unlock(&pgp::types::Password::empty())?
            .sign(frame, ferrohealth_openpgp_pq::mode::Mode::Binary)?;
        Ok(encode(&[signature], Encoding::Binary)?)
    }
}

impl ferrotask_store::journal::JournalSigner for SignerKey {
    fn role(&self) -> ferrotask_store::journal::SigningRole {
        ferrotask_store::journal::SigningRole::Signer
    }

    fn fingerprint(&self) -> [u8; 32] {
        self.0.fingerprint().as_bytes().try_into().unwrap()
    }

    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        self.sign_frame(entry)
    }
}

impl ferrotask_store::anchor::RecordSigner for SignerKey {
    fn fingerprint(&self) -> [u8; 32] {
        self.0.fingerprint().as_bytes().try_into().unwrap()
    }

    fn sign(&self, frame: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        self.sign_frame(frame)
    }
}

fn service(stores: &crate::settings_e2e::Stores, certificates: Arc<Keyring>) -> HaltService {
    HaltService::new(
        stores.application.clone(),
        (stores.lane(&stores.application), certificates),
        crate::access::memory().0,
    )
}

#[tokio::test]
async fn only_a_clinical_approver_or_an_administrator_halts_and_the_halt_holds_at_once() {
    if !admitted("only_a_clinical_approver_or_an_administrator_halts_and_the_halt_holds_at_once") {
        return;
    }
    let stores = seeded().await;
    let (log, records) = crate::access::memory();
    let halts = HaltService::new(
        stores.application.clone(),
        (stores.lane(&stores.application), certificates()),
        log,
    );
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
    let steps: Vec<(String, String, Outcome, Option<String>)> = records
        .records()
        .iter()
        .map(|record| {
            (
                record.request.operation.clone(),
                record.accessor.subject.clone(),
                record.outcome,
                record
                    .accessor
                    .purposes
                    .first()
                    .and_then(|purpose| purpose.text.clone()),
            )
        })
        .collect();
    assert_eq!(
        vec![
            (
                "halt_set".to_owned(),
                "privacy-1".to_owned(),
                Outcome::MinorFailure,
                Some("recall".to_owned())
            ),
            (
                "halt_set".to_owned(),
                "clinician-1".to_owned(),
                Outcome::MinorFailure,
                Some(" ".to_owned())
            ),
            (
                "halt_set".to_owned(),
                "clinician-1".to_owned(),
                Outcome::Success,
                Some("a recall of the guideline".to_owned())
            ),
            (
                "halt_release".to_owned(),
                "admin-1".to_owned(),
                Outcome::Success,
                Some("the recall is over".to_owned())
            ),
        ],
        steps,
        "each step, refused or taken, is recorded naming who and why"
    );
    let refused = HaltService::new(
        stores.application.clone(),
        (stores.lane(&stores.application), certificates()),
        crate::access::full(),
    )
    .halt(&clinician, Scope::Global, "a second recall")
    .await
    .unwrap_err();
    assert!(matches!(refused, Refusal::Unrecorded(_)), "{refused:?}");
    assert!(
        !halts.in_force().await.unwrap().all(),
        "a step whose record has no place is not taken"
    );
}

#[tokio::test]
async fn safe_mode_lifts_through_the_halt_service_once_its_replay_is_complete() {
    if !admitted("safe_mode_lifts_through_the_halt_service_once_its_replay_is_complete") {
        return;
    }
    let stores = seeded().await;
    let halts = service(&stores, certificates());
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

#[tokio::test]
async fn safe_mode_after_a_restore_lifts_only_once_the_restore_epoch_is_written() {
    if !admitted("safe_mode_after_a_restore_lifts_only_once_the_restore_epoch_is_written") {
        return;
    }
    let stores = seeded().await;
    let key = SignerKey(
        ferrohealth_openpgp_pq::key::Key::generate(&[
            "FerroTASK signer <signer@ferrotask.invalid>",
        ])
        .unwrap(),
    );
    let privacy = crate::restore_drill_e2e::privacy_key();
    let halts = service(&stores, crate::restore_drill_e2e::certified(&privacy, &key));
    let lane = stores.lane(&stores.application);
    enter_safe_mode(
        stores.application.pool(),
        lane.signer(),
        lane.view().highest,
    )
    .await
    .unwrap();
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(matches!(refused, Refusal::EpochPending), "{refused:?}");

    let sink = ferrotask_store::sink::Sink::File(ferrotask_store::sink::file::FileSink::new(
        stores.sink.path(),
    ));
    let policy = ferrotask_store::journal::publish::SegmentPolicy {
        interval_months: 1,
        period_days: 1095,
    };
    ferrotask_store::restore::restore_anchor(stores.owner.pool(), &sink, &key, &key, policy)
        .await
        .unwrap();
    halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    assert!(
        !halts.in_force().await.unwrap().safe_mode,
        "the lift releases safe mode's global halt"
    );
}
