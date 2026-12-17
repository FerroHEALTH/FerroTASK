// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The schema's refusals by field path and its safe defaults.

use ferrotask_operator_api::settings::schema::Groups;
use ferrotask_operator_api::settings::{Group, GroupValue};
use ferrotask_server::declaration::Declaration;
use ferrotask_server::settings::validate::{Context, parse};

use super::{CONTEXT, refused};

#[test]
fn every_default_validates_and_is_safe() {
    for value in GroupValue::all(&Groups::default()) {
        let json = serde_json::value::to_raw_value(&value).unwrap();
        assert_eq!(
            value,
            parse(value.group(), json.get(), &CONTEXT).unwrap(),
            "{} reads back",
            value.group()
        );
    }
    let defaults = Groups::default();
    assert!(!defaults.automation.unattended_clinical, "A2b off");
    assert!(defaults.cds_clients.is_empty(), "no trusted CDS client");
    assert_eq!(None, defaults.cdr.base_url, "no CDR URL");
    assert!(
        defaults.terminology.server.is_none(),
        "no terminology server"
    );
    assert!(
        defaults.systems.services.is_empty() && defaults.systems.organisations.is_empty(),
        "no external system"
    );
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
        ferrotask_operator_api::settings::schema::Roles::default(),
        defaults.roles,
        "no role claim"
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

// NOTE: owner decision 17 (docs/architecture.md section 26.4): an operator narrows a CDS
// client's algorithms within ES384, RS384 and the three ML-DSA sets, never past them.
#[test]
fn a_cds_clients_algorithms_narrow_the_default_list_and_never_widen_it() {
    assert_eq!(
        vec!["[0].algorithms"],
        refused(
            Group::CdsClients,
            r#"[{"iss":"https://epd.example","jku":["https://epd.example/jwks"],"algorithms":[]}]"#
        ),
        "an empty list"
    );
    assert_eq!(
        vec!["[0].algorithms[1]"],
        refused(
            Group::CdsClients,
            r#"[{"iss":"https://epd.example","jku":["https://epd.example/jwks"],"algorithms":["ML-DSA-65","RS256"]}]"#
        ),
        "an algorithm past the default list"
    );
    parse(
        Group::CdsClients,
        r#"[{"iss":"https://epd.example","jku":["https://epd.example/jwks"],"algorithms":["ES384"]}]"#,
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
        vec!["services[0].operations[0].endpoint"],
        refused(
            Group::Systems,
            r#"{"services":[{"name":"lab","client_id":"lab","operations":[{"name":"order","endpoint":"lab.example","class":"logistics"}]}]}"#
        ),
        "a system's operation"
    );
    assert_eq!(
        vec!["server.url"],
        refused(
            Group::Terminology,
            r#"{"server":{"url":"http://tx.example/fhir"}}"#
        ),
        "the terminology server"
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
            r#"{"periods":[{"days":1200},{"data_category":"","days":1200},{"table_group":"decision_record","artefact_kind":"cds","days":1200},{"artefact_kind":"cds","table_group":"decision_record","days":2000}]}"#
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
            r#"{"periods":[{"artefact_kind":"gdl2","days":1200}]}"#,
            &CONTEXT
        )
        .is_err(),
        "an artefact kind is cds or tp"
    );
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

// NOTE: CDS 3.0.0 draft master07: a module names its own code systems with versions, so the
// setting holds the server alone and refuses the GDL2 mapping members.
#[test]
fn the_terminology_setting_holds_the_server_alone() {
    for member in [
        r#"{"version":"site-1"}"#,
        r#"{"systems":[{"id":"NPU","uri":"urn:oid:1.2.208.176.2.1"}]}"#,
        r#"{"translate":true}"#,
    ] {
        let field = member.split('"').nth(1).unwrap();
        assert_eq!(
            vec![field],
            refused(Group::Terminology, member),
            "{field} is refused"
        );
    }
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
fn a_scope_ceiling_takes_scope_tokens_and_never_offline_access() {
    let errors = refused(
        Group::Cdr,
        r#"{"scope_ceiling": ["user/composition-*.r", "two words", "offline_access"]}"#,
    );
    assert_eq!(errors, ["scope_ceiling[1]", "scope_ceiling[2]"]);
}

#[test]
fn a_change_feed_reader_names_a_reader() {
    for bad in ["", "Ferrotask", "a_b", "1abc", &"a".repeat(64)] {
        let json = format!(r#"{{"change_feed_reader": "{bad}"}}"#);
        assert_eq!(
            refused(Group::Cdr, &json),
            ["change_feed_reader"],
            "{bad:?} names no reader"
        );
    }
    let json = r#"{"change_feed_reader": "ferrotask-1"}"#;
    assert!(
        parse(Group::Cdr, json, &CONTEXT).is_ok(),
        "a name in the reader pattern is taken"
    );
}
