// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The configuration's refusals, each naming its key and never a value.

use std::collections::BTreeMap;

use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::resource::described::Described;
use ferrotask_server::config::Config;
use ferrotask_server::config::error::Error;

use crate::support::{file, job};

const VERIFIED: &str = "postgres://app:secret@db.example/ferrotask?sslmode=verify-full";

fn resolved(text: &str) -> Result<(), Error> {
    Config::from_sources(Some(text), &BTreeMap::new())?
        .resolve()
        .map(|_| ())
}

#[test]
fn config_check_refuses_an_unknown_key_with_its_path() {
    let config = file(&format!(
        "profile = \"development\"\n[store]\nurl = \"{VERIFIED}\"\nreplicas = 2\n"
    ));
    let output = job(config.path(), &["config", "check"]);
    assert_eq!(Some(78), output.status.code(), "EX_CONFIG");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("store.replicas"),
        "the path is named: {stderr}"
    );
    assert!(!stderr.contains("secret"), "no value is quoted: {stderr}");
}

#[test]
fn config_check_accepts_a_verified_store() {
    let config = file(&format!(
        "profile = \"development\"\n[store]\nurl = \"{VERIFIED}\"\n"
    ));
    let output = job(config.path(), &["config", "check"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("secret"), "the URL is redacted: {stdout}");
}

#[test]
fn a_store_url_that_does_not_verify_is_refused() {
    let refused = resolved(
        "profile = \"development\"\n[store]\nurl = \"postgres://app:secret@localhost/x?sslmode=require\"\n",
    );
    assert!(
        matches!(&refused, Err(Error::Transport { key, .. }) if key == "store.url"),
        "{refused:?}"
    );
    let refused = resolved(&format!(
        "profile = \"development\"\n[store]\nurl = \"{VERIFIED}\"\nowner_url = \"postgres://o:p@localhost/x\"\n"
    ));
    assert!(
        matches!(&refused, Err(Error::Transport { key, .. }) if key == "store.owner_url"),
        "{refused:?}"
    );
}

#[test]
fn production_refuses_an_inline_secret_and_needs_the_store() {
    let refused = resolved(&format!("[store]\nurl = \"{VERIFIED}\"\n"));
    assert!(
        matches!(&refused, Err(Error::InlineSecret { key }) if key == "store.url"),
        "{refused:?}"
    );
    let refused = resolved("");
    assert!(
        matches!(&refused, Err(Error::Missing { key }) if key == "store.url"),
        "{refused:?}"
    );
}

#[test]
fn migrate_needs_the_owner_credential() {
    let config = file(&format!(
        "profile = \"development\"\n[store]\nurl = \"{VERIFIED}\"\n"
    ));
    let output = job(config.path(), &["migrate"]);
    assert_eq!(Some(78), output.status.code());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("store.owner_url is not set"), "{stderr}");
}

#[test]
fn serve_needs_the_journal_certificates() {
    let journal = crate::support::Journal::new();
    let key_line = journal.key_line();
    let journal_file = key_line.lines().next().unwrap();
    let config = file(&format!(
        "profile = \"development\"\n[store]\nurl = \"{VERIFIED}\"\n[keys]\n{journal_file}\n{}",
        journal.sink_table()
    ));
    let output = job(config.path(), &["serve"]);
    assert_eq!(Some(78), output.status.code());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("keys.journal_certificates_file is not set"),
        "{stderr}"
    );
}

