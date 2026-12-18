// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sort of the operator listings and of the definitions area's
//! artefacts: each sortable header posts its key and direction, the console
//! asks the API for that order, and the sort travels in posted forms and
//! the call to the API, never in a browser URL (docs/architecture.md
//! section 12).

use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::sort::{
    ActionKey, DefinitionKey, DeploymentKey, Direction, ExecutionKey, Key, RateKey, Sort,
};
use http::StatusCode;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::governance::mount_governance;
use crate::support::{Console, FIRST_TOKEN};

/// The console page of a list, the API root and route it reads and the
/// empty page that route answers.
struct List {
    page: &'static str,
    root: &'static str,
    route: &'static str,
    empty: &'static str,
}

const EXECUTIONS: List = List {
    page: "/",
    root: OPERATOR,
    route: "/work_plan_execution",
    empty: r#"{"executions":[]}"#,
};

const DEPLOYMENTS: List = List {
    page: "/deployments",
    root: OPERATOR,
    route: "/deployment",
    empty: r#"{"deployments":[]}"#,
};

const RATES: List = List {
    page: "/rates",
    root: OPERATOR,
    route: "/acceptance_rate",
    empty: r#"{"artefacts":[]}"#,
};

const AUDIT: List = List {
    page: "/audit",
    root: OPERATOR,
    route: "/operator_action",
    empty: r#"{"actions":[]}"#,
};

const DEFINITIONS: List = List {
    page: "/definitions",
    root: REST,
    route: "/definition",
    empty: "[]",
};

/// Posts `form` to the page of `list` and returns the page, the API
/// answering only a read in the order `sort` names.
async fn posted<K: Key>(list: &List, form: &[(&str, &str)], sort: Sort<K>) -> String {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{}{}", list.root, list.route)))
        .and(query_param("sort", sort.key.as_str()))
        .and(query_param("order", sort.direction.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(list.empty))
        .with_priority(1)
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    crate::instances::mount_counts(&console, &crate::instances::counts()).await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.post(list.page, &cookie, form).await;
    assert_eq!(StatusCode::OK, response.status(), "{}", list.page);
    body
}

/// Whether some address in `body` carries a sort in its query.
fn in_address(body: &str) -> bool {
    [
        "?sort=",
        "&sort=",
        "&amp;sort=",
        "?order=",
        "&order=",
        "&amp;order=",
    ]
    .iter()
    .any(|query| body.contains(query))
}

/// Holds the page `body` of `list` sorted by `sort` to a sort that stays
/// out of every URL.
fn drawn<K: Key>(list: &List, body: &str, sort: Sort<K>) {
    let aria = match sort.direction {
        Direction::Ascending => "ascending",
        Direction::Descending => "descending",
    };
    assert!(
        body.contains(&format!("aria-sort=\"{aria}\"")),
        "{}: the sorted header says how it is sorted",
        list.page
    );
    assert!(
        body.contains(&format!("name=\"sort\" value=\"{}\"", sort.key.as_str())),
        "{}: a sortable header posts its key",
        list.page
    );
    assert!(
        !in_address(body),
        "{}: no address carries the sort",
        list.page
    );
    assert!(
        !body.contains("method=\"get\""),
        "{}: no listing form submits by GET",
        list.page
    );
}

/// Posts every key of `K` in both directions to the page of `list` and
/// holds each page and each call to the order it names.
async fn every_key<K: Key>(list: &List) {
    for &key in K::ALL {
        for direction in Direction::ALL {
            let sort = Sort { key, direction };
            let body = posted(
                list,
                &[
                    ("sort", key.as_str()),
                    ("order", direction.as_str()),
                    ("size", "20"),
                ],
                sort,
            )
            .await;
            drawn(list, &body, sort);
        }
    }
}

#[tokio::test]
async fn the_executions_listing_posts_each_key_in_both_directions() {
    every_key::<ExecutionKey>(&EXECUTIONS).await;
}

#[tokio::test]
async fn the_deployments_page_posts_each_key_in_both_directions() {
    every_key::<DeploymentKey>(&DEPLOYMENTS).await;
}

#[tokio::test]
async fn the_rates_page_posts_each_key_in_both_directions() {
    every_key::<RateKey>(&RATES).await;
}

#[tokio::test]
async fn the_audit_page_posts_each_key_in_both_directions() {
    every_key::<ActionKey>(&AUDIT).await;
}

#[tokio::test]
async fn the_definitions_listing_posts_each_key_in_both_directions() {
    every_key::<DefinitionKey>(&DEFINITIONS).await;
}

#[tokio::test]
async fn a_listing_with_no_sort_asks_for_the_lists_default_order() {
    let body = posted(&AUDIT, &[], ActionKey::DEFAULT).await;
    drawn(&AUDIT, &body, ActionKey::DEFAULT);
}

#[tokio::test]
async fn a_posted_key_the_list_does_not_sort_by_asks_for_the_default_order() {
    let body = posted(
        &EXECUTIONS,
        &[("sort", "subject"), ("order", "desc")],
        ExecutionKey::DEFAULT,
    )
    .await;
    drawn(&EXECUTIONS, &body, ExecutionKey::DEFAULT);
}

#[tokio::test]
async fn the_pager_and_the_filter_post_the_sort_in_force() {
    let sort = Sort {
        key: ExecutionKey::Status,
        direction: Direction::Descending,
    };
    let body = posted(&EXECUTIONS, &[("sort", "status"), ("order", "desc")], sort).await;
    let carried = body
        .matches("type=\"hidden\" name=\"order\" value=\"desc\"")
        .count();
    assert!(
        carried >= 2,
        "the pager and the status filter each carry the order: {carried}"
    );
    assert!(!in_address(&body), "no address carries the sort");
}
