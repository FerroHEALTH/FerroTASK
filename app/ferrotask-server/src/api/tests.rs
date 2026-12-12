// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `OpenAPI` document against the routes the router serves.

#![expect(
    clippy::disallowed_types,
    reason = "the OpenAPI document is read as JSON, the seam it is published at"
)]

use std::collections::BTreeSet;

use serde_json::Value;

use super::problem::{BASE, Kind};
use super::routes;

/// The document as committed beside the crate.
fn document() -> Value {
    serde_json::from_str(include_str!("../../openapi.json")).unwrap()
}

/// The SMART product scope the guard holds a route to: its resource
/// group's, by the first path segment, read for `GET` and write otherwise.
fn scope(path: &str, method: &str) -> String {
    let segment = path.trim_start_matches('/').split('/').next().unwrap();
    let group = crate::smart::table::GROUPS
        .iter()
        .find(|group| group.segment == segment)
        .unwrap_or_else(|| panic!("{segment} is no group the guard holds"));
    let method = if method == "get" {
        http::Method::GET
    } else {
        http::Method::POST
    };
    group.scope(&method).to_owned()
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
    let served: BTreeSet<(String, String, String)> = routes()
        .operations()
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
fn every_operation_needs_the_scope_of_its_group() {
    let document = document();
    let declared: BTreeSet<&str> =
        document["components"]["securitySchemes"]["smart"]["flows"]["authorizationCode"]["scopes"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
    for operation in routes().operations() {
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
fn every_refusal_is_a_problem_and_every_problem_type_is_documented() {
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
        for kind in Kind::ALL {
            let (slug, _, _) = kind.definition();
            if text.contains(slug) {
                documented.insert(slug);
            }
        }
    }
    for kind in Kind::ALL {
        let (slug, _, _) = kind.definition();
        assert!(documented.contains(slug), "{BASE}{slug} is documented");
    }
    for operation in routes().operations() {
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
fn a_transition_names_if_match_and_answers_a_stale_one_with_412() {
    let document = document();
    let transition = &document["paths"]["/tasks/{uid}/$transition"]["post"];
    let parameters = transition["parameters"].as_array().unwrap();
    assert!(
        parameters
            .iter()
            .any(|parameter| parameter["name"] == "If-Match"
                && parameter["in"] == "header"
                && parameter["required"] == true)
    );
    assert_eq!(
        "#/components/responses/Stale",
        transition["responses"]["412"]["$ref"]
    );
    assert_eq!(
        "#/components/responses/PreconditionRequired",
        transition["responses"]["428"]["$ref"]
    );
}
