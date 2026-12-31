// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask artefact check`: the OPT files, the settings document and the
//! artefact files it is given are read with no store and no CDR, each
//! Task Planning 2.0.0 definition and CDS 3.0.0 decision module loaded or
//! refused with its rule or load code and JSON pointer, in the order given.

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

/// An artefact file with no `_type`.
const ARTEFACT: &str = r#"{"id":"synthetic"}"#;

/// A synthetic `TASK_DEFINITION` with the fewest members the model requires.
const DEFINITION: &str = r#"{"_type":"TASK_DEFINITION","definition_id":{"_type":"DEFINITION_ID","value":"org.example::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.0.0-rc.1"},"archetype_node_id":"id1","name":{"_type":"DV_TEXT","value":"Take blood cultures"},"original_language":{"_type":"Terminology_code","terminology_id":"ISO_639-1","code_string":"en"},"description":{"_type":"RESOURCE_DESCRIPTION","original_author":{"name":"FerroTASK test author"},"lifecycle_state":"release_candidate","details":[{"_type":"RESOURCE_DESCRIPTION_ITEM","language":{"_type":"Terminology_code","terminology_id":"ISO_639-1","code_string":"en"},"purpose":"Synthetic test definition."}]},"task_kind":"PERFORMABLE_TASK"}"#;

/// The PROC 2.0.0 draft's worked work plan, which calls a decision module.
const WORKED_PLAN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../conformance/tp-cases/bases/sepsis_screening.work_plan.json"
);

/// The CDS 3.0.0 draft's worked decision module.
const WORKED_MODULE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/drafts/cds/examples/cha2ds2_vasc.module.json"
);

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
fn a_definition_loads_after_its_templates_read() {
    let artefact = file(DEFINITION);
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
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains("template ferrotask.synthetic.v1 reads"),
        "{report}"
    );
    assert!(
        report.contains(
            "loaded the definition org.example::openEHR-PROC-TASK_DEFINITION.blood_cultures.v1.0.0-rc.1 (sha256 "
        ),
        "{report}"
    );
}

#[test]
fn a_file_with_no_class_is_refused() {
    let artefact = file(ARTEFACT);
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains("refused: no JSON object with a `_type`"),
        "{report}"
    );
}

#[test]
fn a_member_the_model_does_not_define_is_refused_with_its_pointer() {
    let artefact = file(&DEFINITION.replace(r#""task_kind""#, r#""bogus":1,"task_kind""#));
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        artefact.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains(r#"refused: the Task Planning model refuses the member at "/bogus""#),
        "{report}"
    );
}

#[test]
fn a_rule_refusal_names_its_rule_and_pointer() {
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        WORKED_PLAN.as_ref(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains(
            r#"refused: D5 at "/plans/0/body/members/0/call/module": `org.example::sepsis_screen.v1.2.0` is not loaded"#
        ),
        "{report}"
    );
}

#[test]
fn the_files_load_into_one_set_in_the_order_given() {
    let first = file(DEFINITION);
    let changed = file(&DEFINITION.replace("Take blood cultures", "Take cultures"));
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        first.path().as_os_str(),
        changed.path().as_os_str(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(report.contains("loaded the definition"), "{report}");
    assert!(
        report.contains(r#"refused: D8 at "/definition_id/value""#),
        "the second content under one id is refused: {report}"
    );
}

/// The OPTs the worked decision module's data requirements and outputs
/// resolve against.
const MODULE_TEMPLATES: [&str; 2] = [
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ferrotask-cds/tests/fixtures/templates/problem_list.opt"
    ),
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ferrotask-cds/tests/fixtures/templates/stroke_risk_score.opt"
    ),
];

/// The arguments that check `files` against the worked module's templates
/// under `settings`.
fn with_module_templates<'a>(
    settings: &'a NamedTempFile,
    files: &[&'a std::ffi::OsStr],
) -> Vec<&'a std::ffi::OsStr> {
    let mut args: Vec<&std::ffi::OsStr> = vec!["--settings".as_ref(), settings.path().as_os_str()];
    for template in MODULE_TEMPLATES {
        args.push("--template".as_ref());
        args.push(template.as_ref());
    }
    args.extend(files);
    args
}

#[test]
fn a_decision_module_loads_against_its_templates() {
    let settings = file(DEFAULTS);
    let output = check(&with_module_templates(&settings, &[WORKED_MODULE.as_ref()]));
    let report = stdout(&output);
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains("loaded the decision module org.example::cha2ds2_vasc.v1.0.0-rc.1"),
        "{report}"
    );
}

