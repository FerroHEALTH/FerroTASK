// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Reading a publication key and a trusted key file, and every refusal of
//! either, none of which renders the key material.

use std::path::PathBuf;

use aws_lc_rs::signature::Ed25519KeyPair;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::Profile;
use ferrotask_server::config::keys::{ArtefactTrustSection, KeysSection};
use ferrotask_server::publication::{PublicationKey, SignError};
use pgp::types::Password;
use tempfile::TempDir;

use super::{KID, SIGNER, openpgp, pem};

/// The text of `error` and every cause, with its `Debug` form.
fn rendered(error: &SignError) -> String {
    let mut text = format!("{error:?}");
    let mut cause: Option<&dyn std::error::Error> = Some(error);
    while let Some(error) = cause {
        text.push_str(&error.to_string());
        cause = error.source();
    }
    text
}

#[test]
fn a_key_file_that_does_not_read_is_refused() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("absent.asc");
    assert!(matches!(
        PublicationKey::openpgp(&missing, None),
        Err(SignError::KeyFile(_))
    ));
    assert!(matches!(
        PublicationKey::jws(&missing, KID.to_owned()),
        Err(SignError::KeyFile(_))
    ));
}

#[test]
fn a_key_file_holding_no_key_is_refused_without_its_content() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("garbage.key");
    let content = "case-key-material-7f3a9c";
    std::fs::write(&path, content).unwrap();
    let error = PublicationKey::openpgp(&path, None).unwrap_err();
    assert!(matches!(error, SignError::OpenPgpKey(_)), "{error}");
    assert!(!rendered(&error).contains(content), "{}", rendered(&error));
    let error = PublicationKey::jws(&path, KID.to_owned()).unwrap_err();
    assert!(matches!(error, SignError::JwsKey(_)), "{error}");
    assert!(!rendered(&error).contains(content));
}

#[test]
fn a_locked_key_with_another_password_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut generated = Key::generate(&["Case publication signer"]).unwrap();
    generated
        .lock(&Password::from("case-password-one"))
        .unwrap();
    let path = dir.path().join("locked.asc");
    std::fs::write(
        &path,
        encode(&[generated.signed().clone()], Encoding::Armored).unwrap(),
    )
    .unwrap();
    let password = dir.path().join("password");
    std::fs::write(&password, "case-password-two").unwrap();
    let error = PublicationKey::openpgp(&path, Some(&password)).unwrap_err();
    assert!(matches!(error, SignError::Locked(_)), "{error}");
    assert!(!rendered(&error).contains("case-password"));
    std::fs::write(&password, "case-password-one\n").unwrap();
    assert!(PublicationKey::openpgp(&path, Some(&password)).is_ok());
}

// NOTE: docs/architecture.md section 26.4: an artefact signature is ML-DSA, so a classical key is refused.
#[test]
fn a_classical_jws_key_is_refused() {
    let dir = TempDir::new().unwrap();
    let rng = aws_lc_rs::rand::SystemRandom::new();
    let der = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let path = dir.path().join("ed25519.pem");
    std::fs::write(&path, pem(der.as_ref())).unwrap();
    assert!(matches!(
        PublicationKey::jws(&path, KID.to_owned()),
        Err(SignError::NotMlDsa)
    ));
}

#[test]
fn the_key_debug_form_names_its_format_alone() {
    let dir = TempDir::new().unwrap();
    let key = openpgp(&dir);
    assert_eq!(
        "PublicationKey { format: \"openpgp\", .. }",
        format!("{:?}", key.key)
    );
}

#[test]
fn a_trust_file_that_is_no_key_stops_the_configuration() {
    let dir = TempDir::new().unwrap();
    let file: PathBuf = dir.path().join("trusted.key");
    std::fs::write(&file, "no key").unwrap();
    let resolved = KeysSection {
        artefact_trust: vec![ArtefactTrustSection {
            namespace: SIGNER.to_owned(),
            file,
        }],
        ..KeysSection::default()
    }
    .resolve(Profile::Development);
    assert!(resolved.is_err());
}