#[test]
fn the_journal_certificates_of_three_role_keys_are_written_from_the_keys() {
    use ferrotask_server::config::keys::{journal_certificates, journal_user_id};
    use ferrotask_store::journal::SigningRole;
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    let mut keys = String::new();
    for role in ["application", "privacy", "signer"] {
        let made = Command::new(crate::support::BINARY)
            .args(["keys", "journal-key", "--role", role])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        keys.push_str(&String::from_utf8(made.stdout).unwrap());
    }
    let mut child = Command::new(crate::support::BINARY)
        .args(["keys", "journal-certificates"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(keys.as_bytes())
        .unwrap();
    let written = child.wait_with_output().unwrap();
    assert!(written.status.success(), "{written:?}");
    let certificates = String::from_utf8(written.stdout).unwrap();
    assert!(
        !certificates.contains("PRIVATE KEY"),
        "only the public halves are written"
    );
    let bundle = file(&certificates);
    journal_certificates(bundle.path()).expect("one certificate of each role");
    assert_eq!(
        "FerroTASK signer journal key",
        journal_user_id(SigningRole::Signer)
    );
}

/// Returns the `[auth]` section of `text`, resolved.
fn auth(text: &str) -> Result<ferrotask_server::config::auth::AuthSettings, Error> {
    Config::from_sources(Some(text), &BTreeMap::new())?
        .auth
        .resolve()
}

const ISSUER: &str = "[auth.issuer.main]\nissuer = \"https://as.ferrotask.test\"\n";

#[test]
fn post_quantum_only_is_on_unless_set_and_narrows_an_issuer_to_ml_dsa() {
    let config = Config::from_sources(Some(ISSUER), &BTreeMap::new()).unwrap();
    assert!(config.auth.smart.post_quantum_only, "on by default");
    let text = format!("[auth]\npublic_url = \"https://task.ferrotask.test\"\n{ISSUER}");
    let resolved = auth(&text).unwrap().resolved.unwrap();
    assert_eq!(
        resolved.issuers[0].algorithms,
        [Algorithm::MlDsa44, Algorithm::MlDsa65, Algorithm::MlDsa87]
    );
    assert_eq!(
        resolved.issuers[0].audience,
        ["https://task.ferrotask.test"]
    );
    let text = format!(
        "[auth]\npost_quantum_only = true\n{ISSUER}algorithms = [\"RS256\"]\naudience = [\"x\"]\n"
    );
    let refused = auth(&text);
    assert!(matches!(refused, Err(Error::Auth { .. })), "{refused:?}");
}

#[test]
fn an_auth_section_with_no_issuer_resolves_to_a_surface_that_admits_no_caller() {
    let resolved = auth("[auth]\nadministrator_claim = \"ferrotask-admin\"\n").unwrap();
    assert!(resolved.resolved.is_none());
    assert_eq!(
        resolved.administrator_claim.as_deref(),
        Some("ferrotask-admin")
    );
}

#[test]
fn every_auth_table_ferrotask_never_applies_is_refused_by_its_key() {
    for (text, key) in [
        ("[auth]\nenabled = false\n".to_owned(), "auth.enabled"),
        ("[auth.basic]\n".to_owned(), "auth.basic"),
        ("[auth.dpop]\n".to_owned(), "auth.dpop"),
        (
            format!("{ISSUER}mode = \"introspection\"\n"),
            "auth.issuer.main.mode",
        ),
        (
            "[auth]\npublic_url = \"http://task.ferrotask.test\"\n".to_owned(),
            "auth.public_url",
        ),
    ] {
        let refused = auth(&text);
        assert!(
            matches!(&refused, Err(Error::Value { key: named, .. }) if named == key),
            "{key}: {refused:?}"
        );
    }
}

#[test]
fn an_unknown_auth_key_is_refused_beside_ferrotask_s_own() {
    let refused = Config::from_sources(
        Some("[auth]\nadministrator_claim = \"a\"\nrole_claim = \"b\"\n"),
        &BTreeMap::new(),
    );
    let message = format!("{:?}", refused.unwrap_err());
    assert!(message.contains("role_claim"), "{message}");
}

/// A second issuer beside [`ISSUER`].
const SECOND: &str = "[auth.issuer.second]\nissuer = \"https://as2.ferrotask.test\"\n";

/// The `[auth]` keys the discovery document's cases share.
const DISCOVERY: &str = "[auth]\npublic_url = \"https://task.ferrotask.test\"\n";

#[test]
fn the_discovery_document_describes_the_one_issuer_or_the_one_named() {
    let one = auth(&format!("{DISCOVERY}{ISSUER}")).unwrap();
    assert_eq!(
        Some("https://as.ferrotask.test"),
        one.described.as_ref().map(Described::issuer)
    );
    let named = auth(&format!(
        "{DISCOVERY}described_issuer = \"second\"\n{ISSUER}{SECOND}"
    ))
    .unwrap();
    assert_eq!(
        Some("https://as2.ferrotask.test"),
        named.described.as_ref().map(Described::issuer)
    );
}

#[test]
fn several_issuers_with_none_named_for_the_discovery_document_are_refused() {
    let refused = auth(&format!("{DISCOVERY}{ISSUER}{SECOND}"));
    assert!(
        matches!(refused, Err(Error::DescribedIssuer { .. })),
        "{refused:?}"
    );
}

#[test]
fn an_issuer_known_by_a_key_file_alone_has_no_discovery_document() {
    let resolved = auth(&format!("{DISCOVERY}{ISSUER}jwks_file = \"/jwks.json\"\n")).unwrap();
    assert!(resolved.described.is_none());
}
