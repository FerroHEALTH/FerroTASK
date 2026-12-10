// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: the OPT files and the settings document it is
//! given are read with no store and no CDR, and every artefact is refused
//! until a reader for the Task Planning 2.0.0 or CDS 3.0.0 draft lands.

use std::process::Output;

use tempfile::NamedTempFile;

use crate::support::file;

/// A synthetic OPT 1.4 with the fewest members the reader requires.
const OPT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<template xmlns="http://schemas.openehr.org/v1" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <language><terminology_id><value>ISO_639-1</value></terminology_id><code_string>en</code_string></language>
  <description><original_author id="name">synthetic</original_author><lifecycle_state>unmanaged</lifecycle_state></description>
  <template_id><value>ferrotask.synthetic.v1</value></template_id>
  <concept>synthetic</concept>
  <definition>
    <rm_type_name>COMPOSITION</rm_type_name>
    <occurrences><lower_included>true</lower_included><upper_included>true</upper_included><lower_unbounded>false</lower_unbounded><upper_unbounded>false</upper_unbounded><lower>1</lower><upper>1</upper></occurrences>
    <node_id/>
    <archetype_id><value>openEHR-EHR-COMPOSITION.report.v1</value></archetype_id>
  </definition>
</template>"#;

/// The synthetic OPT, written to a file.
fn template() -> NamedTempFile {
    file(OPT)
}

/// An artefact in no language this build reads.
const ARTEFACT: &str = r#"{"id":"synthetic"}"#;

/// An empty settings document at the schema version of this build.
const DEFAULTS: &str = r#"{"schema_version":1,"settings":{}}"#;

/// Runs `ferrotask artefact check` with no configuration file.
fn check(args: &[&std::ffi::OsStr]) -> Output {
    std::process::Command::new(crate::support::BINARY)
        .args(["artefact", "check"])
        .args(args)
        .env_remove("RUST_LOG")
        .env_remove("FERROTASK_CONFIG")
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn every_artefact_is_refused_after_its_templates_read() {
    let artefact = file(ARTEFACT);
    let settings = file(DEFAULTS);
    let opt = template();
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        opt.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains("template ferrotask.synthetic.v1 reads"),
        "{report}"
    );
    assert!(
        report.contains("refused: this build reads no artefact language"),
        "{report}"
    );
}

#[test]
fn a_template_id_two_files_state_refuses_the_check() {
    let artefact = file(ARTEFACT);
    let settings = file(DEFAULTS);
    let (first, second) = (template(), template());
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        first.path().as_os_str(),
        "--template".as_ref(),
        second.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(1), output.status.code(), "{stderr}");
    assert!(
        stderr.contains("states the template id ferrotask.synthetic.v1 another file states"),
        "{stderr}"
    );
}

#[test]
fn a_file_that_is_no_opt_refuses_the_check() {
    let artefact = file(ARTEFACT);
    let settings = file(DEFAULTS);
    let opt = file("<archetype/>");
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        opt.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(1), output.status.code(), "{stderr}");
    assert!(stderr.contains("is not an OPT 1.4 document"), "{stderr}");
}

#[test]
fn an_invalid_settings_document_is_refused_with_every_failing_field_path() {
    let artefact = file(ARTEFACT);
    let opt = template();
    let settings = file(
        r#"{"schema_version":1,"settings":{"terminology":{"server":{"url":"http://tx.example/fhir","fhir_version":"R5"}},"locale":{"time_zone":"Mars/Olympus"}}}"#,
    );
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        opt.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    for path in [
        "terminology.server.url:",
        "terminology.server.fhir_version:",
        "locale.time_zone:",
    ] {
        assert!(report.contains(path), "{path} is named: {report}");
    }
    assert!(
        !report.contains("Mars/Olympus"),
        "no value is quoted: {report}"
    );
}

#[test]
fn a_settings_document_that_does_not_read_names_the_field() {
    let artefact = file(ARTEFACT);
    let settings = file(r#"{"schema_version":1,"settings":{"automation":{"unattended":true}}}"#);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(report.contains("settings.automation"), "{report}");
}
