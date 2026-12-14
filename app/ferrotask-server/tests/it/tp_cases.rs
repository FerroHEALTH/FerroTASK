// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cases of FerroTASK's PROC 2.0.0 conformance corpus
//! (`conformance/tp-cases/`) whose `runner` is `server`: the worklist and
//! population rules, run against PostgreSQL over the REST binding, with the
//! caller's CDR answering which EHRs its token reads, and held to the
//! corpus's pass list. Each case skips without `FERROTASK_E2E=1`;
//! `ferrotask-tp`'s `conformance` test counts these rules as covered.
//!
//! A case is our own format, no specification governs it: a rule, a title,
//! the definition `document`, the `executions` created and activated, each
//! for the EHR its label names at its instant `at`, the labels of the EHRs
//! the caller's CDR answers `404` for (`cdr_refuses`), the performer
//! `roles` the caller holds, and steps. `query_worklist` asks the worklist
//! with the step's `query` string, by `POST` of its `filter` when it has
//! one, and with `continue` passes the continuation the last page named; `query_population` asks `GET /work_plan_execution` with its
//! `query`; `set_status` moves the execution its label names `to` a status.
//! A step's outcome holds only what its `expect` names: the HTTP `status`,
//! the worklist `entries` (each `label:item`), its `offset`, its `total`
//! header, whether it `continues` by naming a continuation, and the
//! population `counts` with the one
//! definition left out.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner reads member by member"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ferrotask_cds::trust::Keyring;
use ferrotask_server::api::BASE;
use ferrotask_server::scheduler::Service;
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::rights::Person;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use reqwest::StatusCode;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::api_e2e::{adapter_at, answer, serve_as};
use crate::settings_e2e::{Stores, admitted, stores};
use crate::worklist_e2e::{approve, execute, execution_of};

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/tp-cases")
}

/// Every server case under `dir`, by its path relative to the corpus.
fn server_cases(dir: &Path, out: &mut BTreeMap<String, Value>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            server_cases(&path, out);
        } else if path.to_string_lossy().ends_with(".case.json") {
            let case: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            if case["runner"] == "server" {
                let relative = path.strip_prefix(corpus()).unwrap();
                out.insert(relative.to_string_lossy().into_owned(), case);
            }
        }
    }
}

/// The EHR an execution's label names.
fn ehr_of(label: &str) -> String {
    let index = label
        .bytes()
        .fold(0_u32, |sum, byte| sum * 31 + u32::from(byte));
    format!("7a4c2e91-5b3d-4f6a-8c1e-{index:012x}")
}

/// The body of an EHR the CDR reads.
fn ehr_body(ehr: &str) -> Value {
    json!({
        "system_id": {"value": "9624982A-9F42-41A5-9318-AE13D5F5031F"},
        "ehr_id": {"value": ehr},
        "ehr_status": {"id": {"_type": "OBJECT_VERSION_ID",
            "value": "8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1"},
            "namespace": "local", "type": "EHR_STATUS"},
        "ehr_access": {"id": {"_type": "OBJECT_VERSION_ID",
            "value": "59a8d0ac-140e-4feb-b2d6-af99f8e68af8::cdr.example::1"},
            "namespace": "local", "type": "EHR_ACCESS"},
        "time_created": {"value": "2026-12-11T09:00:00+01:00"}
    })
}

/// One case's server, its store and CDR, and the label of each execution
/// by uid.
struct Run {
    _stores: Stores,
    client: reqwest::Client,
    base: String,
    labels: BTreeMap<String, String>,
    continuation: std::sync::Mutex<Option<String>>,
    _cdr: MockServer,
    _token: MockServer,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Run {
    fn url(&self, path: &str) -> String {
        format!("{}{BASE}{path}", self.base)
    }

    /// The uid of the execution `label` names.
    fn uid(&self, label: &str) -> &str {
        self.labels
            .iter()
            .find_map(|(uid, named)| (named == label).then_some(uid.as_str()))
            .unwrap()
    }

    async fn query_worklist(&self, step: &Value, got: &mut serde_json::Map<String, Value>) {
        let mut query = step["query"].as_str().unwrap_or_default().to_owned();
        if step["continue"] == true {
            let token = self.continuation.lock().unwrap().clone().unwrap();
            query.push_str("&continuation=");
            query.push_str(&token);
        }
        let url = self.url(&format!("/worklist?{query}"));
        let request = match step.get("filter") {
            Some(filter) => self.client.post(url).json(filter),
            None => self.client.get(url),
        };
        let response = request.send().await.unwrap();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map_or(Value::Null, |value| Value::from(value.to_str().unwrap()))
        };
        let (total, next) = (
            header("openehr-total-count"),
            header("openehr-continuation"),
        );
        *self.continuation.lock().unwrap() = next.as_str().map(str::to_owned);
        let (status, body) = answer(response).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
        let entries = body["entries"].as_array().cloned().unwrap_or_default();
        let named = entries
            .iter()
            .map(|entry| {
                let execution = entry["work_plan_execution"]["value"].as_str().unwrap();
                let label = self.labels.get(execution).map_or(execution, String::as_str);
                Value::from(format!("{label}:{}", entry["item_id"].as_str().unwrap()))
            })
            .collect();
        got.insert("entries".to_owned(), Value::Array(named));
        got.insert("total".to_owned(), total);
        got.insert("offset".to_owned(), body["offset"].clone());
        got.insert("continues".to_owned(), Value::from(!next.is_null()));
    }

