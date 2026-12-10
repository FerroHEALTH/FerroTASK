// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: a GDL2 guideline read and compiled against
//! the OPT files it is given, under a settings document, with no store and
//! no CDR.

use std::path::{Path, PathBuf};
use std::process::Output;

use crate::support::file;

const SPECS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/specs");

/// The corpus's NICE NG143 guideline, every binding moved into the corpus's
/// NG143 OPT, which holds each archetype the bindings name.
fn ng143_guideline() -> String {
    let text =
        std::fs::read_to_string(Path::new(SPECS).join(
            "gdl-guideline-models/guidelines/NICE_NG143_Traffic_Light_Assessment.v0.gdl2.json",
        ))
        .unwrap();
    let key = "\"template_id\": \"";
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(key) {
        let (head, tail) = rest.split_at(at + key.len());
        out.push_str(head);
        out.push_str("NG143 Traffic Light");
        rest = tail.split_at(tail.find('"').unwrap()).1;
    }
    out.push_str(rest);
    out
}

fn ng143_template() -> PathBuf {
    Path::new(SPECS).join("gdl-guideline-models/templates/NG143_Traffic_Light.v4.0.0.opt")
}

/// An empty settings document at the schema version of this build.
const DEFAULTS: &str = r#"{"schema_version":1,"settings":{}}"#;

/// Runs `ferrotask artefact check` with no configuration file.
fn check(args: &[&std::ffi::OsStr]) -> Output {
    std::process::Command::new(crate::support::BINARY)
        .args(["artefact", "check", "--kind", "gdl2"])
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
fn a_guideline_that_compiles_prints_its_load_report_and_exits_zero() {
    let guideline = file(&ng143_guideline());
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        ng143_template().as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains("the guideline NICE_NG143_Traffic_Light_Assessment.v0 loads"),
        "{report}"
    );
    assert!(
        report.contains("\ntemplate NG143 Traffic Light "),
        "{report}"
    );
    assert!(
        report.contains("\nterminology mapping ferrotask-1\n"),
        "{report}"
    );
    assert!(report.contains("\noutput gt0040/gt0041 openEHR-EHR-EVALUATION.nice_traffic_light_risk_assessment_.v0 /data[at0001]/items[at0003]\n"), "the outputs are listed: {report}");
}

#[test]
fn a_refused_guideline_prints_every_diagnostic_with_its_path_and_exits_one() {
    let text = ng143_guideline().replace("\"type\": \"OUTPUT\"", "\"type\": \"RESULT\"");
    let guideline = file(&text);
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        ng143_template().as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(report.contains("refused with"), "{report}");
    assert!(
        report.contains("/definition/data_bindings/") && report.contains("/type: "),
        "each diagnostic names its JSON path: {report}"
    );
}

#[test]
fn a_guideline_that_does_not_read_is_refused_with_its_pointer() {
    let text = ng143_guideline().replacen("\"concept\"", "\"conception\"", 1);
    let guideline = file(&text);
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(report.contains("refused: "), "{report}");
    assert!(
        report.contains("a required member is absent at \"/concept\""),
        "{report}"
    );
}

#[test]
fn a_template_no_file_states_refuses_the_check() {
    let guideline = file(&ng143_guideline());
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report
            .contains("no OPT file given to the check states the template id NG143 Traffic Light"),
        "{report}"
    );
}

#[test]
fn the_settings_document_mapping_is_the_one_checked_against() {
    let guideline = file(&ng143_guideline());
    let settings = file(
        r#"{"schema_version":1,"settings":{"terminology":{"version":"site-7","systems":[{"id":"NPU","uri":"urn:oid:1.2.208.176.2.1"}]}}}"#,
    );
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        ng143_template().as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains("\nterminology mapping site-7\n"),
        "{report}"
    );
}

#[test]
fn an_invalid_settings_document_is_refused_with_every_failing_field_path() {
    let guideline = file(&ng143_guideline());
    let settings = file(
        r#"{"schema_version":1,"settings":{"terminology":{"server":{"url":"http://tx.example/fhir","fhir_version":"R5"}},"locale":{"time_zone":"Mars/Olympus"}}}"#,
    );
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        ng143_template().as_os_str(),
        guideline.path().as_os_str(),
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
    let guideline = file(&ng143_guideline());
    let settings = file(r#"{"schema_version":1,"settings":{"automation":{"unattended":true}}}"#);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(report.contains("settings.automation"), "{report}");
}

#[test]
fn an_opt_with_an_ordinal_symbol_without_value_refuses_the_check() {
    // NOTE: FerroTASK #378: the corpus's GUSS OPT writes its ordinal symbols with no value.
    let guideline = file(&ng143_guideline());
    let settings = file(DEFAULTS);
    let guss = Path::new(SPECS).join("gdl-guideline-models/templates/GUSS_Template.v0.2.0.opt");
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        "--template".as_ref(),
        guss.as_os_str(),
        guideline.path().as_os_str(),
    ]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(1), output.status.code(), "{stderr}");
    assert!(
        stderr.contains("GUSS_Template.v0.2.0.opt is not an OPT 1.4 document"),
        "{stderr}"
    );
}
