// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings with no store: the schema's refusals by field path,
//! the safe defaults, a settings document, the rights, and the bootstrap
//! file that no longer takes an operational key.

use ferrotask_server::declaration::Declaration;
use std::collections::BTreeMap;

use ferrotask_engine::decision::digest::KeyError;
use ferrotask_engine::system_call::{SignatureFault, check};
use ferrotask_engine::terminology::mapping::SHIPPED_VERSION;
use ferrotask_server::config::Config;
use ferrotask_server::config::error::Error;
use ferrotask_server::settings::document::{DocumentError, read};
use ferrotask_server::settings::schema::Groups;
use ferrotask_server::settings::validate::{Context, Invalid, catalogue, mapping, parse};
use ferrotask_server::settings::{Group, GroupValue};

use crate::support::file;

const CONTEXT: Context<'static> = Context {
    administrator_claim: "ferrotask-admin",
    cdr_declaration: Declaration::Undeclared,
};

fn refused(group: Group, json: &str) -> Vec<String> {
    let Invalid { errors, .. } = parse(group, json, &CONTEXT).unwrap_err();
    errors.into_iter().map(|error| error.path).collect()
}

#[test]
fn every_default_validates_and_is_safe() {
    for value in GroupValue::all(&Groups::default()) {
        let json = value.to_json().unwrap();
        assert_eq!(
            value,
            parse(value.group(), &json, &CONTEXT).unwrap(),
            "{} reads back",
            value.group()
        );
    }
    let defaults = Groups::default();
    assert!(!defaults.automation.unattended_clinical, "A2b off");
    assert!(defaults.cds_clients.is_empty(), "no trusted CDS client");
    assert_eq!(None, defaults.cdr.base_url, "no CDR URL");
    assert!(
        defaults.terminology.server.is_none() && defaults.terminology.systems.is_empty(),
        "the shipped mapping and no server"
    );
    assert!(defaults.systems.is_empty(), "no external system");
    assert_eq!(
        (1095, 1095, 35),
        (
            defaults.retention.default_days,
            defaults.retention.floor_days,
            defaults.retention.backup_horizon_days
        ),
        "three years, a three-year floor, 35 days"
    );
    assert!(!defaults.decision_record.value_snapshots, "snapshots off");
    assert_eq!(
        2, defaults.journal.publish_interval_seconds,
        "a 2-second publish interval"
    );
    assert_eq!(
        (None, None),
        (defaults.locale.time_zone, defaults.locale.default_language),
        "no zone and no language"
    );
    assert_eq!(
        ferrotask_server::settings::schema::Roles::default(),
        defaults.roles,
        "no role claim"
    );
    assert_eq!(
        SHIPPED_VERSION,
        mapping(&defaults.terminology).unwrap().version(),
        "the shipped id mapping"
    );
}

