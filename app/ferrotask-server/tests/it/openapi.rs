// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `OpenAPI` document against the routes the router serves.

#![expect(
    clippy::disallowed_types,
    reason = "the OpenAPI document is read as JSON, the seam it is published at"
)]

use std::collections::BTreeSet;

use http::StatusCode;
use serde_json::Value;

use ferrotask_operator_api::sort::{
    self, ActionKey, DefinitionKey, DeploymentKey, Direction, ExecutionKey, Key, RateKey,
};
use ferrotask_server::api::error::{BASE, Kind, proc};
use ferrotask_server::api::{Operation, operations};
use ferrotask_server::smart::table::{Place, Surface, place};

/// The REST API's document as committed beside the crate.
fn document() -> Value {
    serde_json::from_str(include_str!("../../openapi.json")).unwrap()
}

/// Each API with its document and the operations it serves.
fn surfaces() -> [(Surface, Value, Vec<Operation>); 2] {
    [
        (Surface::Rest, document(), operations()),
        (
            Surface::Operator,
            serde_json::from_str(include_str!("../../openapi-operator.json")).unwrap(),
            ferrotask_server::api::operator::routes().operations(),
        ),
    ]
}

/// The SMART on openEHR scopes that grant a route for every resource to a
/// user, one per family its rule names, by the access table's rule of its
/// method and template.
fn scopes(surface: Surface, path: &str, method: &str) -> Vec<String> {
    let route = format!("{}{path}", surface.base());
    let method = http::Method::from_bytes(method.to_ascii_uppercase().as_bytes()).unwrap();
    let Place::Rule(rule) = place(&method, Some(&route), &route) else {
        panic!("{method} {path} is named by no rule of the access table");
    };
    rule.example_scopes()
}

#[test]
fn each_document_is_openapi_3_1_under_its_base() {
    for (surface, document, _) in surfaces() {
        assert!(
            document["openapi"].as_str().unwrap().starts_with("3.1."),
            "{}",
            document["openapi"]
        );
        assert_eq!(surface.base(), document["servers"][0]["url"]);
    }
}

#[test]
fn every_route_is_in_the_document_and_every_operation_is_a_route() {
    for (surface, document, served) in surfaces() {
        routes_described(surface, &document, served);
    }
}

/// Holds the operations `served` under `surface` equal to those `document`
/// describes.
fn routes_described(surface: Surface, document: &Value, served: Vec<Operation>) {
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
    let served: BTreeSet<(String, String, String)> = served
        .into_iter()
        .map(|operation| {
            (
                operation.path.to_owned(),
                operation.method.to_owned(),
                operation.id.to_owned(),
            )
        })
        .collect();
    assert_eq!(served, described, "{surface:?}");
}

#[test]
fn every_operation_needs_the_scope_of_its_rule() {
    for (surface, document, served) in surfaces() {
        scopes_described(surface, &document, served);
    }
}