    async fn query_population(&self, step: &Value, got: &mut serde_json::Map<String, Value>) {
        let query = step["query"].as_str().unwrap_or_default();
        let url = self.url(&format!("/work_plan_execution?{query}"));
        let (status, body) = answer(self.client.get(url).send().await.unwrap()).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
        let counts = body
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut row| {
                let row = row.as_object_mut().unwrap();
                row.remove("_type");
                row.remove("definition");
                row.retain(|_, value| !value.is_null());
                Value::Object(row.clone())
            })
            .collect();
        got.insert("counts".to_owned(), Value::Array(counts));
    }

    async fn set_status(&self, step: &Value, got: &mut serde_json::Map<String, Value>) {
        let path = format!(
            "/work_plan_execution/{}",
            self.uid(step["execution"].as_str().unwrap())
        );
        let read = self.client.get(self.url(&path)).send().await.unwrap();
        assert_eq!(StatusCode::OK, read.status(), "the execution reads");
        let tag = read.headers()["etag"].to_str().unwrap().to_owned();
        let response = self
            .client
            .post(self.url(&format!("{path}/status")))
            .header("If-Match", tag)
            .json(&json!({"to_status": step["to"]}))
            .send()
            .await
            .unwrap();
        let (status, _) = answer(response).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
    }
}

/// Creates and activates the case's executions over a store with its
/// definition approved, and serves the API to a caller holding its
/// `roles` whose CDR refuses the EHRs `cdr_refuses` names.
async fn start(case: &Value) -> Run {
    let stores = stores().await;
    seed_settings(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let plan: WorkPlan = serde_json::from_value(case["definition"]["document"].clone()).unwrap();
    approve(&stores, &plan).await;
    let cdr = MockServer::start().await;
    let refused: Vec<&str> = case["cdr_refuses"]
        .as_array()
        .map(|refused| {
            refused
                .iter()
                .map(|label| label.as_str().unwrap())
                .collect()
        })
        .unwrap_or_default();
    let mut labels = BTreeMap::new();
    for (index, execution) in case["executions"].as_array().unwrap().iter().enumerate() {
        let label = execution["ehr"].as_str().unwrap();
        let ehr = ehr_of(label);
        let at = execution["at"].as_str().unwrap();
        execute(&stores.application, (&plan, at), index, &ehr).await;
        labels.insert(execution_of(index).to_string(), label.to_owned());
        let answer = if refused.contains(&label) {
            ResponseTemplate::new(404)
        } else {
            ResponseTemplate::new(200).set_body_json(ehr_body(&ehr))
        };
        Mock::given(method("GET"))
            .and(path(format!("/ehr/{ehr}")))
            .respond_with(answer)
            .mount(&cdr)
            .await;
    }
    let (log, _records) = crate::access::memory();
    let (system, token) =
        crate::reference_cdr_auth_e2e::adapter_over(&cdr.uri(), "unchecked".to_owned(), {
            ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap()
        })
        .await;
    let service = Service::new(
        "ferrotask".to_owned(),
        system,
        &crate::access::recorder(&log),
    );
    let (base, server) = serve_as(
        &stores,
        service,
        (adapter_at(&cdr.uri()), Keyring::default()),
        &log,
        Person::new("nurse", []),
        case["roles"].as_array().cloned().unwrap_or_default(),
    )
    .await;
    Run {
        _stores: stores,
        client: reqwest::Client::new(),
        base,
        labels,
        continuation: std::sync::Mutex::default(),
        _cdr: cdr,
        _token: token,
        server,
    }
}

/// Runs `case`, failing at the first step whose outcome differs from what
/// it `expect`s.
async fn run(case: &Value) -> Result<(), String> {
    let run = start(case).await;
    for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let mut got = serde_json::Map::new();
        match step["action"].as_str().unwrap_or_default() {
            "query_worklist" => run.query_worklist(step, &mut got).await,
            "query_population" => run.query_population(step, &mut got).await,
            "set_status" => run.set_status(step, &mut got).await,
            other => return Err(format!("step {index}: no action {other}")),
        }
        let expect = step["expect"].as_object().unwrap();
        got.retain(|name, _| expect.contains_key(name));
        if &got != expect {
            return Err(format!(
                "step {index}: expected {}, got {}",
                Value::Object(expect.clone()),
                Value::Object(got)
            ));
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_server_cases_hold_to_the_pass_list() {
    if !admitted("the_server_cases_hold_to_the_pass_list") {
        return;
    }
    let mut cases = BTreeMap::new();
    server_cases(&corpus().join("cases"), &mut cases);
    assert!(!cases.is_empty(), "the corpus holds server cases");
    let list = std::fs::read_to_string(corpus().join("pass-list.txt")).unwrap();
    let mut problems = Vec::new();
    for (path, case) in &cases {
        let listed = list.lines().any(|line| line == path);
        match (Box::pin(run(case)).await, listed) {
            (Ok(()), true) => {}
            (Ok(()), false) => problems.push(format!("{path} passes and is not listed")),
            (Err(error), true) => problems.push(format!("{path} is listed and fails: {error}")),
            (Err(error), false) => problems.push(format!("{path} fails: {error}")),
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
