// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation concurrency per API client (docs/architecture.md section
//! 25.6): an evaluation over its client's bound answers `503` with
//! `Retry-After` behind the guard, and a bound lowered at run time applies
//! to the next call.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::routing::post;
use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrotask_server::config::Config;
use ferrotask_server::limits::{Bounds, Client, Limiter, RETRY_AFTER_SECONDS, evaluations};
use ferrotask_server::settings::schema::Limits;
use ferrotask_server::smart::Smart;
use ferrotask_server::smart::guard::{Roster, guard};
use http::StatusCode;
use tokio::sync::Semaphore;

use crate::smart::{Claims, ISSUER, PUBLIC, ml_dsa, token};

/// Bounds a case changes at run time.
struct Set(Mutex<Limits>);

impl Set {
    fn api(&self, bound: u32) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .per_api_client = bound;
    }
}

impl Bounds for Set {
    fn limits(&self) -> Option<Limits> {
        Some(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
    }
}

/// An evaluation route that runs until `release` gives it a permit, behind
/// `limiter` and the guard trusting `key`.
async fn serve(
    key: &AssertionKey,
    limiter: Limiter,
    release: Arc<Semaphore>,
) -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let jwks = dir.path().join("jwks.json");
    std::fs::File::create(&jwks)
        .unwrap()
        .write_all(jwk_set(&[key]).to_string().as_bytes())
        .unwrap();
    let text = format!(
        "[auth]\nadministrator_claim = \"ferrotask-admin\"\npublic_url = \"{PUBLIC}\"\n\
         [auth.issuer.main]\nissuer = \"{ISSUER}\"\njwks_file = \"{}\"\n",
        jwks.display()
    );
    let config = Config::from_sources(Some(&text), &BTreeMap::new()).unwrap();
    let smart = Smart::new(&config.auth.resolve().unwrap()).unwrap();
    let routes = Router::new()
        .route(
            "/ferrotask/rest/openehr/v1/ehr/{ehr_id}/evaluation",
            post(move || {
                let release = Arc::clone(&release);
                async move {
                    release.acquire().await.unwrap().forget();
                    "evaluated"
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(limiter, evaluations));
    let roles: Arc<dyn Roster> = Arc::new(Claims::default());
    let app = guard(routes, &smart, roles, "");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        format!("http://{address}/ferrotask/rest/openehr/v1/ehr/e1/evaluation"),
        dir,
    )
}

/// Waits until `limiter` counts `count` evaluations of the test's client.
async fn in_flight(limiter: &Limiter, count: u32) {
    let client = Client::Api("worklist-app".to_owned());
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while limiter.in_flight(&client) != count {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the evaluations reach the route");
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the problem is read as JSON, the wire seam it is answered at"
)]
async fn an_evaluation_over_its_client_s_bound_answers_503_with_retry_after() {
    let key = ml_dsa("pq-1");
    let set = Arc::new(Set(Mutex::new(Limits {
        per_cds_client: 8,
        per_api_client: 1,
    })));
    let limiter = Limiter::new(set.clone());
    let release = Arc::new(Semaphore::new(0));
    let (url, _keys) = serve(&key, limiter.clone(), Arc::clone(&release)).await;
    let bearer = token(&key, "person-1", "user/evaluation-*.c", &[]);
    let client = reqwest::Client::new();
    let spawn = || {
        let request = client.post(&url).bearer_auth(&bearer);
        tokio::spawn(async move { request.send().await.unwrap().status() })
    };
    let first = spawn();
    in_flight(&limiter, 1).await;
    let busy = client.post(&url).bearer_auth(&bearer).send().await.unwrap();
    assert_eq!(StatusCode::SERVICE_UNAVAILABLE, busy.status());
    assert_eq!(
        busy.headers()["retry-after"],
        RETRY_AFTER_SECONDS.to_string().as_str()
    );
    assert_eq!(busy.headers()["content-type"], "application/problem+json");
    let body: serde_json::Value = busy.json().await.unwrap();
    assert_eq!("https://ferrotask.eu/problems/unavailable", body["type"]);
    assert_eq!(
        serde_json::json!([{"terminology": "openehr_cds", "code": "B-UNAVAILABLE"}]),
        body["codes"]
    );
    release.add_permits(1);
    assert_eq!(StatusCode::OK, first.await.unwrap());
    in_flight(&limiter, 0).await;

    set.api(2);
    let held = [spawn(), spawn()];
    in_flight(&limiter, 2).await;
    set.api(1);
    let lowered = client.post(&url).bearer_auth(&bearer).send().await.unwrap();
    assert_eq!(
        StatusCode::SERVICE_UNAVAILABLE,
        lowered.status(),
        "a bound lowered at run time applies to the next call"
    );
    release.add_permits(2);
    for evaluation in held {
        assert_eq!(StatusCode::OK, evaluation.await.unwrap());
    }
}
