// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A published module's authentication (CDS 3.0.0 draft, master12, Digests
//! and signatures): its digest over the canonical form, and an `openpgp` or
//! `jws` signature that verifies under a key the deployment trusts for the
//! signer's namespace. A module none of whose signatures verifies is
//! refused at each signature with `L-SIGNATURE-SIGNER`, `L-SIGNATURE-FORM`
//! or `L-SIGNATURE`, the code of the first check it fails (master13).

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use aws_lc_rs::signature::{KeyPair as _, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_openpgp_pq::mode::Mode;
use ferrotask_cds::refusal::LoadCode;
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::trust::{Keyring, MlDsa, TrustedKey};
use ferrotask_tp::canonical::{DigestAlgorithm, artefact_bytes};
use serde_json::{Value, json};

use crate::fixture::{example, load_into};
use crate::refusals::published;

/// The example as a published module, its template pinned with the digest of
/// the bytes the fixture CDR serves.
fn publishable() -> Value {
    let mut module = example();
    published(&mut module);
    let template = std::fs::read(format!(
        "{}/tests/fixtures/templates/stroke_risk_score.opt",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture");
    module["dependencies"]["artefacts"][1]["digest"] = json!({"_type": "CONTENT_DIGEST", "algorithm": "sha3-512", "value": DigestAlgorithm::Sha3_512.hex(&template)});
    module
}

/// Adds the authentication with the module's digest and `signature`.
fn authenticate(module: &mut Value, signature: &Value) {
    let canonical = artefact_bytes(module).expect("integers only");
    let digest = json!({"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": DigestAlgorithm::Sha256.hex(&canonical)});
    module["authentication"] = json!({
        "_type": "ARTEFACT_AUTHENTICATION",
        "digest": digest,
        "signatures": [signature],
        "approvals": [{
            "_type": "ARTEFACT_APPROVAL",
            "approver": "Example Clinical Content Board",
            "approved": {"_type": "Iso8601_date_time", "value": "2027-01-01T09:00:00Z"},
            "digest": digest
        }]
    });
}

fn signature(format: &str, key_id: &str, value: &str) -> Value {
    json!({
        "_type": "ARTEFACT_SIGNATURE",
        "format": format,
        "signer": "org.example",
        "key_id": key_id,
        "created": {"_type": "Iso8601_date_time", "value": "2027-01-01T10:00:00Z"},
        "value": value
    })
}

fn load(module: &Value, keyring: &Keyring) -> Result<(), LoadFailure> {
    load_into(&mut ModuleSet::default(), module, keyring)
}

fn refused_with(result: Result<(), LoadFailure>, code: LoadCode) -> bool {
    matches!(result, Err(LoadFailure::Refused(error)) if error.refusals().iter().any(|r| r.code == code && r.pointer == "/authentication/signatures/0"))
}

#[test]
fn an_openpgp_signature_verifies_only_under_a_trusted_key() {
    let mut module = publishable();
    let canonical = artefact_bytes(&module).expect("integers only");
    let key = Key::generate(&["Example Clinical Content <content@example.org>"]).expect("a key");
    let signer = key
        .unlock(&pgp::types::Password::empty())
        .expect("unlocked");
    let packet = signer
        .sign(canonical.as_slice(), Mode::Binary)
        .expect("signed");
    let bytes = encode(&[packet], Encoding::Binary).expect("encoded");
    let fingerprint = hex::encode(key.fingerprint().as_bytes());
    authenticate(
        &mut module,
        &signature("openpgp", &fingerprint, &STANDARD.encode(bytes)),
    );

    let trusted = Keyring::default().with_key(
        "org.example",
        TrustedKey::OpenPgp(Box::new(key.certificate().clone())),
    );
    load(&module, &trusted).expect("a trusted signature loads");
    assert!(refused_with(
        load(&module, &Keyring::default()),
        LoadCode::SignatureSigner
    ));
    let elsewhere = Keyring::default().with_key(
        "org.other",
        TrustedKey::OpenPgp(Box::new(key.certificate().clone())),
    );
    assert!(refused_with(
        load(&module, &elsewhere),
        LoadCode::SignatureSigner
    ));
}

#[test]
fn a_detached_unencoded_jws_verifies_under_its_kid() {
    let mut module = publishable();
    let canonical = artefact_bytes(&module).expect("integers only");
    let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).expect("a key");
    let header = URL_SAFE_NO_PAD
        .encode(br#"{"alg":"ML-DSA-65","kid":"content-2027","b64":false,"crit":["b64"]}"#);
    let mut input = header.as_bytes().to_vec();
    input.push(b'.');
    input.extend_from_slice(&canonical);
    let mut raw = vec![0; ML_DSA_65_SIGNING.signature_len()];
    let length = pair.sign(&input, &mut raw).expect("signed");
    raw.truncate(length);
    let jws = format!("{header}..{}", URL_SAFE_NO_PAD.encode(&raw));
    authenticate(&mut module, &signature("jws", "content-2027", &jws));

    let public = pair.public_key().as_ref().to_vec();
    let trusted = |kid: &str| {
        Keyring::default().with_key(
            "org.example",
            TrustedKey::Jws {
                kid: kid.to_owned(),
                algorithm: MlDsa::MlDsa65,
                public: public.clone(),
            },
        )
    };
    load(&module, &trusted("content-2027")).expect("a trusted signature loads");
    assert!(refused_with(
        load(&module, &trusted("content-2026")),
        LoadCode::SignatureSigner
    ));
}

#[test]
fn a_signature_over_other_bytes_does_not_verify() {
    let mut module = publishable();
    let key = Key::generate(&["Example <content@example.org>"]).expect("a key");
    let signer = key
        .unlock(&pgp::types::Password::empty())
        .expect("unlocked");
    let packet = signer
        .sign(&b"another module"[..], Mode::Binary)
        .expect("signed");
    let bytes = encode(&[packet], Encoding::Binary).expect("encoded");
    authenticate(
        &mut module,
        &signature(
            "openpgp",
            &hex::encode(key.fingerprint().as_bytes()),
            &STANDARD.encode(bytes),
        ),
    );
    let trusted = Keyring::default().with_key(
        "org.example",
        TrustedKey::OpenPgp(Box::new(key.certificate().clone())),
    );
    assert!(refused_with(load(&module, &trusted), LoadCode::Signature));
}

#[test]
fn a_value_by_a_trusted_key_that_is_no_openpgp_signature_is_refused_with_l_signature_form() {
    let mut module = publishable();
    let key = Key::generate(&["Example <content@example.org>"]).expect("a key");
    authenticate(
        &mut module,
        &signature(
            "openpgp",
            &hex::encode(key.fingerprint().as_bytes()),
            &STANDARD.encode(b"no signature packet"),
        ),
    );
    let trusted = Keyring::default().with_key(
        "org.example",
        TrustedKey::OpenPgp(Box::new(key.certificate().clone())),
    );
    assert!(refused_with(
        load(&module, &trusted),
        LoadCode::SignatureForm
    ));
}

/// The example as a published module signed with a key generated for the
/// case, and the keyring that trusts it.
pub(crate) fn signed_published() -> (Value, Keyring) {
    let mut module = publishable();
    let canonical = artefact_bytes(&module).expect("integers only");
    let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).expect("a key");
    let header = URL_SAFE_NO_PAD
        .encode(br#"{"alg":"ML-DSA-65","kid":"content-2027","b64":false,"crit":["b64"]}"#);
    let mut input = header.as_bytes().to_vec();
    input.push(b'.');
    input.extend_from_slice(&canonical);
    let mut raw = vec![0; ML_DSA_65_SIGNING.signature_len()];
    let length = pair.sign(&input, &mut raw).expect("signed");
    raw.truncate(length);
    let jws = format!("{header}..{}", URL_SAFE_NO_PAD.encode(&raw));
    authenticate(&mut module, &signature("jws", "content-2027", &jws));
    let keyring = Keyring::default().with_key(
        "org.example",
        TrustedKey::Jws {
            kid: "content-2027".to_owned(),
            algorithm: MlDsa::MlDsa65,
            public: pair.public_key().as_ref().to_vec(),
        },
    );
    (module, keyring)
}
