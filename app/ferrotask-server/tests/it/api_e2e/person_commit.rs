// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a person commits through the API, at a CDR no engine commit has
//! reached (#1505): the deployment of the plan registers the query the
//! commit asks first, and a start registers it again.

use super::*;

use ferrotask_cdr::commit::point;
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_server::registration;

/// A case whose [`work_plan`] is loaded and approved.
async fn approved_plan() -> Case {
    let case = Box::pin(case()).await;
    approved(&case, &work_plan("1.0.0", "API note")).await;
    case
}

/// Loads and approves `plan`.
async fn approved(case: &Case, plan: &Value) {
    let (status, loaded) = case.post("/definition", plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
}

/// A case whose [`work_plan`] is deployed.
async fn deployed_plan() -> Case {
    let case = Box::pin(approved_plan()).await;
    case.deployed("1.0.0").await;
    case
}

// NOTE: docs/architecture.md section 9.4: every commit asks the CDR for its commit key by a stored query first.
#[tokio::test]
async fn a_person_commits_where_no_engine_commit_ran_before() {
    const CASE: &str = "a_person_commits_where_no_engine_commit_ran_before";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(first_commit())).await;
}

/// What finishes `record`: the composition the template's example makes.
async fn finish(case: &Case) -> Value {
    let mut composition = Value::Null;
    crate::commit_e2e::template_shaped(&adapter(&case.cdr), |example| {
        composition = example.clone();
        example
    })
    .await;
    json!({"transition": "finish", "composition": composition})
}

/// Moves `task` by `body` through the API at `base`, answering the status
/// and the body.
async fn moved(case: &Case, base: &str, task: &str, body: &Value) -> (StatusCode, Value) {
    let tag = case.tag(task).await;
    let (status, answer, _) = call(
        case,
        base,
        reqwest::Method::POST,
        &format!("{task}/transition"),
        Some(&tag),
        Some(body),
    )
    .await;
    (status, answer)
}

/// An active execution of the deployed plan whose `record` is underway: the
/// execution's uid and the path of the task.
async fn underway(case: &Case) -> (String, String) {
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (record, _) = item(case, &execution, "record").await;
    let task = format!("/task_execution/{record}");
    let (status, answer) = moved(case, &case.base, &task, &json!({"transition": "commence"})).await;
    assert_eq!(StatusCode::CREATED, status, "{answer}");
    (execution, task)
}

