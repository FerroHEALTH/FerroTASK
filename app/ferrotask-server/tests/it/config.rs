// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The configuration's refusals, each naming its key and never a value.

use std::collections::BTreeMap;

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