/// Holds each operation of `served` under `surface` to the scope its rule
/// names in `document`.
fn scopes_described(surface: Surface, document: &Value, served: Vec<Operation>) {
    let declared: BTreeSet<&str> =
        document["components"]["securitySchemes"]["smart"]["flows"]["authorizationCode"]["scopes"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
    for operation in served {
        let described = &document["paths"][operation.path][operation.method];
        let expected = scopes(surface, operation.path, operation.method);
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
        ("/deployment/{deployment_id}", "delete"),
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

/// The fields the `Deserialize` impl of the struct `T` names.
fn fields<T: serde::de::DeserializeOwned>() -> BTreeSet<&'static str> {
    let named = std::cell::Cell::new(&[][..]);
    let recorded = T::deserialize(Fields(&named)).is_err();
    assert!(recorded, "the capture reads no value");
    named.get().iter().copied().collect()
}

#[test]
fn the_callback_body_schema_has_exactly_the_members_the_body_reads() {
    let read = fields::<ferrotask_server::callback::Body>();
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

#[test]
fn each_operator_document_schema_has_exactly_the_members_its_type_writes() {
    use ferrotask_operator_api::{execution, governance, history};
    let [_, (_, document, _)] = surfaces();
    let schemas = &document["components"]["schemas"];
    for (name, written) in [
        ("ExecutionPage", fields::<execution::ExecutionPage>()),
        ("ExecutionSummary", fields::<execution::ExecutionSummary>()),
        ("ExecutionCounts", fields::<execution::ExecutionCounts>()),
        ("Attention", fields::<execution::Attention>()),
        ("AttentionTask", fields::<execution::AttentionTask>()),
        ("DailyCounts", fields::<governance::DailyCounts>()),
        ("DayCount", fields::<governance::DayCount>()),
        (
            "WorkPlanExecution",
            fields::<execution::WorkPlanExecution>(),
        ),
        (
            "TaskPlanExecution",
            fields::<execution::TaskPlanExecution>(),
        ),
        ("ItemExecution", fields::<execution::ItemExecution>()),
        ("Proposal", fields::<execution::Proposal>()),
        ("Hold", fields::<execution::Hold>()),
        ("Code", fields::<execution::Code>()),
        ("HistoryPage", fields::<history::HistoryPage>()),
        ("HistoryEvent", fields::<history::HistoryEvent>()),
        ("DeploymentPage", fields::<governance::DeploymentPage>()),
        (
            "DeploymentSummary",
            fields::<governance::DeploymentSummary>(),
        ),
        ("QueueReport", fields::<governance::QueueReport>()),
        ("CommitQueue", fields::<governance::CommitQueue>()),
        ("CommitPointPage", fields::<governance::CommitPointPage>()),
        ("WaitingCommit", fields::<governance::WaitingCommit>()),
        ("DispatchQueue", fields::<governance::DispatchQueue>()),
        ("DeliveryQueue", fields::<governance::DeliveryQueue>()),
        ("JournalQueue", fields::<governance::JournalQueue>()),
        ("SchedulerState", fields::<governance::SchedulerState>()),
        ("RatePage", fields::<governance::RatePage>()),
        ("ArtefactRate", fields::<governance::ArtefactRate>()),
        ("ActionPage", fields::<governance::ActionPage>()),
        ("OperatorAction", fields::<governance::OperatorAction>()),
    ] {
        let described: BTreeSet<&str> = schemas[name]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(written, described, "{name}");
        assert_eq!(
            Value::Bool(false),
            schemas[name]["additionalProperties"],
            "{name}"
        );
    }
}

#[test]
fn every_operator_refusal_is_a_problem() {
    let [_, (_, document, served)] = surfaces();
    let responses = document["components"]["responses"].as_object().unwrap();
    for (name, response) in responses {
        assert_eq!(
            "#/components/schemas/Problem",
            response["content"]["application/problem+json"]["schema"]["$ref"],
            "{name}"
        );
    }
    for operation in served {
        let described = &document["paths"][operation.path][operation.method]["responses"];
        for status in ["401", "403", "503"] {
            let reference = described[status]["$ref"].as_str().unwrap();
            let name = reference.trim_start_matches("#/components/responses/");
            assert!(responses.contains_key(name), "{reference}");
        }
    }
}

/// The keys `K` sorts by, as the query parameter names them.
pub(crate) fn keys<K: Key>() -> Vec<&'static str> {
    K::ALL.iter().map(|key| key.as_str()).collect()
}

#[test]
fn each_operator_list_names_the_keys_it_sorts_by_and_both_directions() {
    let document: Value =
        serde_json::from_str(include_str!("../../openapi-operator.json")).unwrap();
    for (path, expected) in [
        ("/work_plan_execution", keys::<ExecutionKey>()),
        ("/deployment", keys::<DeploymentKey>()),
        ("/acceptance_rate", keys::<RateKey>()),
        ("/operator_action", keys::<ActionKey>()),
    ] {
        names_its_sort(&document, path, &expected);
    }
}

#[test]
fn the_artefact_list_names_the_keys_it_sorts_by_and_both_directions() {
    names_its_sort(&document(), "/definition", &keys::<DefinitionKey>());
}

/// Holds the `GET` of `path` in `document` to a `sort` parameter that
/// names `expected`, an `order` that names both directions, and a
/// documented `400`.
fn names_its_sort(document: &Value, path: &str, expected: &[&str]) {
    let parameters = document["paths"][path]["get"]["parameters"]
        .as_array()
        .unwrap();
    let named = |name: &str| -> Vec<String> {
        let parameter = parameters
            .iter()
            .find(|parameter| parameter["name"] == name && parameter["in"] == "query")
            .unwrap_or_else(|| panic!("{path} names no {name} parameter"));
        parameter["schema"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(expected, named(sort::SORT), "{path}");
    assert_eq!(
        Direction::ALL.map(Direction::as_str).to_vec(),
        named(sort::ORDER),
        "{path}"
    );
    assert!(
        document["paths"][path]["get"]["responses"]["400"].is_object(),
        "{path} documents the refusal of a sort"
    );
}

#[test]
fn each_route_admits_exactly_the_query_parameters_it_documents() {
    for (surface, document, served) in surfaces() {
        for operation in served {
            let described = &document["paths"][operation.path][operation.method];
            let id = described["operationId"].as_str().unwrap();
            assert_eq!(id, operation.admits.operation, "{surface:?} {id}");
            let query: Vec<&Value> = described["parameters"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|parameter| parameter["in"] == "query")
                .collect();
            let named = |repeats: bool| -> BTreeSet<&str> {
                query
                    .iter()
                    .filter(|parameter| {
                        parameter["description"]
                            .as_str()
                            .is_some_and(|text| text.contains("repeat"))
                            == repeats
                    })
                    .map(|parameter| parameter["name"].as_str().unwrap())
                    .collect()
            };
            let admits = operation.admits;
            assert_eq!(
                named(false),
                admits.once.iter().copied().collect::<BTreeSet<_>>(),
                "{surface:?} {id}: the parameters read once"
            );
            assert_eq!(
                named(true),
                admits.repeated.iter().copied().collect::<BTreeSet<_>>(),
                "{surface:?} {id}: the parameters that repeat"
            );
            assert!(
                described["responses"]["400"]["$ref"].is_string(),
                "{surface:?} {id} documents the refusal of a parameter it does not admit"
            );
        }
    }
}

#[test]
fn each_route_refuses_an_unknown_and_a_repeated_single_use_parameter_by_name() {
    for (surface, _, served) in surfaces() {
        for operation in served {
            let admits = operation.admits;
            let id = admits.operation;
            let every: Vec<String> = admits.names().map(|name| format!("{name}=1")).collect();
            assert!(
                admits.check(Some(&every.join("&"))).is_ok(),
                "{surface:?} {id}"
            );
            let unknown = admits.check(Some("page_size=1")).unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, unknown.status(), "{id}");
            assert!(unknown.message().contains("page_size"), "{id}");
            for name in admits.once {
                let twice = admits
                    .check(Some(&format!("{name}=1&{name}=1")))
                    .unwrap_err();
                assert_eq!(StatusCode::BAD_REQUEST, twice.status(), "{id} {name}");
                assert!(twice.message().contains(name), "{id} {name}");
            }
        }
    }
}

#[test]
fn the_cds_binding_is_every_route_whose_refusal_takes_the_cds_codes() {
    let document = document();
    let documented: BTreeSet<&str> = document["paths"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|item| item.as_object().unwrap().values())
        .filter(|operation| {
            operation["responses"]["400"]["$ref"] == "#/components/responses/CdsBadRequest"
        })
        .map(|operation| operation["operationId"].as_str().unwrap())
        .collect();
    assert_eq!(
        documented,
        ferrotask_server::api::query::CDS_BINDING
            .into_iter()
            .collect::<BTreeSet<_>>()
    );
}

#[test]
fn the_waiting_commit_states_are_the_ones_the_document_names() {
    use ferrotask_operator_api::governance::WaitingState;
    let [_, (_, document, _)] = surfaces();
    let named: Vec<&str> = WaitingState::ALL.map(WaitingState::as_str).to_vec();
    let listed = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|state| state.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        named,
        listed(&document["components"]["schemas"]["WaitingCommit"]["properties"]["state"]["enum"])
    );
    assert_eq!(
        named,
        listed(&document["paths"]["/commit_point"]["get"]["parameters"][0]["schema"]["enum"])
    );
    for state in WaitingState::ALL {
        assert_eq!(
            serde_json::json!(state.as_str()),
            serde_json::to_value(state).unwrap()
        );
    }
}

#[test]
fn the_attention_conditions_are_the_ones_the_document_names_in_their_order() {
    use ferrotask_operator_api::execution::AttentionCondition;
    let [_, (_, document, _)] = surfaces();
    let named: Vec<&str> = AttentionCondition::ALL
        .map(AttentionCondition::as_str)
        .to_vec();
    let listed: Vec<&str> = document["components"]["schemas"]["AttentionCondition"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|condition| condition.as_str().unwrap())
        .collect();
    assert_eq!(named, listed);
    for condition in AttentionCondition::ALL {
        assert_eq!(
            serde_json::json!(condition.as_str()),
            serde_json::to_value(condition).unwrap()
        );
    }
}
