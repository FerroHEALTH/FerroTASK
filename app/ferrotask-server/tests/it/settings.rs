// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings with no store: the schema's refusals by field path,
//! the safe defaults, a settings document, the rights, and the bootstrap
//! file that no longer takes an operational key.

use ferrotask_server::declaration::Declaration;
use std::collections::BTreeMap;

use ferrohealth_openpgp_pq::certificate::encode_all;
use ferrohealth_openpgp_pq::encoding::Encoding;
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_engine::system_call::{SignatureFault, check};
use ferrotask_operator_api::settings::schema::Groups;
use ferrotask_operator_api::settings::{Group, GroupValue};
use ferrotask_server::config::Config;
use ferrotask_server::config::error::Error;
use ferrotask_server::config::keys::{CertificatesError, journal_certificates, journal_user_id};
use ferrotask_server::settings::document::{DocumentError, read};
use ferrotask_server::settings::validate::{Context, Invalid, catalogue, parse};
use ferrotask_store::journal::SigningRole;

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

/// A `systems` value of the systems `services` and the organisations
/// `organisations`, each a JSON array.
fn systems(services: &str, organisations: &str) -> String {
    format!(r#"{{"services":{services},"organisations":{organisations}}}"#)
}

/// One operation named `name`, of `class`, with `members` beside them.
fn operation(name: &str, class: &str, members: &str) -> String {
    format!(
        r#"{{"name":"{name}","endpoint":"https://lab.example/{name}","class":"{class}"{members}}}"#
    )
}

#[test]
fn a_system_takes_no_built_in_name_and_names_each_operation_and_parameter_once() {
    let order = operation("order", "logistics", "");
    let twice = operation(
        "order",
        "logistics",
        r#","parameters":[{"name":"code","type":"String"},{"name":"code","type":"String"}]"#,
    );
    assert_eq!(
        vec![
            "services[0].name",
            "services[1].operations[1].name",
            "services[1].operations[1].parameters[1].name",
        ],
        refused(
            Group::Systems,
            &systems(
                &format!(
                    r#"[{{"name":"cdr.aql","client_id":"cdr"}},{{"name":"lab","client_id":"lab","operations":[{order},{twice}]}}]"#
                ),
                "[]"
            )
        )
    );
}

#[test]
fn a_signature_names_its_types_by_bmm_type_name() {
    let order = operation(
        "order",
        "logistics",
        r#","parameters":[{"name":"code","type":"List<String"}],"outputs":[{"name":"id","type":"Map<String>"},{"name":"id","type":"String"}]"#,
    );
    assert_eq!(
        vec![
            "services[0].operations[0].parameters[0].type",
            "services[0].operations[0].outputs[0].type",
            "services[0].operations[0].outputs[1].name",
        ],
        refused(
            Group::Systems,
            &systems(
                &format!(r#"[{{"name":"lab","client_id":"lab","operations":[{order}]}}]"#),
                "[]"
            )
        )
    );
}

// NOTE: docs/architecture.md section 7.6: every operation declares exactly one action class of section 10.1.
#[test]
fn an_operation_with_no_class_or_an_unknown_class_is_refused() {
    let missing = systems(
        r#"[{"name":"lab","client_id":"lab","operations":[{"name":"order","endpoint":"https://lab.example/order"}]}]"#,
        "[]",
    );
    assert_eq!(
        vec!["services[0].operations[0]"],
        refused(Group::Systems, &missing),
        "no class does not read"
    );
    let classes = [
        operation("order", "orders", ""),
        operation("rank", "worklist_priority", ""),
        operation("book", "logistics", ""),
        operation("prescribe", "order", ""),
    ]
    .join(",");
    assert_eq!(
        vec![
            "services[0].operations[0].class",
            "services[0].operations[1].class",
        ],
        refused(
            Group::Systems,
            &systems(
                &format!(r#"[{{"name":"lab","client_id":"lab","operations":[{classes}]}}]"#),
                "[]"
            )
        ),
        "a class outside the list is refused"
    );
}

#[test]
fn an_operation_and_an_organisation_are_reached_over_https() {
    let plain = r#"{"name":"order","endpoint":"http://lab.example/order","class":"logistics"}"#;
    assert_eq!(
        vec![
            "services[0].operations[0].endpoint",
            "organisations[0].endpoint",
        ],
        refused(
            Group::Systems,
            &systems(
                &format!(r#"[{{"name":"lab","client_id":"lab","operations":[{plain}]}}]"#),
                r#"[{"namespace":"local","id":"radiology","endpoint":"radiology.example","client_id":"radiology"}]"#
            )
        )
    );
}

// NOTE: docs/architecture.md section 7.6: an organisation is keyed by the PARTY_REF its
// external request names, and every sender is one OAuth 2.0 client.
#[test]
fn an_organisation_is_named_once_and_every_sender_by_its_own_client() {
    assert_eq!(
        vec![
            "organisations[0].namespace",
            "organisations[1].namespace",
            "organisations[1].id",
            "organisations[1].client_id",
            "organisations[2].client_id",
        ],
        refused(
            Group::Systems,
            &systems(
                r#"[{"name":"lab","client_id":"shared"}]"#,
                r#"[{"namespace":"","id":"radiology","endpoint":"https://radiology.example","client_id":"radiology"},
                    {"namespace":"","id":"radiology","endpoint":"https://radiology.example","client_id":"shared"},
                    {"namespace":"local","id":"pharmacy","endpoint":"https://pharmacy.example","client_id":""}]"#
            )
        )
    );
}

#[test]
fn an_organisation_endpoint_is_matched_on_its_external_ref() {
    use ferrotask_engine::automation::load::{Organisation, Systems as _};
    let GroupValue::Systems(systems) = parse(
        Group::Systems,
        &systems(
            r#"[{"name":"lab","client_id":"lab","operations":[{"name":"order","endpoint":"https://lab.example/order","class":"logistics","parameters":[{"name":"code","type":"String"}]}]}]"#,
            r#"[{"namespace":"local","id":"radiology","endpoint":"https://radiology.example/requests","client_id":"radiology"}]"#,
        ),
        &CONTEXT,
    )
    .unwrap() else {
        panic!("the value should be the systems group");
    };
    let named = |namespace: &str, id: &str| Organisation {
        namespace: namespace.to_owned(),
        id: id.to_owned(),
    };
    assert!(systems.endpoint(&named("local", "radiology")));
    assert!(
        !systems.endpoint(&named("other", "radiology")),
        "the namespace counts"
    );
    assert!(!systems.endpoint(&named("local", "pharmacy")));
    assert_eq!(
        Some("https://radiology.example/requests"),
        systems
            .organisation("local", "radiology")
            .map(|organisation| organisation.endpoint.as_str())
    );
    let declared = systems.operation("lab", "order").unwrap();
    assert_eq!("logistics", declared.class.as_str());
    assert_eq!("order(code: String) -> ()", declared.signature);
    assert!(systems.operation("lab", "cancel").is_none());
}

// NOTE: PROC 2.0.0 draft, "SYSTEM_CALL class": the call's service and
// operation name an operation the configured system declares (section 7.6).
#[test]
fn a_system_call_that_disagrees_with_the_configured_system_is_refused() {
    let GroupValue::Systems(systems) = parse(
        Group::Systems,
        &systems(
            r#"[{"name":"urn:example:lab","client_id":"lab","operations":[{"name":"order","endpoint":"https://lab.example/order","class":"logistics","parameters":[{"name":"code","type":"String"},{"name":"urgent","type":"Boolean","optional":true}]}]}]"#,
            "[]",
        ),
        &CONTEXT,
    )
    .unwrap() else {
        panic!("the value should be the systems group");
    };
    let catalogue = catalogue(&systems);
    let call = |code_type: &str| {
        serde_json::from_str(&format!(
            r#"{{"_type":"SYSTEM_CALL","service":{{"_type":"DV_URI","value":"urn:example:lab"}},"operation":"order","input_map":[{{"_type":"PARAMETER_MAPPING","parameter":"code","expression":{{"_type":"CONTEXT_EXPRESSION","expression":"\"LAB-1\"","type":"{code_type}"}}}}]}}"#
        ))
        .unwrap()
    };
    assert!(
        check(&call("String"), &catalogue, |_| None).is_ok(),
        "a call that agrees reaches the operation"
    );
    assert!(
        check(&call("Uri"), &catalogue, |_| None).is_err_and(|faults| {
            faults
                == vec![SignatureFault::TypeMismatch {
                    at: "input_map[0].expression".to_owned(),
                    expected: "String".to_owned(),
                    found: "Uri".to_owned(),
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
fn the_decision_record_takes_no_digest_key() {
    for text in [
        "[keys]\ncurrent_digest = \"d1\"\n",
        "[[keys.digest]]\nid = \"d1\"\nsecret = \"test-key-0123456789abcdef0123456789\"\n",
    ] {
        let refused = Config::from_sources(Some(text), &BTreeMap::new()).unwrap_err();
        assert!(
            refused.to_string().contains("digest"),
            "an unknown key is named: {refused}"
        );
    }
}

/// A journal key of `role`, made with the user ID that names it.
fn role_key(role: SigningRole) -> Key {
    Key::generate(&[journal_user_id(role).as_str()]).unwrap()
}

/// The certificates of `keys` in one ASCII-armored file.
fn bundle(keys: &[&Key]) -> tempfile::NamedTempFile {
    let certificates: Vec<_> = keys.iter().map(|key| key.certificate().clone()).collect();
    file(&String::from_utf8(encode_all(&certificates, Encoding::Armored).unwrap()).unwrap())
}

#[test]
fn the_journal_certificates_name_each_role_once() {
    let (application, privacy, signer) = (
        role_key(SigningRole::Application),
        role_key(SigningRole::Privacy),
        role_key(SigningRole::Signer),
    );
    let keyring = journal_certificates(bundle(&[&signer, &application, &privacy]).path())
        .expect("one certificate of each role, in any order");
    for (role, key) in [
        (SigningRole::Application, &application),
        (SigningRole::Privacy, &privacy),
        (SigningRole::Signer, &signer),
    ] {
        assert_eq!(
            key.certificate().fingerprint(),
            keyring.certificate(role).fingerprint(),
            "{}",
            role.name()
        );
    }
    let missing = journal_certificates(bundle(&[&application, &signer]).path()).unwrap_err();
    assert!(
        matches!(missing, CertificatesError::Missing(SigningRole::Privacy)),
        "{missing:?}"
    );
    let twice = role_key(SigningRole::Signer);
    let duplicate = journal_certificates(bundle(&[&application, &privacy, &signer, &twice]).path())
        .unwrap_err();
    assert!(
        matches!(duplicate, CertificatesError::Duplicate(SigningRole::Signer)),
        "{duplicate:?}"
    );
    let unnamed = Key::generate(&["FerroTASK operator <operator@ferrotask.invalid>"]).unwrap();
    let no_role = journal_certificates(bundle(&[&application, &unnamed, &privacy, &signer]).path())
        .unwrap_err();
    assert!(
        matches!(no_role, CertificatesError::NoRole { index: 1 }),
        "{no_role:?}"
    );
    let both = Key::generate(&[
        journal_user_id(SigningRole::Privacy).as_str(),
        journal_user_id(SigningRole::Signer).as_str(),
    ])
    .unwrap();
    assert!(matches!(
        journal_certificates(bundle(&[&application, &both]).path()).unwrap_err(),
        CertificatesError::NoRole { index: 1 }
    ));
    let one_by_one: String = [&application, &privacy, &signer]
        .iter()
        .map(|key| {
            String::from_utf8(encode_all(&[key.certificate().clone()], Encoding::Armored).unwrap())
                .unwrap()
        })
        .collect();
    journal_certificates(file(&one_by_one).path())
        .expect("certificate files written one after another read whole");
    let not_certificates = file("not an OpenPGP certificate");
    assert!(matches!(
        journal_certificates(not_certificates.path()).unwrap_err(),
        CertificatesError::Certificates(_)
    ));
}

#[test]
fn a_journal_certificates_file_that_does_not_read_stops_the_start() {
    let absent = Config::from_sources(
        Some("[keys]\njournal_certificates_file = \"/no/such/journal-certificates.asc\"\n"),
        &BTreeMap::new(),
    )
    .unwrap();
    let refused = absent.keys.resolve(absent.profile).unwrap_err();
    assert!(
        matches!(
            &refused,
            Error::JournalCertificates(CertificatesError::Unreadable(_))
        ),
        "{refused:?}"
    );
    assert!(
        refused
            .to_string()
            .contains("keys.journal_certificates_file"),
        "{refused}"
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
