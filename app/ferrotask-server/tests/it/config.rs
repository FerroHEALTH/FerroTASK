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