/// How many compositions the CDR holds in the case's EHR.
async fn held(case: &Case) -> Option<usize> {
    let held: Value = case
        .client
        .post(format!("{}/query/aql", case.cdr.base_url()))
        .json(&json!({"q": format!(
            "SELECT c/uid/value FROM EHR e[ehr_id/value='{}'] CONTAINS COMPOSITION c",
            case.ehr_id
        )}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    held["rows"].as_array().map(Vec::len)
}

async fn first_commit() {
    let case = Box::pin(deployed_plan()).await;
    let (execution, task) = underway(&case).await;
    let (status, answer) = moved(&case, &case.base, &task, &finish(&case).await).await;
    assert_eq!(StatusCode::CREATED, status, "{answer}");
    let (_, state) = item(&case, &execution, "record").await;
    assert_eq!("completed", state);
    assert_eq!(
        Some(1),
        held(&case).await,
        "the CDR holds the one composition the person wrote"
    );
}

#[tokio::test]
async fn a_start_registers_the_query_the_commits_of_a_deployed_plan_ask_first() {
    if !admitted("a_start_registers_the_query_the_commits_of_a_deployed_plan_ask_first") {
        return;
    }
    let case = Box::pin(deployed_plan()).await;
    let catalog = StoreCatalog::new(case.stores.application.clone(), Keyring::default());
    let queries = registration::deployed(&case.stores.application, &catalog)
        .await
        .unwrap();
    assert!(
        queries.contains(&point::key_query(point::Reads::Latest)),
        "the key query is among those a start registers: {queries:?}"
    );
}

/// The API for a person whose token carries `user/composition-*.r` and
/// `user/aql-*.s` alone, the widest FerroSMART 0.27.1 gives: its CDR answers
/// `403` where the case's needs another scope, and passes every other call on.
/// Answers the API's base URL.
async fn under_a_narrow_ceiling(case: &mut Case) -> String {
    let url = url::Url::parse(case.cdr.base_url()).unwrap();
    let (origin, client) = (url.origin().ascii_serialization(), case.client.clone());
    let app = Router::new().fallback(async move |request: axum::extract::Request| {
        let (parts, body) = request.into_parts();
        let path = parts.uri.path();
        if (parts.method == reqwest::Method::PUT && path.contains("/definition/query/"))
            || path.contains("/definition/template/")
            || path.ends_with("/contribution")
        {
            return http::Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(axum::body::Body::empty())
                .unwrap();
        }
        let mut headers = parts.headers;
        headers.remove(http::header::HOST);
        let answer = client
            .request(parts.method, format!("{origin}{}", parts.uri))
            .headers(headers)
            .body(axum::body::to_bytes(body, usize::MAX).await.unwrap())
            .send()
            .await
            .unwrap();
        let mut passed = http::Response::builder().status(answer.status());
        for (name, value) in answer.headers() {
            if name != http::header::TRANSFER_ENCODING {
                passed = passed.header(name, value);
            }
        }
        passed
            .body(axum::body::Body::from(answer.bytes().await.unwrap()))
            .unwrap()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let narrow = format!("http://{}{}", listener.local_addr().unwrap(), url.path());
    case.servers.push(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let (base, server) = serve(
        &case.stores,
        case.service.clone(),
        (adapter_at(&narrow), PUBLISHER.keyring()),
        &case.log,
    )
    .await;
    case.servers.push(server);
    base
}

/// Asserts that `answer` says what the CDR refused, the `scope` it needs and
/// the setting that names it.
fn names_the_scope(answer: &Value, scope: &str) {
    let detail = answer["detail"].as_str().unwrap();
    assert_eq!("P-CDR", code(answer), "{answer}");
    assert!(
        detail.contains(scope) && detail.contains("scope_ceiling"),
        "{answer}"
    );
}

#[tokio::test]
async fn under_a_narrow_ceiling_a_plan_with_a_template_is_not_deployed_and_the_answer_says_why() {
    const CASE: &str =
        "under_a_narrow_ceiling_a_plan_with_a_template_is_not_deployed_and_the_answer_says_why";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(refused_deployment())).await;
}

/// The body of the refused deployment's case.
async fn refused_deployment() {
    let mut case = Box::pin(approved_plan()).await;
    let base = under_a_narrow_ceiling(&mut case).await;
    let post = (reqwest::Method::POST, "/deployment");
    let (status, _, answer) = send(&case, &base, post, (None, None), Some(&deploy("1.0.0"))).await;
    assert_eq!(StatusCode::BAD_GATEWAY, status, "{answer}");
    names_the_scope(&answer, "user/aql-*.cr");
    let (status, refused) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "nothing is deployed: {refused}"
    );
}

#[tokio::test]
async fn under_a_narrow_ceiling_a_plan_without_a_template_is_deployed() {
    const CASE: &str = "under_a_narrow_ceiling_a_plan_without_a_template_is_deployed";
    if !admitted(CASE) {
        return;
    }
    let mut case = Box::pin(case()).await;
    let mut plan = work_plan("1.0.0", "API rounds");
    plan["plans"][0]["body"]["members"][0]
        .as_object_mut()
        .unwrap()
        .remove("action");
    approved(&case, &plan).await;
    let base = under_a_narrow_ceiling(&mut case).await;
    let post = (reqwest::Method::POST, "/deployment");
    let (status, _, answer) = send(&case, &base, post, (None, None), Some(&deploy("1.0.0"))).await;
    assert_eq!(StatusCode::CREATED, status, "{answer}");
}

#[tokio::test]
async fn under_a_narrow_ceiling_a_persons_commit_writes_nothing_and_the_answer_says_why() {
    const CASE: &str =
        "under_a_narrow_ceiling_a_persons_commit_writes_nothing_and_the_answer_says_why";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(refused_commit())).await;
}

/// The body of the refused commit's case.
async fn refused_commit() {
    let mut case = Box::pin(deployed_plan()).await;
    let base = under_a_narrow_ceiling(&mut case).await;
    let (execution, task) = underway(&case).await;
    let (status, answer) = moved(&case, &base, &task, &finish(&case).await).await;
    assert_eq!(StatusCode::BAD_GATEWAY, status, "{answer}");
    names_the_scope(&answer, "user/template-*.r");
    let (_, state) = item(&case, &execution, "record").await;
    assert_eq!("underway", state, "the task waits for the person");
    assert_eq!(Some(0), held(&case).await, "nothing is written");
}
