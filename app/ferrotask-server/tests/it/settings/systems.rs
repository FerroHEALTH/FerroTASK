// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The configured systems and organisations a system call reaches.

use ferrotask_engine::system_call::{SignatureFault, check};
use ferrotask_operator_api::settings::{Group, GroupValue};
use ferrotask_server::settings::validate::{catalogue, parse};

use super::{CONTEXT, refused};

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