#[test]
fn a_decision_module_without_its_templates_is_refused_with_its_load_codes() {
    let settings = file(DEFAULTS);
    let output = check(&[
        "--settings".as_ref(),
        settings.path().as_os_str(),
        WORKED_MODULE.as_ref(),
    ]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains("refused: L-DATA-PATH at /data_requirements/0/archetype_id:"),
        "{report}"
    );
    assert!(
        report.contains("refused: L-DATA-PATH at /outputs/0/target_path:"),
        "{report}"
    );
}

#[test]
fn a_plan_loads_after_the_module_it_calls() {
    let plan = file(&std::fs::read_to_string(WORKED_PLAN).unwrap());
    let trust = format!("org.example={SEPSIS_KEY}");
    // NOTE: PROC 2.0.0 draft, Decision calls, Load-time checks: the call must match the
    // signature of the module it names, so the plan calls its paired module.
    let output = with_sepsis_template(&[&trust], &[SEPSIS_MODULE, plan.path().to_str().unwrap()]);
    let report = stdout(&output);
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains(
            "warning: the DECISION_TASK at /plans/0/body/members/0 is not started by this version"
        ),
        "{report}"
    );
    assert!(
        report.contains(
            "loaded the definition org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0-rc.1"
        ),
        "{report}"
    );
}

#[test]
fn a_plan_before_the_module_it_calls_is_refused() {
    let plan = std::fs::read_to_string(WORKED_PLAN).unwrap().replace(
        "org.example::sepsis_screen.v1.2.0",
        "org.example::cha2ds2_vasc.v1.0.0-rc.1",
    );
    let plan = file(&plan);
    let settings = file(DEFAULTS);
    let output = check(&with_module_templates(
        &settings,
        &[plan.path().as_os_str(), WORKED_MODULE.as_ref()],
    ));
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains(r#"refused: D5 at "/plans/0/body/members/0/call/module""#),
        "{report}"
    );
    assert!(report.contains("loaded the decision module"), "{report}");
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
        r#"{"schema_version":1,"settings":{"terminology":{"server":{"url":"http://tx.example/fhir"}},"locale":{"time_zone":"Mars/Olympus"}}}"#,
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
    for path in ["terminology.server.url:", "locale.time_zone:"] {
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

/// The CDS 3.0.0 draft's worked module the worked plan calls, a published
/// module signed by the example key.
const SEPSIS_MODULE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/drafts/cds/examples/sepsis_screen.module.json"
);

/// The operational template the worked `sepsis_screen` module pins.
const SEPSIS_TEMPLATE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/drafts/cds/examples/sepsis_screen.opt"
);

/// The example key's public JSON Web Key.
const SEPSIS_KEY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/drafts/cds/examples/sepsis_screen.public.jwk.json"
);

/// Checks `files` against the worked module's template, trusting each
/// `NAMESPACE=FILE` of `trust`.
fn with_sepsis_template(trust: &[&str], files: &[&str]) -> Output {
    let settings = file(DEFAULTS);
    let mut args: Vec<std::ffi::OsString> = vec![
        "--settings".into(),
        settings.path().as_os_str().into(),
        "--template".into(),
        SEPSIS_TEMPLATE.into(),
    ];
    for key in trust {
        args.push("--trust".into());
        args.push((*key).into());
    }
    args.extend(files.iter().map(Into::into));
    let args: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsString::as_os_str).collect();
    check(&args)
}

