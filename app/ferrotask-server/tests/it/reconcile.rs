// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's reconciliation jobs (`docs/architecture.md` section
//! 8.5): its own CDR client identity asks for the existence-check scope
//! only, authenticated with a client assertion, and the decisions refuse an
//! empty CDR reference, reason or decider. Beside it, the token exchange's
//! table authenticates as the service identity and takes no scope.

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
/// The `[audit]` table every configuration with a CDR identity needs.
const AUDIT: &str = "[audit]\nspool_dir = \"/nonexistent/ferrotask-audit\"\n\
                     [audit.endpoint]\nurl = \"https://arr.example/fhir\"\n";

fn table(endpoint: &str, key: &str, roots: &str) -> String {
    format!(
        "profile = \"development\"\n{AUDIT}{STORE}[credentials.privacy_cdr]\n{endpoint}\nclient_id = \"ferrotask-privacy\"\n\
         assertion_key_file = \"{key}\"\ncdr_trust_roots_file = \"{roots}\"\n"
    )
}

/// A generated ML-DSA-65 client assertion key and a CDR root certificate,
/// each as a PEM file.
fn material() -> (tempfile::NamedTempFile, tempfile::NamedTempFile) {
    let generated = rcgen::generate_simple_self_signed(vec!["cdr.example".to_owned()]).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65).unwrap();
    (file(&key.serialize_pem()), file(&generated.cert.pem()))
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
    assert!(!identity.mutual_tls, "no client certificate is configured");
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

/// The `[credentials.service_cdr]` table over `key` and `roots`, and an
/// `[credentials.onward]` table with `extra` lines.
fn onward_table(key: &str, roots: &str, service: bool, extra: &str) -> String {
    let service = if service {
        format!(
            "[credentials.service_cdr]\ntoken_endpoint = \"https://auth.example/token\"\n\
             client_id = \"ferrotask\"\nassertion_key_file = \"{key}\"\ncdr_trust_roots_file = \"{roots}\"\n"
        )
    } else {
        String::new()
    };
    format!(
        "profile = \"development\"\n{AUDIT}{STORE}{service}[credentials.onward]\n\
         issuer = \"https://auth.example\"\ntoken_endpoint = \"https://auth.example/token\"\n\
         audiences = [\"https://cdr.example\"]\n{extra}[credentials.onward.profile]\n\
         max_onward_lifetime = \"10min\"\n"
    )
}

/// Resolves `text`.
fn resolved(text: &str) -> Result<ferrotask_server::config::Settings, Error> {
    Config::from_sources(Some(text), &BTreeMap::new())
        .unwrap()
        .resolve()
}

#[test]
fn the_token_exchange_authenticates_as_the_service_identity_and_takes_no_scope() {
    let (key, roots) = material();
    let (key, roots) = (
        key.path().display().to_string(),
        roots.path().display().to_string(),
    );
    let settings = resolved(&onward_table(&key, &roots, true, "")).unwrap();
    let onward = settings.credentials.onward.expect("configured");
    assert_eq!("https://auth.example", onward.issuer);
    assert_eq!(
        None,
        onward.lane.target.scope(),
        "the ceiling is a runtime setting"
    );
    assert_eq!(["https://cdr.example"], onward.lane.target.audiences());
    let alone = resolved(&onward_table(&key, &roots, false, "")).unwrap_err();
    assert!(
        matches!(&alone, Error::Value { key, .. } if key == "credentials.onward.issuer"),
        "{alone:?}"
    );
    let scoped =
        resolved(&onward_table(&key, &roots, true, "scope = \"user/*.rs\"\n")).unwrap_err();
    assert!(
        matches!(&scoped, Error::Value { key, .. } if key == "credentials.onward.scope"),
        "{scoped:?}"
    );
}

