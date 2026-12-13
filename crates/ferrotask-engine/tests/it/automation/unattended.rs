// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An output acting without a person (CDS 3.0.0 draft master03, "What
//! authorises an unattended act"), one case per automation refusal code
//! of master13 and of the governance profile's refinement of
//! `A-NOT-AUTHORISED`, and one allowed act. Every person and reference is
//! invented.

#![expect(
    clippy::disallowed_types,
    reason = "a grant is built from its JSON form, the wire seam it is read across"
)]

use ferrotask_engine::automation::unattended::{self, Act, CoreRefusal, Module};
use ferrotask_engine::governance::{AutomationGrant, Refusal, judge};
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use serde_json::json;

const MODULE: &str = "org.example::stroke_score.v1.0.0";

fn digest(value: &str) -> ContentDigest {
    ContentDigest {
        algorithm: "sha-256".to_owned(),
        value: value.repeat(32),
    }
}

fn grant(change: impl FnOnce(&mut serde_json::Value)) -> AutomationGrant {
    let mut grant = json!({
        "_type": "AUTOMATION_GRANT",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "8f2c1d3e-4b5a-4c6d-9e7f-0a1b2c3d4e5f"},
        "module": {"_type": "MODULE_ID", "value": MODULE},
        "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "aa".repeat(32)},
        "template_digests": [{"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "bb".repeat(32)}],
        "outputs": ["score"],
        "approver": "approver-1",
        "approved": {"_type": "Iso8601_date_time", "value": "2026-12-01T09:00:00Z"},
        "reason": "validated locally",
        "art22_ground": "law",
        "art9_ground": "substantial_public_interest",
        "measures_reference": "measures-1",
        "impact_assessment_reference": "dpia-1"
    });
    change(&mut grant);
    serde_json::from_value(grant).unwrap()
}

/// Judges the output `score` of class `class` with `value`, every input
/// present unless `inputs_present` says otherwise.
fn judged(
    grants: &[AutomationGrant],
    ceilings: &(AutomationCeiling, AutomationCeiling),
    class: Option<&ActionClass>,
    value: &ValueState,
    inputs_present: bool,
) -> Result<(), Refusal> {
    let id = ModuleId {
        value: MODULE.to_owned(),
    };
    let digests = [digest("aa")];
    let pins = [Some(digest("bb"))];
    let authors = ["author-1".to_owned()];
    let module = Module {
        id: &id,
        digests: &digests,
        template_pins: &pins,
        ceiling: Some(&ceilings.0),
    };
    let act = Act {
        output: "score",
        class,
        value,
        inputs_present,
    };
    judge(
        grants,
        &module,
        (&authors, Some("deployer-1")),
        Some(&ceilings.1),
        &act,
    )
    .map(|_| ())
}

fn unattended() -> (AutomationCeiling, AutomationCeiling) {
    (
        AutomationCeiling::UnattendedDerived,
        AutomationCeiling::UnattendedDerived,
    )
}

fn code(grants: &[AutomationGrant]) -> Option<&'static str> {
    judged(
        grants,
        &unattended(),
        Some(&ActionClass::Score),
        &ValueState::Present,
        true,
    )
    .err()
    .map(Refusal::code)
}

#[test]
fn a_present_score_under_a_bound_grant_acts() {
    assert_eq!(None, code(&[grant(|_| {})]));
}

#[test]
fn a_kind_refuses_every_other_class() {
    let refused = judged(
        &[grant(|_| {})],
        &unattended(),
        Some(&ActionClass::ObservationNote),
        &ValueState::Present,
        true,
    );
    assert_eq!(Err(Refusal::Core(CoreRefusal::Kind)), refused);
    assert_eq!("A-KIND", CoreRefusal::Kind.code());
    let unclassed = judged(
        &[grant(|_| {})],
        &unattended(),
        None,
        &ValueState::Present,
        true,
    );
    assert_eq!(
        Err(Refusal::Core(CoreRefusal::Kind)),
        unclassed,
        "an output with no class is an observation_note"
    );
}

#[test]
fn a_ceiling_refuses_a_proposal_ceiling_of_the_module_or_the_deployment() {
    for ceilings in [
        (
            AutomationCeiling::Proposal,
            AutomationCeiling::UnattendedDerived,
        ),
        (
            AutomationCeiling::UnattendedDerived,
            AutomationCeiling::Proposal,
        ),
    ] {
        let refused = judged(
            &[grant(|_| {})],
            &ceilings,
            Some(&ActionClass::Score),
            &ValueState::Present,
            true,
        );
        assert_eq!(Err(Refusal::Core(CoreRefusal::Ceiling)), refused);
    }
}

