// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal certificates and keys of each signing role.

use std::collections::BTreeMap;

use ferrohealth_openpgp_pq::certificate::encode_all;
use ferrohealth_openpgp_pq::encoding::Encoding;
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::Config;
use ferrotask_server::config::error::Error;
use ferrotask_server::config::keys::{CertificatesError, journal_certificates, journal_user_id};
use ferrotask_store::journal::SigningRole;

use crate::support::file;

/// A journal key of `role`, made with the user ID that names it.
fn role_key(role: SigningRole) -> Key {
    Key::generate(&[journal_user_id(role).as_str()]).unwrap()
}

/// The certificates of `keys` in one ASCII-armored file.
fn bundle(keys: &[&Key]) -> tempfile::NamedTempFile {
    let certificates: Vec<_> = keys.iter().map(|key| key.certificate().clone()).collect();
    file(&String::from_utf8(encode_all(&certificates, Encoding::Armored).unwrap()).unwrap())
}

#[test]
fn the_journal_certificates_name_each_role_and_its_retired_keys() {
    let (application, privacy, signer) = (
        role_key(SigningRole::Application),
        role_key(SigningRole::Privacy),
        role_key(SigningRole::Signer),
    );
    let keyring = journal_certificates(bundle(&[&signer, &application, &privacy]).path())
        .expect("one certificate of each role, in any order");
    for (role, key) in [
        (SigningRole::Application, &application),
        (SigningRole::Privacy, &privacy),
        (SigningRole::Signer, &signer),
    ] {
        let fingerprint = key.certificate().fingerprint();
        assert!(
            keyring.certificate(role, fingerprint.as_bytes()).is_some(),
            "{}",
            role.name()
        );
    }
    let missing = journal_certificates(bundle(&[&application, &signer]).path()).unwrap_err();
    assert!(
        matches!(missing, CertificatesError::Missing(SigningRole::Privacy)),
        "{missing:?}"
    );
    let retired = role_key(SigningRole::Privacy);
    let keyring = journal_certificates(bundle(&[&application, &privacy, &signer, &retired]).path())
        .expect("a retired key's certificate stays beside the one in use");
    for key in [&privacy, &retired] {
        let fingerprint = key.certificate().fingerprint();
        assert!(
            keyring
                .certificate(SigningRole::Privacy, fingerprint.as_bytes())
                .is_some()
        );
        assert!(
            keyring
                .certificate(SigningRole::Application, fingerprint.as_bytes())
                .is_none(),
            "a certificate counts for its own role alone"
        );
    }
    let duplicate =
        journal_certificates(bundle(&[&application, &privacy, &signer, &signer]).path())
            .unwrap_err();
    assert!(
        matches!(duplicate, CertificatesError::Duplicate(SigningRole::Signer)),
        "{duplicate:?}"
    );
    let unnamed = Key::generate(&["FerroTASK operator <operator@ferrotask.invalid>"]).unwrap();
    let no_role = journal_certificates(bundle(&[&application, &unnamed, &privacy, &signer]).path())
        .unwrap_err();
    assert!(
        matches!(no_role, CertificatesError::NoRole { index: 1 }),
        "{no_role:?}"
    );
    let both = Key::generate(&[
        journal_user_id(SigningRole::Privacy).as_str(),
        journal_user_id(SigningRole::Signer).as_str(),
    ])
    .unwrap();
    assert!(matches!(
        journal_certificates(bundle(&[&application, &both]).path()).unwrap_err(),
        CertificatesError::NoRole { index: 1 }
    ));
    let one_by_one: String = [&application, &privacy, &signer]
        .iter()
        .map(|key| {
            String::from_utf8(encode_all(&[key.certificate().clone()], Encoding::Armored).unwrap())
                .unwrap()
        })
        .collect();
    journal_certificates(file(&one_by_one).path())
        .expect("certificate files written one after another read whole");
    let not_certificates = file("not an OpenPGP certificate");
    assert!(matches!(
        journal_certificates(not_certificates.path()).unwrap_err(),
        CertificatesError::Certificates(_)
    ));
}

#[test]
fn a_journal_certificates_file_that_does_not_read_stops_the_start() {
    let absent = Config::from_sources(
        Some("[keys]\njournal_certificates_file = \"/no/such/journal-certificates.asc\"\n"),
        &BTreeMap::new(),
    )
    .unwrap();
    let refused = absent.keys.resolve(absent.profile).unwrap_err();
    assert!(
        matches!(
            &refused,
            Error::JournalCertificates(CertificatesError::Unreadable(_))
        ),
        "{refused:?}"
    );
    assert!(
        refused
            .to_string()
            .contains("keys.journal_certificates_file"),
        "{refused}"
    );
}

#[test]
fn a_classical_or_missing_journal_key_is_refused() {
    let not_a_key = file("not an OpenPGP key");
    let config = Config::from_sources(
        Some(&format!(
            "[keys]\njournal_file = \"{}\"\n",
            not_a_key.path().display()
        )),
        &BTreeMap::new(),
    )
    .unwrap();
    let refused = config.keys.resolve(config.profile).unwrap_err();
    assert!(
        matches!(&refused, Error::JournalKey { key, .. } if key == "keys.journal_file"),
        "{refused:?}"
    );
    let missing = Config::from_sources(
        Some(&format!(
            "[keys]\njournal_file = \"{}.absent\"\n",
            not_a_key.path().display()
        )),
        &BTreeMap::new(),
    )
    .unwrap();
    let unread = missing.keys.resolve(missing.profile).unwrap_err();
    assert!(
        matches!(&unread, Error::Secret(_)),
        "a file that does not read is a secret error: {unread:?}"
    );
}