/// The `[credentials.service_cdr]` table over `key` and `roots` with
/// `extra` lines.
fn service_table(key: &str, roots: &str, extra: &str) -> String {
    format!(
        "profile = \"development\"\n{AUDIT}{STORE}[credentials.service_cdr]\n\
         token_endpoint = \"https://auth.example/token\"\nclient_id = \"ferrotask\"\n\
         assertion_key_file = \"{key}\"\ncdr_trust_roots_file = \"{roots}\"\n{extra}"
    )
}

#[test]
fn a_classical_client_assertion_key_stops_config_check_for_both_identities() {
    let (_, roots) = material();
    let roots = roots.path().display().to_string();
    let classical = file(&rcgen::KeyPair::generate().unwrap().serialize_pem());
    let classical = classical.path().display().to_string();
    let service = resolved(&service_table(&classical, &roots, "")).unwrap_err();
    assert!(
        matches!(&service, Error::Value { key, rule } if key == "credentials.service_cdr.assertion_key_file" && rule.contains("ML-DSA-65")),
        "{service:?}"
    );
    let privacy = resolved(&table(
        "token_endpoint = \"https://auth.example/token\"",
        &classical,
        &roots,
    ))
    .unwrap_err();
    assert!(
        matches!(&privacy, Error::Value { key, .. } if key == "credentials.privacy_cdr.assertion_key_file"),
        "{privacy:?}"
    );
}

#[test]
fn the_service_identity_takes_no_client_secret() {
    let (key, roots) = material();
    let text = service_table(
        &key.path().display().to_string(),
        &roots.path().display().to_string(),
        "client_secret = \"shared\"\n",
    );
    let refused = Config::from_sources(Some(&text), &BTreeMap::new())
        .expect_err("a client secret is no key of the table");
    assert!(refused.to_string().contains("client_secret"), "{refused}");
}

#[test]
fn a_client_certificate_binds_the_service_identity_to_mutual_tls() {
    use ferrohealth_smart::client::binding::TokenBinding;

    let (key, roots) = material();
    let (key, roots) = (
        key.path().display().to_string(),
        roots.path().display().to_string(),
    );
    let client_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65).unwrap();
    let certificate = rcgen::CertificateParams::new(vec!["ferrotask.example".to_owned()])
        .unwrap()
        .self_signed(&client_key)
        .unwrap();
    let certificate_file = file(&certificate.pem());
    let key_file = file(&client_key.serialize_pem());
    let extra = format!(
        "client_certificate_file = \"{}\"\nclient_key_file = \"{}\"\n",
        certificate_file.path().display(),
        key_file.path().display()
    );
    let settings = resolved(&service_table(&key, &roots, &extra)).unwrap();
    let identity = settings.credentials.service_cdr.expect("configured");
    assert!(identity.mutual_tls);
    assert!(matches!(
        identity.grant.token_binding,
        Some(TokenBinding::Certificate)
    ));
    assert!(identity.grant.tls.presents_identity());
    assert!(matches!(
        identity.grant.client_auth,
        ClientAuth::PrivateKeyJwt
    ));
    let half = format!(
        "client_certificate_file = \"{}\"\n",
        certificate_file.path().display()
    );
    let refused = resolved(&service_table(&key, &roots, &half)).unwrap_err();
    assert!(
        matches!(&refused, Error::Value { key, .. } if key == "credentials.service_cdr.client_certificate_file"),
        "{refused:?}"
    );
}

#[test]
fn a_cdr_identity_without_the_access_record_lane_is_refused() {
    let (key, roots) = material();
    let (key, roots) = (
        key.path().display().to_string(),
        roots.path().display().to_string(),
    );
    for (text, identity) in [
        (service_table(&key, &roots, ""), "credentials.service_cdr"),
        (
            table(
                "token_endpoint = \"https://auth.example/token\"",
                &key,
                &roots,
            ),
            "credentials.privacy_cdr",
        ),
    ] {
        let refused = resolved(&text.replace(AUDIT, "")).unwrap_err();
        assert!(
            matches!(&refused, Error::Needs { key, needs } if key == identity && needs == "audit"),
            "{refused:?}"
        );
    }
}
