// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `OpenAPI` document against the routes the router serves.

#![expect(
    clippy::disallowed_types,
    reason = "the OpenAPI document is read as JSON, the seam it is published at"
)]

use std::collections::BTreeSet;

use serde_json::Value;

use super::error::{BASE, Kind, proc};
use super::operations;
use crate::smart::table::{Place, place};

/// The document as committed beside the crate.
fn document() -> Value {
    serde_json::from_str(include_str!("../../openapi.json")).unwrap()
}

/// The SMART on openEHR scopes that grant a route for every resource to a
/// user, one per family its rule names, by the access table's rule of its
/// method and template.
fn scopes(path: &str, method: &str) -> Vec<String> {
    let route = format!("{}{path}", super::BASE);
    let method = http::Method::from_bytes(method.to_ascii_uppercase().as_bytes()).unwrap();
    let Place::Rule(rule) = place(&method, Some(&route), &route) else {
        panic!("{method} {path} is named by no rule of the access table");
    };
    rule.example_scopes()
}

#[test]
fn the_document_is_openapi_3_1_under_the_base() {
    let document = document();
    assert!(
        document["openapi"].as_str().unwrap().starts_with("3.1."),
        "{}",
        document["openapi"]
    );
    assert_eq!(super::BASE, document["servers"][0]["url"]);
}

#[test]
fn every_route_is_in_the_document_and_every_operation_is_a_route() {
    let document = document();
    let described: BTreeSet<(String, String, String)> = document["paths"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(path, item)| {
            item.as_object()
                .unwrap()
                .iter()
                .map(move |(method, operation)| {
                    (
                        path.clone(),
                        method.clone(),
                        operation["operationId"].as_str().unwrap().to_owned(),
                    )
                })
        })
        .collect();
    let served: BTreeSet<(String, String, String)> = operations()
        .into_iter()
        .map(|operation| {
            (
                operation.path.to_owned(),
                operation.method.to_owned(),
                operation.id.to_owned(),
            )
        })
        .collect();
    assert_eq!(served, described);
}

#[test]
fn every_operation_needs_the_scope_of_its_rule() {
    let document = document();
    let declared: BTreeSet<&str> =
        document["components"]["securitySchemes"]["smart"]["flows"]["authorizationCode"]["scopes"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
    for operation in operations() {
        let described = &document["paths"][operation.path][operation.method];
        let expected = scopes(operation.path, operation.method);
        let security: Vec<_> = expected
            .iter()
            .map(|scope| serde_json::json!({ "smart": [scope] }))
            .collect();
        assert_eq!(
            serde_json::json!(security),
            described["security"],
            "{} {}",
            operation.method,
            operation.path
        );
        for scope in &expected {
            assert!(declared.contains(scope.as_str()), "{scope}");
        }
    }
}

#[test]
fn every_refusal_is_a_problem_and_every_code_is_documented() {
    let document = document();
    let responses = document["components"]["responses"].as_object().unwrap();
    let mut documented = BTreeSet::new();
    for (name, response) in responses {
        assert_eq!(
            "#/components/schemas/Problem",
            response["content"]["application/problem+json"]["schema"]["$ref"],
            "{name}"
        );
        let text = response["description"].as_str().unwrap();
        for code in &proc::ALL {
            if text.contains(code.code()) {
                documented.insert(code.code().to_owned());
            }
        }
    }
    for code in &proc::ALL {
        assert!(
            documented.contains(code.code()),
            "{} is documented",
            code.code()
        );
    }
    for operation in operations() {
        let described = &document["paths"][operation.path][operation.method]["responses"];
        for (status, response) in described.as_object().unwrap() {
            if status.starts_with('4') || status.starts_with('5') {
                let reference = response["$ref"].as_str().unwrap();
                let name = reference.trim_start_matches("#/components/responses/");
                assert!(responses.contains_key(name), "{reference}");
            }
        }
    }
}

#[test]
fn the_problem_schema_documents_every_problem_type_by_uri_title_and_status() {
    let document = document();
    let documented: Vec<(String, String, u64)> =
        document["components"]["schemas"]["Problem"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|branch| {
                assert_eq!(
                    serde_json::json!(["type", "title", "status"]),
                    branch["required"],
                    "{branch}"
                );
                let properties = &branch["properties"];
                (
                    properties["type"]["const"].as_str().unwrap().to_owned(),
                    properties["title"]["const"].as_str().unwrap().to_owned(),
                    properties["status"]["const"].as_u64().unwrap(),
                )
            })
            .collect();
    let defined: Vec<(String, String, u64)> = Kind::ALL
        .into_iter()
        .map(|kind| {
            (
                format!("{BASE}{}", kind.slug()),
                kind.title().to_owned(),
                u64::from(kind.status().as_u16()),
            )
        })
        .collect();
    assert_eq!(defined, documented);
}

#[test]
fn every_change_names_if_match_and_answers_a_missing_one_400_and_a_stale_one_412() {
    let document = document();
    for (path, method) in [
        ("/task_execution/{uid}/transition", "post"),
        ("/work_plan_execution/{uid}/status", "post"),
        ("/deployment/{deployment_id}", "put"),
    ] {
        let operation = &document["paths"][path][method];
        let parameters = operation["parameters"].as_array().unwrap();
        assert!(
            parameters
                .iter()
                .any(|parameter| parameter["name"] == "If-Match"
                    && parameter["in"] == "header"
                    && parameter["required"] == true),
            "{path}"
        );
        assert_eq!(
            "#/components/responses/Stale", operation["responses"]["412"]["$ref"],
            "{path}"
        );
        assert_eq!(
            "#/components/responses/BadRequest", operation["responses"]["400"]["$ref"],
            "{path}"
        );
        assert!(operation["responses"]["428"].is_null(), "{path}");
    }
}

#[test]
fn no_path_uses_the_operation_form() {
    for operation in operations() {
        assert!(!operation.path.contains('$'), "{}", operation.path);
    }
}

/// A deserializer that records the fields a struct's `Deserialize` impl
/// names and reads nothing.
struct Fields<'a>(&'a std::cell::Cell<&'static [&'static str]>);

impl<'de> serde::Deserializer<'de> for Fields<'_> {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(serde::de::Error::custom("only a struct is read"))
    }

    fn deserialize_struct<V: serde::de::Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        self.0.set(fields);
        Err(serde::de::Error::custom("the fields are recorded"))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier
        ignored_any
    }
}

#[test]
fn the_callback_body_schema_has_exactly_the_members_the_body_reads() {
    let named = std::cell::Cell::new(&[][..]);
    let recorded =
        <crate::callback::Body as serde::Deserialize>::deserialize(Fields(&named)).is_err();
    assert!(recorded, "the capture reads no value");
    let read: BTreeSet<&str> = named.get().iter().copied().collect();
    let document = document();
    let schema = &document["components"]["schemas"]["CallbackBody"];
    let described: BTreeSet<&str> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(read, described);
    assert_eq!(Value::Bool(false), schema["additionalProperties"]);
    assert_eq!(
        "#/components/schemas/CallbackBody",
        document["paths"]["/callback_notification"]["post"]["requestBody"]["content"]["application/json"]
            ["schema"]["$ref"]
    );
}
