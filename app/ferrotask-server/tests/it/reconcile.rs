// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's reconciliation jobs (`docs/architecture.md` section
//! 8.5): its own CDR client identity asks for the existence-check scope
//! only, authenticated with a client assertion, and the decisions refuse an
//! empty CDR reference, reason or decider.

use std::collections::BTreeMap;

use ferrohealth_smart::client::ClientAuth;
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_server::config::Config;
use ferrotask_server::config::credentials::EXISTENCE_SCOPE;
use ferrotask_server::config::error::Error;

use crate::support::{file, job};

/// A store URL that verifies the server, never reached by these tests.
const STORE: &str =
    "[store]\nurl = \"postgres://app:pw@localhost:1/ferrotask?sslmode=verify-full\"\n";

/// The `[credentials.privacy_cdr]` table over a generated key and root.
fn table(endpoint: &str, key: &str, roots: &str) -> String {
    format!(
        "profile = \"development\"\n{STORE}[credentials.privacy_cdr]\n{endpoint}\nclient_id = \"ferrotask-privacy\"\n\
         assertion_key_file = \"{key}\"\ncdr_trust_roots_file = \"{roots}\"\n"
    )
}

/// A generated private key and a certificate, each as a PEM file.
fn material() -> (tempfile::NamedTempFile, tempfile::NamedTempFile) {
    let generated = rcgen::generate_simple_self_signed(vec!["cdr.example".to_owned()]).unwrap();
    (
        file(&generated.signing_key.serialize_pem()),
        file(&generated.cert.pem()),
    )
}

#[test]
fn the_privacy_identity_asks_for_the_existence_scope_only_with_a_client_assertion() {
    let (key, roots) = material();
    let text = table(
        "token_endpoint = \"https://auth.example/token\"",
        &key.path().display().to_string(),
        &roots.path().display().to_string(),
    );
    let settings = Config::from_sources(Some(&text), &BTreeMap::new())
        .unwrap()
        .resolve()
        .unwrap();
    let identity = settings.credentials.privacy_cdr.expect("configured");
    assert_eq!(
        identity.grant.scope,
        Some(ScopeSet::parse(EXISTENCE_SCOPE).unwrap())
    );
    assert_eq!(EXISTENCE_SCOPE, "__ferroehr.ehr_existence");
    assert!(matches!(
        identity.grant.client_auth,
        ClientAuth::PrivateKeyJwt
    ));
    assert!(identity.grant.client_secret.is_none());
    assert!(identity.grant.assertion_keys.is_some());
    assert!(!identity.roots.is_empty());
}

#[test]
fn the_privacy_identity_refuses_an_unsafe_or_ambiguous_endpoint_and_unreadable_material() {
    let (key, roots) = material();
    let key = key.path().display().to_string();
    let roots = roots.path().display().to_string();
    let refused = |endpoint: &str, key: &str, roots: &str| {
        Config::from_sources(Some(&table(endpoint, key, roots)), &BTreeMap::new())
            .unwrap()
            .resolve()
            .unwrap_err()
    };
    let plain = refused(
        "token_endpoint = \"http://auth.example/token\"",
        &key,
        &roots,
    );
    assert!(
        matches!(&plain, Error::Value { key, .. } if key == "credentials.privacy_cdr.token_endpoint"),
        "{plain}"
    );
    let both = refused(
        "issuer = \"https://auth.example\"\ntoken_endpoint = \"https://auth.example/token\"",
        &key,
        &roots,
    );
    assert!(
        matches!(&both, Error::Value { key, .. } if key == "credentials.privacy_cdr.issuer"),
        "{both}"
    );
    let not_a_key = refused("issuer = \"https://auth.example\"", &roots, &roots);
    assert!(
        matches!(&not_a_key, Error::Value { key, .. } if key == "credentials.privacy_cdr.assertion_key_file"),
        "{not_a_key}"
    );
    let not_roots = refused("issuer = \"https://auth.example\"", &key, &key);
    assert!(
        matches!(&not_roots, Error::Value { key, .. } if key == "credentials.privacy_cdr.cdr_trust_roots_file"),
        "{not_roots}"
    );
}

#[test]
fn a_decision_refuses_an_empty_reference_reason_or_decider() {
    let config = file(&format!("profile = \"development\"\n{STORE}"));
    for (args, flag) in [
        (
            &[
                "erasure",
                "confirm",
                "7",
                "--cdr-reference",
                " ",
                "--by",
                "privacy-officer",
            ][..],
            "--cdr-reference",
        ),
        (
            &[
                "erasure",
                "confirm",
                "7",
                "--cdr-reference",
                "ref-1",
                "--by",
                "",
            ][..],
            "--by",
        ),
        (
            &[
                "erasure",
                "dismiss",
                "7",
                "--reason",
                "",
                "--by",
                "privacy-officer",
            ][..],
            "--reason",
        ),
    ] {
        let output = job(config.path(), args);
        assert_eq!(Some(78), output.status.code(), "{args:?}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(flag), "{flag} is named: {stderr}");
    }
    let missing = job(
        config.path(),
        &["erasure", "confirm", "7", "--by", "privacy-officer"],
    );
    assert_eq!(
        Some(2),
        missing.status.code(),
        "a confirm needs --cdr-reference"
    );
}