#[test]
fn an_unknown_field_or_a_wrong_type_names_its_path() {
    assert_eq!(
        vec!["per_cds_client"],
        refused(Group::Limits, r#"{"per_cds_client":"many"}"#),
        "a wrong type"
    );
    assert_eq!(
        vec!["colour"],
        refused(Group::Locale, r#"{"colour":"blue"}"#),
        "an unknown field"
    );
    assert_eq!(
        vec!["[0].language"],
        refused(
            Group::CdsClients,
            r#"[{"iss":"https://epd.example","language":7}]"#
        ),
        "a nested type"
    );
}

#[test]
fn a_zone_outside_the_tz_database_and_a_malformed_language_are_refused() {
    assert_eq!(
        vec!["default_language", "time_zone"],
        refused(
            Group::Locale,
            r#"{"default_language":"not a tag!","time_zone":"Mars/Olympus"}"#
        ),
        "every failing field at once"
    );
    parse(
        Group::Locale,
        r#"{"default_language":"nl-NL","time_zone":"Europe/Amsterdam"}"#,
        &CONTEXT,
    )
    .unwrap();
}

#[test]
fn a_url_that_is_not_https_is_refused() {
    assert_eq!(
        vec!["base_url"],
        refused(Group::Cdr, r#"{"base_url":"http://cdr.example/ehrbase"}"#),
        "the CDR"
    );
    assert_eq!(
        vec!["[0].iss", "[0].jku[0]"],
        refused(
            Group::CdsClients,
            r#"[{"iss":"http://epd.example","jku":["ftp://keys.example"]}]"#
        ),
        "a CDS client"
    );
    assert_eq!(
        vec!["[0].endpoint"],
        refused(
            Group::Systems,
            r#"[{"name":"lab","endpoint":"lab.example"}]"#
        ),
        "a system"
    );
    assert_eq!(
        vec!["server.url"],
        refused(
            Group::Terminology,
            r#"{"server":{"url":"http://tx.example/fhir","fhir_version":"R4"}}"#
        ),
        "the terminology server"
    );
}

#[test]
fn a_system_takes_no_built_in_name_and_names_each_operation_and_parameter_once() {
    assert_eq!(
        vec![
            "[0].name",
            "[1].operations[1].name",
            "[1].operations[1].parameters[1].name",
        ],
        refused(
            Group::Systems,
            r#"[{"name":"cdr.aql","endpoint":"https://cdr.example"},{"name":"lab","endpoint":"https://lab.example","operations":[{"name":"order"},{"name":"order","parameters":[{"name":"code","type":"TYPE_DEF_STRING"},{"name":"code","type":"TYPE_DEF_STRING"}]}]}]"#
        )
    );
}

#[test]
fn a_signature_names_its_types_by_el_type_def_class() {
    assert_eq!(
        vec!["[0].operations[0].parameters[0].type"],
        refused(
            Group::Systems,
            r#"[{"name":"lab","endpoint":"https://lab.example","operations":[{"name":"order","parameters":[{"name":"code","type":"EXPR_TYPE_DEF"}]}]}]"#
        )
    );
}

// NOTE: PROC TP §5.3.3.1, patched by FerroTASK #103: the call's signature is
// the one the configured system publishes for its call_name.
#[test]
fn a_system_call_that_disagrees_with_the_configured_system_is_refused() {
    let GroupValue::Systems(systems) = parse(
        Group::Systems,
        r#"[{"name":"lab","endpoint":"https://lab.example","operations":[{"name":"order","parameters":[{"name":"code","type":"TYPE_DEF_STRING"},{"name":"urgent","type":"TYPE_DEF_BOOLEAN","optional":true}]}]}]"#,
        &CONTEXT,
    )
    .unwrap() else {
        panic!("the value should be the systems group");
    };
    let catalogue = catalogue(&systems);
    let call = |code_type: &str, anchor: &str| {
        serde_json::from_str(&format!(
            r#"{{"_type":"API_CALL","system_id":"lab","call_name":"order","bound_parameters":[{{"name":"code","type":{{"_type":"{code_type}","type_name":"T","type_anchor":{anchor}}},"value":"LAB-1"}}]}}"#
        ))
        .unwrap()
    };
    assert!(
        check(&call("TYPE_DEF_STRING", r#""""#), &catalogue, |_| false).is_ok(),
        "a call that agrees reaches the operation"
    );
    assert!(
        check(&call("TYPE_DEF_URI", "0"), &catalogue, |_| false).is_err_and(|faults| {
            faults
                == vec![SignatureFault::TypeMismatch {
                    at: "bound_parameters[0].type".to_owned(),
                    expected: "TYPE_DEF_STRING",
                    found: "TYPE_DEF_URI",
                }]
        })
    );
}

#[test]
fn a_retention_period_under_the_floor_is_refused() {
    assert_eq!(
        vec!["default_days", "periods[0].days"],
        refused(
            Group::Retention,
            r#"{"default_days":400,"floor_days":1095,"periods":[{"table_group":"history","days":400}]}"#
        ),
        "under the floor"
    );
}

#[test]
fn a_retention_period_under_the_backup_horizon_is_refused() {
    assert_eq!(
        vec!["default_days", "periods[0].days"],
        refused(
            Group::Retention,
            r#"{"default_days":60,"floor_days":30,"floor_assessment":"DPIA-2026-14","backup_horizon_days":90,"periods":[{"data_category":"vital_signs","days":60}]}"#
        ),
        "under the backup horizon"
    );
}

#[test]
fn a_retention_period_names_one_scope_once() {
    assert_eq!(
        vec!["periods[0]", "periods[1].data_category", "periods[3]"],
        refused(
            Group::Retention,
            r#"{"periods":[{"days":1200},{"data_category":"","days":1200},{"table_group":"decision_record","artefact_kind":"gdl2","days":1200},{"artefact_kind":"gdl2","table_group":"decision_record","days":2000}]}"#
        ),
        "an empty scope, an empty category and a repeated scope"
    );
    let parsed = parse(
        Group::Retention,
        r#"{"periods":[{"table_group":"decision_record","days":3650},{"artefact_kind":"tp","data_category":"medication","days":1460}]}"#,
        &CONTEXT,
    )
    .unwrap();
    let GroupValue::Retention(retention) = parsed else {
        panic!("the retention group");
    };
    assert_eq!(2, retention.periods.len());
    assert!(
        parse(
            Group::Retention,
            r#"{"periods":[{"scope":"history","days":1200}]}"#,
            &CONTEXT
        )
        .is_err(),
        "an untyped scope is an unknown field"
    );
}

#[test]
fn a_lowered_floor_needs_its_assessment() {
    assert_eq!(
        vec!["floor_assessment"],
        refused(Group::Retention, r#"{"default_days":730,"floor_days":730}"#),
        "no assessment"
    );
    parse(
        Group::Retention,
        r#"{"default_days":730,"floor_days":730,"floor_assessment":"DPIA-2026-14"}"#,
        &CONTEXT,
    )
    .unwrap();
}

#[test]
fn a_terminology_id_is_spelled_once() {
    assert_eq!(
        vec!["systems[1].id"],
        refused(
            Group::Terminology,
            r#"{"version":"site-1","systems":[{"id":"NPU","uri":"urn:oid:1.2.208.176.2.1"},{"id":"NPU","uri":"urn:oid:9"}]}"#
        ),
        "a repeated id"
    );
    assert_eq!(
        vec!["version"],
        refused(
            Group::Terminology,
            r#"{"systems":[{"id":"NPU","uri":"urn:oid:1.2.208.176.2.1"}]}"#
        ),
        "an unversioned mapping"
    );
}

#[test]
fn a_code_uri_prefix_that_would_read_a_value_set_as_a_code_is_refused() {
    let with = |prefix: &str| {
        format!(
            r#"{{"version":"site-1","systems":[{{"id":"NPU","uri":"urn:oid:1.2.208.176.2.1"}},{{"id":"SNOMED-CT","uri":"http://snomed.info/sct","code_prefixes":["http://snomed.info/id/",{prefix}]}}]}}"#
        )
    };
    for prefix in [
        r#""""#,
        r#""snomed.info/id/""#,
        r#""http://snomed.info/sct""#,
        r#""http://snomed.info/""#,
        r#""http://snomed.info/sct?fhir_vs=ecl/""#,
    ] {
        assert_eq!(
            vec!["systems[1].code_prefixes[1]"],
            refused(Group::Terminology, &with(prefix)),
            "{prefix}"
        );
    }
}

#[test]
fn a_code_uri_prefix_overlapping_another_system_is_refused() {
    assert_eq!(
        vec!["systems[0].code_prefixes[0]"],
        refused(
            Group::Terminology,
            r#"{"version":"site-1","systems":[{"id":"ICD-10-SE","uri":"http://example.se/icd-10-se","code_prefixes":["http://who.int/icd10/"]},{"id":"ICD10","uri":"http://hl7.org/fhir/sid/icd-10","code_prefixes":["http://who.int/icd10/id/"]}]}"#
        ),
        "an overlapping prefix"
    );
}

#[test]
fn a_role_claim_no_two_roles_share() {
    assert_eq!(
        vec!["privacy_officer"],
        refused(
            Group::Roles,
            r#"{"clinical_approver":"clinician","privacy_officer":"clinician"}"#
        ),
        "two roles"
    );
    assert_eq!(
        vec!["operator"],
        refused(Group::Roles, r#"{"operator":"ferrotask-admin"}"#),
        "the administrator's claim"
    );
}

#[test]
fn unattended_clinical_needs_the_cdr_declaration() {
    assert_eq!(
        vec!["unattended_clinical"],
        refused(Group::Automation, r#"{"unattended_clinical":true}"#),
        "a CDR that answered without the declaration"
    );
    for known in [Declaration::Declared, Declaration::Unread] {
        let context = Context {
            cdr_declaration: known,
            ..CONTEXT
        };
        parse(
            Group::Automation,
            r#"{"unattended_clinical":true}"#,
            &context,
        )
        .unwrap();
    }
}

#[test]
fn a_settings_document_is_read_in_the_store_schema() {
    let snapshot = read(
        r#"{"schema_version":1,"settings":{"locale":{"time_zone":"Europe/Amsterdam"},"journal":{"publish_interval_seconds":5}}}"#,
        &CONTEXT,
    )
    .unwrap();
    assert_eq!(
        Some("Europe/Amsterdam"),
        snapshot.groups().locale.time_zone.as_deref(),
        "a set group"
    );
    assert!(
        snapshot.defaults().contains(&Group::Cdr),
        "a missing group at its default"
    );
    assert!(
        !snapshot.defaults().contains(&Group::Journal),
        "a changed group is not"
    );
    assert!(
        matches!(
            read(r#"{"schema_version":2,"settings":{}}"#, &CONTEXT),
            Err(DocumentError::Version(2))
        ),
        "another schema"
    );
    assert!(
        matches!(
            read(
                r#"{"schema_version":1,"settings":{"limits":{"per_cds_client":0}}}"#,
                &CONTEXT
            ),
            Err(DocumentError::Invalid(_))
        ),
        "an invalid group"
    );
    assert!(
        matches!(
            read(r#"{"schema_version":1,"settings":{"colour":{}}}"#, &CONTEXT),
            Err(DocumentError::Shape { .. })
        ),
        "an unknown group"
    );
}

#[test]
fn an_old_bootstrap_file_is_refused_by_each_unknown_key() {
    for (text, key) in [
        ("[terminology]\ntranslate = true\n", "terminology"),
        (
            "[decision_record]\nvalue_snapshots = true\n",
            "decision_record",
        ),
        ("[automation]\nunattended_clinical = false\n", "automation"),
        ("[retention]\nfloor_days = 30\n", "retention"),
    ] {
        let refused = Config::from_sources(Some(text), &BTreeMap::new()).unwrap_err();
        assert!(
            refused.to_string().contains(key),
            "{key} is named: {refused}"
        );
    }
}

#[test]
fn the_digest_keys_moved_to_keys() {
    let key = "test-key-0123456789abcdef0123456789";
    let old = file(&format!("old-{key}"));
    let new = file(&format!("new-{key}"));
    let config = Config::from_sources(
        Some(&format!(
            "profile = \"production\"\n[keys]\ncurrent_digest = \"d2\"\n[[keys.digest]]\nid = \"d1\"\nsecret_file = \"{}\"\n[[keys.digest]]\nid = \"d2\"\nsecret_file = \"{}\"\n",
            old.path().display(),
            new.path().display()
        )),
        &BTreeMap::new(),
    )
    .unwrap();
    let keys = config.keys.resolve(config.profile).unwrap();
    let ring = keys.digest.unwrap();
    assert_eq!("d2", ring.digest(b"x").key_id(), "the current key digests");
    assert!(
        !format!("{ring:?}").contains(key),
        "no key material renders"
    );
    let short = Config::from_sources(
        Some("profile = \"development\"\n[keys]\ncurrent_digest = \"d1\"\n[[keys.digest]]\nid = \"d1\"\nsecret = \"short\"\n"),
        &BTreeMap::new(),
    )
    .unwrap();
    let refused = short.keys.resolve(short.profile).unwrap_err();
    assert!(
        matches!(&refused, Error::DigestKey { key, source: KeyError::Short { .. } } if key == "keys.digest.0"),
        "{refused:?}"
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

#[test]
fn a_scope_ceiling_takes_scope_tokens_and_never_offline_access() {
    let errors = refused(
        Group::Cdr,
        r#"{"scope_ceiling": ["user/composition-*.r", "two words", "offline_access"]}"#,
    );
    assert_eq!(errors, ["scope_ceiling[1]", "scope_ceiling[2]"]);
}
