// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The anchor key and the certificates the verify step reads
//! (`docs/architecture.md` sections 8.5 and 26.4): a classical key or
//! certificate is refused, so it stops `config check` and the start, and a
//! classical signature does not verify.

use std::collections::BTreeMap;

use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::Config;
use ferrotask_server::config::error::Error;
use ferrotask_server::config::keys::{AnchorCertificates, AnchorKey};
use ferrotask_store::anchor::RecordSigner as _;
use ferrotask_store::verify::RecordVerifier as _;
use pgp::composed::{
    ArmorOptions, DetachedSignature, KeyType, SecretKeyParamsBuilder, SignedPublicKey,
    SignedSecretKey,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::{KeyDetails as _, KeyVersion, Password};
use rand::rngs::OsRng;

use crate::support::file;

/// A version 6 Ed25519 key, the classical key RFC 9580 defines.
fn classical() -> SignedSecretKey {
    classical_of(KeyType::Ed25519)
}

/// A version 6 signing key of the classical `key_type`.
fn classical_of(key_type: KeyType) -> SignedSecretKey {
    SecretKeyParamsBuilder::default()
        .version(KeyVersion::V6)
        .key_type(key_type)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id("Classical anchor key".into())
        .build()
        .unwrap()
        .generate(OsRng)
        .unwrap()
}

fn resolve(keys: &str) -> Result<(), Error> {
    let config = Config::from_sources(Some(&format!("[keys]\n{keys}")), &BTreeMap::new()).unwrap();
    config.keys.resolve(config.profile).map(|_| ())
}

#[test]
fn a_classical_anchor_key_is_refused() {
    let key = file(
        &classical()
            .to_armored_string(ArmorOptions::default())
            .unwrap(),
    );
    let refused = resolve(&format!("anchor_file = \"{}\"\n", key.path().display())).unwrap_err();
    assert!(
        matches!(&refused, Error::AnchorKey { key, .. } if key == "keys.anchor_file"),
        "{refused:?}"
    );
}

#[test]
fn a_classical_anchor_certificate_is_refused() {
    let certificate = file(
        &SignedPublicKey::from(classical())
            .to_armored_string(ArmorOptions::default())
            .unwrap(),
    );
    let refused = resolve(&format!(
        "anchor_certificate_files = [\"{}\"]\n",
        certificate.path().display()
    ))
    .unwrap_err();
    assert!(
        matches!(&refused, Error::AnchorKey { key, .. } if key == "keys.anchor_certificate_files.0"),
        "{refused:?}"
    );
}

#[test]
fn a_composite_anchor_key_resolves_with_its_certificate_and_its_retired_ones() {
    let current = Key::generate(&["FerroTASK anchor key"]).unwrap();
    let retired = Key::generate(&["FerroTASK retired anchor key"]).unwrap();
    let current_file = file(
        &String::from_utf8(encode(&[current.signed().clone()], Encoding::Armored).unwrap())
            .unwrap(),
    );
    let retired_file = file(
        &String::from_utf8(
            encode(&[retired.certificate().signed().clone()], Encoding::Armored).unwrap(),
        )
        .unwrap(),
    );
    let config = Config::from_sources(
        Some(&format!(
            "[keys]\nanchor_file = \"{}\"\nanchor_certificate_files = [\"{}\"]\n",
            current_file.path().display(),
            retired_file.path().display()
        )),
        &BTreeMap::new(),
    )
    .unwrap();
    let keys = config.keys.resolve(config.profile).unwrap();
    let anchor = keys.anchor.unwrap();
    let frame = b"a head checkpoint frame";
    let signature = anchor.sign(frame).unwrap();
    assert!(
        keys.anchor_certificates
            .verifies(&anchor.fingerprint(), frame, &signature),
        "the anchor key's own signature verifies"
    );
    let by_retired = AnchorKey::from_key(&retired).unwrap();
    assert!(
        keys.anchor_certificates.verifies(
            &by_retired.fingerprint(),
            frame,
            &by_retired.sign(frame).unwrap()
        ),
        "a retired key's signature verifies"
    );
    assert!(
        !keys
            .anchor_certificates
            .verifies(&anchor.fingerprint(), b"another frame", &signature),
        "a signature over other bytes does not verify"
    );
}

#[test]
fn a_classical_signature_does_not_verify() {
    let key = classical();
    let frame = b"a head checkpoint frame";
    let signature = DetachedSignature::sign_binary_data(
        OsRng,
        &key.primary_key,
        &Password::empty(),
        HashAlgorithm::Sha256,
        &frame[..],
    )
    .unwrap();
    let packet = encode(&[signature], Encoding::Binary).unwrap();
    let composite = Key::generate(&["FerroTASK anchor key"]).unwrap();
    let certificates = AnchorCertificates::new(vec![composite.certificate().clone()]);
    let fingerprint = key.fingerprint();
    assert!(
        !certificates.verifies(fingerprint.as_bytes(), frame, &packet),
        "a classical key's signature verifies under no anchor certificate"
    );
    assert!(
        !certificates.verifies(composite.fingerprint().as_bytes(), frame, &packet),
        "nor under the composite key's fingerprint"
    );
}

/// Asserts that an unencrypted anchor key of `key_type` stops the start.
fn assert_anchor_key_refused(key_type: KeyType) {
    let key = file(
        &classical_of(key_type)
            .to_armored_string(ArmorOptions::default())
            .unwrap(),
    );
    let refused = resolve(&format!("anchor_file = \"{}\"\n", key.path().display())).unwrap_err();
    assert!(
        matches!(&refused, Error::AnchorKey { key, .. } if key == "keys.anchor_file"),
        "{refused:?}"
    );
}

/// Asserts that a signature by a key of `key_type` verifies under no anchor
/// certificate, whatever fingerprint it claims.
fn assert_signature_refused(key_type: KeyType) {
    let key = classical_of(key_type);
    let frame = b"a head checkpoint frame";
    let signature = DetachedSignature::sign_binary_data(
        OsRng,
        &key.primary_key,
        &Password::empty(),
        HashAlgorithm::Sha512,
        &frame[..],
    )
    .unwrap();
    let packet = encode(&[signature], Encoding::Binary).unwrap();
    let composite = Key::generate(&["FerroTASK anchor key"]).unwrap();
    let certificates = AnchorCertificates::new(vec![composite.certificate().clone()]);
    assert!(
        !certificates.verifies(key.fingerprint().as_bytes(), frame, &packet),
        "a classical key's signature verifies under no anchor certificate"
    );
    assert!(
        !certificates.verifies(composite.fingerprint().as_bytes(), frame, &packet),
        "nor under the composite key's fingerprint"
    );
}

#[test]
fn an_rsa_anchor_key_is_refused() {
    assert_anchor_key_refused(KeyType::Rsa(2048));
}

#[test]
fn an_ecdsa_anchor_key_is_refused() {
    assert_anchor_key_refused(KeyType::ECDSA(ECCCurve::P256));
}

#[test]
fn an_ed448_anchor_key_is_refused() {
    assert_anchor_key_refused(KeyType::Ed448);
}

#[test]
fn an_rsa_signature_does_not_verify() {
    assert_signature_refused(KeyType::Rsa(2048));
}

#[test]
fn an_ecdsa_signature_does_not_verify() {
    assert_signature_refused(KeyType::ECDSA(ECCCurve::P256));
}

#[test]
fn an_ed448_signature_does_not_verify() {
    assert_signature_refused(KeyType::Ed448);
}