#[test]
fn the_worked_plan_loads_after_the_worked_module_under_its_trusted_key() {
    let trust = format!("org.example={SEPSIS_KEY}");
    let output = with_sepsis_template(&[&trust], &[SEPSIS_MODULE, WORKED_PLAN]);
    let report = stdout(&output);
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains(&format!("key file {SEPSIS_KEY} trusted for org.example")),
        "{report}"
    );
    assert!(
        report.contains("loaded the decision module org.example::sepsis_screen.v1.2.0"),
        "{report}"
    );
    assert!(
        report.contains(
            "loaded the definition org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0-rc.1 (sha256 "
        ),
        "{report}"
    );
}

#[test]
fn a_published_module_with_no_trusted_key_is_refused_and_so_is_its_caller() {
    let output = with_sepsis_template(&[], &[SEPSIS_MODULE, WORKED_PLAN]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains(
            "refused: L-SIGNATURE-SIGNER at /authentication/signatures/0: no trusted key of its signer and key id"
        ),
        "{report}"
    );
    assert!(
        report.contains(r#"refused: D5 at "/plans/0/body/members/0/call/module""#),
        "{report}"
    );
}

#[test]
fn a_key_trusted_for_another_namespace_does_not_verify_the_module() {
    let trust = format!("org.other={SEPSIS_KEY}");
    let output = with_sepsis_template(&[&trust], &[SEPSIS_MODULE]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains("refused: L-SIGNATURE-SIGNER at /authentication/signatures/0"),
        "{report}"
    );
}

#[test]
fn a_trust_file_holding_a_private_part_refuses_the_check() {
    let public = std::fs::read_to_string(SEPSIS_KEY).unwrap();
    let key = file(&public.replacen('{', r#"{"priv": "AAAA","#, 1));
    let trust = format!("org.example={}", key.path().display());
    let output = with_sepsis_template(&[&trust], &[SEPSIS_MODULE]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(1), output.status.code(), "{stderr}");
    assert!(stderr.contains("is no trusted key"), "{stderr}");
    assert!(stderr.contains("carries a private part"), "{stderr}");
}

#[test]
fn a_trust_argument_with_no_namespace_is_a_usage_error() {
    let trust = format!("={SEPSIS_KEY}");
    let output = with_sepsis_template(&[&trust], &[SEPSIS_MODULE]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(Some(2), output.status.code(), "{stderr}");
    assert!(stderr.contains("expected NAMESPACE=FILE"), "{stderr}");
}

/// The worked plan published by `publisher`, as a file.
#[expect(
    clippy::disallowed_types,
    reason = "the case publishes the worked plan on its JSON form"
)]
fn published_plan(publisher: &ferrotask_testkit::signer::Signer) -> NamedTempFile {
    let text = std::fs::read_to_string(WORKED_PLAN)
        .unwrap()
        .replace("sepsis_screening.v1.0.0-rc.1", "sepsis_screening.v1.0.0");
    let mut plan: serde_json::Value = serde_json::from_str(&text).unwrap();
    plan["description"]["lifecycle_state"] = "published".into();
    publisher.publish(&mut plan).unwrap();
    file(&plan.to_string())
}

// NOTE: PROC 2.0.0 draft, "Approval and publication": a published plan's signature verifies under a key the check trusts.
#[test]
fn a_published_plan_loads_only_under_a_trusted_key_of_its_signer() {
    let publisher = ferrotask_testkit::signer::Signer::new("org.example.hospital").unwrap();
    let plan = published_plan(&publisher);
    let plan = plan.path().to_str().unwrap();
    let module_key = format!("org.example={SEPSIS_KEY}");

    let output = with_sepsis_template(&[&module_key], &[SEPSIS_MODULE, plan]);
    let report = stdout(&output);
    assert_eq!(Some(1), output.status.code(), "{report}");
    assert!(
        report.contains(
            r#"refused: L-SIGNATURE-SIGNER at "/authentication/signatures/0": the signature does not verify: no trusted key of its signer and key id"#
        ),
        "{report}"
    );

    let key = file(&publisher.jwk());
    let plan_key = format!("org.example.hospital={}", key.path().display());
    let output = with_sepsis_template(&[&module_key, &plan_key], &[SEPSIS_MODULE, plan]);
    let report = stdout(&output);
    assert_eq!(Some(0), output.status.code(), "{report}");
    assert!(
        report.contains(
            "loaded the definition org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"
        ),
        "{report}"
    );
}
