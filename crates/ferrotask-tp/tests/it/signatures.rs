// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Rule D9's signature checks: a published definition loads only when one
//! of its signatures verifies under a key the deployment trusts, and each
//! signature of one that does not is refused with the CDS load code of the
//! first check it fails (PROC 2.0.0 draft, "Approval and publication"; CDS
//! 3.0.0 draft, master12, Digests and signatures, and master13).

use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::refusal::Rule;
use serde_json::json;

use ferrotask_cds::trust::Keyring;

use crate::support::{Modules, published, validate, validate_in};

/// The one refusal `found` holds, which must be the signature check `code`
/// of rule D9 at the first signature.
fn assert_signature_refused(found: Result<(), LoadError>, code: &str) {
    let Err(LoadError::Refused(found)) = found else {
        panic!("expected refusals, got {found:?}");
    };
    assert_eq!(found.len(), 1, "one refusal: {found:#?}");
    let refusal = &found[0];
    assert_eq!(Rule::D9, refusal.rule(), "the rule: {refusal}");
    assert_eq!(code, refusal.code(), "the code: {refusal}");
    assert_eq!(
        "/authentication/signatures/0", refusal.path,
        "the path: {refusal}"
    );
}

// NOTE: PROC 2.0.0 draft, "Approval and publication" and D9; CDS 3.0.0 draft, master12: a published definition's signature verifies under a trusted key.
#[test]
fn d9_a_published_definition_signed_by_a_trusted_key_loads() {
    validate(&published()).expect("the signature verifies");
}

#[test]
fn d9_a_signer_the_deployment_does_not_trust_is_refused_with_l_signature_signer() {
    let document = published();
    assert_signature_refused(
        validate_in(
            &Library::default(),
            &Keyring::default(),
            &Modules::example(),
            &document,
        ),
        "L-SIGNATURE-SIGNER",
    );
}

#[test]
fn d9_a_value_that_is_no_signature_of_its_format_is_refused_with_l_signature_form() {
    let mut document = published();
    document["authentication"]["signatures"][0]["value"] = "not a signature".into();
    assert_signature_refused(validate(&document), "L-SIGNATURE-FORM");
}

#[test]
fn d9_a_signature_over_another_digest_is_refused_with_l_signature() {
    let mut document = published();
    let other = crate::support::SIGNER
        .jws(b"another definition's canonical form")
        .unwrap();
    document["authentication"]["signatures"][0]["value"] = other.into();
    assert_signature_refused(validate(&document), "L-SIGNATURE");
}

#[test]
fn d9_one_verifying_signature_among_others_loads() {
    let mut document = published();
    let good = document["authentication"]["signatures"][0].clone();
    let mut bad = good.clone();
    bad["value"] = "not a signature".into();
    document["authentication"]["signatures"] = json!([bad, good]);
    validate(&document).expect("one signature verifies");
}
