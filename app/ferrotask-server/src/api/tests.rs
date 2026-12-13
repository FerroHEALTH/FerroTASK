// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `OpenAPI` document against the routes the router serves.

#![expect(
    clippy::disallowed_types,
    reason = "the OpenAPI document is read as JSON, the seam it is published at"
)]

use std::collections::BTreeSet;

use serde_json::Value;

use super::error::proc;
use super::operations;
use crate::smart::table::{Place, place};

/// The document as committed beside the crate.
fn document() -> Value {
    serde_json::from_str(include_str!("../../openapi.json")).unwrap()
}

/// The SMART on openEHR scope that grants a route for every resource to a
/// user, by the access table's rule of its method and template.
fn scope(path: &str, method: &str) -> String {
    let route = format!("{}{path}", super::BASE);
    let method = http::Method::from_bytes(method.to_ascii_uppercase().as_bytes()).unwrap();
    let Place::Rule(rule) = place(&method, Some(&route), &route) else {
        panic!("{method} {path} is named by no rule of the access table");
    };
    rule.example_scope()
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
        let expected = scope(operation.path, operation.method);
        assert_eq!(
            serde_json::json!([{ "smart": [expected] }]),
            described["security"],
            "{} {}",
            operation.method,
            operation.path
        );
        assert!(declared.contains(expected.as_str()), "{expected}");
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