#[test]
fn a_no_grant_refuses_an_output_no_grant_names() {
    assert_eq!(Some("A-NO-GRANT"), code(&[]));
    assert_eq!(
        Some("A-NO-GRANT"),
        code(&[grant(|g| g["outputs"] = json!(["other"]))])
    );
}

#[test]
fn a_grant_binding_refuses_another_module_digest_or_template() {
    assert_eq!(
        Some("A-GRANT-BINDING"),
        code(&[grant(
            |g| g["module"]["value"] = json!("org.example::stroke_score.v1.0.1")
        )])
    );
    assert_eq!(
        Some("A-GRANT-BINDING"),
        code(&[grant(
            |g| g["module_digest"]["value"] = json!("cc".repeat(32))
        )])
    );
    assert_eq!(
        Some("A-GRANT-BINDING"),
        code(&[grant(
            |g| g["template_digests"][0]["value"] = json!("cc".repeat(32))
        )])
    );
}

#[test]
fn a_grant_withdrawn_refuses_a_withdrawn_grant() {
    assert_eq!(
        Some("A-GRANT-WITHDRAWN"),
        code(&[grant(|g| {
            g["withdrawn"] = json!({"_type": "Iso8601_date_time", "value": "2026-12-05T09:00:00Z"});
        })])
    );
}

#[test]
fn a_grant_basis_refuses_a_missing_basis_or_a_dependent_approver() {
    for change in [
        |g: &mut serde_json::Value| g["approver"] = json!(""),
        |g: &mut serde_json::Value| g["approver"] = json!("author-1"),
        |g: &mut serde_json::Value| g["approver"] = json!("deployer-1"),
        |g: &mut serde_json::Value| g["measures_reference"] = json!(" "),
        |g: &mut serde_json::Value| g["impact_assessment_reference"] = json!(""),
    ] {
        assert_eq!(Some("A-GRANT-BASIS"), code(&[grant(change)]));
    }
}

#[test]
fn a_bound_grant_beside_a_lapsed_one_acts() {
    let lapsed = grant(|g| g["module_digest"]["value"] = json!("cc".repeat(32)));
    assert_eq!(None, code(&[lapsed, grant(|_| {})]));
}

#[test]
fn a_value_refuses_an_absent_or_unknown_value() {
    for value in [ValueState::Absent, ValueState::Unknown] {
        let refused = judged(
            &[grant(|_| {})],
            &unattended(),
            Some(&ActionClass::Score),
            &value,
            true,
        );
        assert_eq!(Err(Refusal::Core(CoreRefusal::Value)), refused);
    }
}

#[test]
fn a_inputs_refuses_when_an_input_was_not_read_present() {
    let refused = judged(
        &[grant(|_| {})],
        &unattended(),
        Some(&ActionClass::Score),
        &ValueState::Present,
        false,
    );
    assert_eq!(Err(Refusal::Core(CoreRefusal::Inputs)), refused);
}

// NOTE: CDS 3.0.0 draft master13: the profile's grant codes each refine A-NOT-AUTHORISED.
#[test]
fn every_grant_code_refines_a_not_authorised_and_the_core_judge_names_it() {
    for grants in [
        vec![],
        vec![grant(
            |g| {
                g["withdrawn"] =
                    json!({"_type": "Iso8601_date_time", "value": "2026-12-05T09:00:00Z"})
            },
        )],
    ] {
        let refused = judged(
            &grants,
            &unattended(),
            Some(&ActionClass::Score),
            &ValueState::Present,
            true,
        )
        .unwrap_err();
        assert_eq!(CoreRefusal::NotAuthorised, refused.core());
    }
    let id = ModuleId {
        value: MODULE.to_owned(),
    };
    let digests = [digest("aa")];
    let pins = [Some(digest("bb"))];
    let module = Module {
        id: &id,
        digests: &digests,
        template_pins: &pins,
        ceiling: Some(&AutomationCeiling::UnattendedDerived),
    };
    let act = Act {
        output: "score",
        class: Some(&ActionClass::Score),
        value: &ValueState::Present,
        inputs_present: true,
    };
    let other = grant(|g| g["outputs"] = json!(["other"]));
    let refused = unattended::judge(
        &module,
        Some(&AutomationCeiling::UnattendedDerived),
        &[other.authorisation()],
        &act,
    )
    .unwrap_err();
    assert_eq!("A-NOT-AUTHORISED", refused.code());
    let held = grant(|_| {});
    assert!(
        unattended::judge(
            &module,
            Some(&AutomationCeiling::UnattendedDerived),
            &[held.authorisation()],
            &act,
        )
        .is_ok()
    );
}
