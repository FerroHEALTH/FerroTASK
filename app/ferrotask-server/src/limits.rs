// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation concurrency per client (`docs/architecture.md` section
//! 25.6).
//!
//! On top of `ferrohealth-server`'s request limits, each CDS client and each
//! API client has a bound on its evaluations in flight, the `limits` runtime
//! setting. [`Limiter::admit`] reads the bound at each call, so a bound
//! lowered at run time applies to the next evaluation, and an evaluation
//! over it answers `503` with `Retry-After` ([`Busy`]), which CDS Hooks
//! 2.0.1 allows ("4xx and 5xx HTTP error codes"). The count and the permit
//! that gives its place back when it is dropped are `ferrohealth-server`'s
//! `caller_concurrency`, each client one `CallerKey`. [`evaluations`] holds the evaluations of
//! the REST API to the bound of the API client its token names. No
//! specification governs the bound or its answer: our own design.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use ferrohealth_server::caller_concurrency::{CallerConcurrency, Permit};
use ferrohealth_server::caller_rate::CallerKey;
use ferrohealth_smart::resource::Access;
use http::header::RETRY_AFTER;
use http::{HeaderValue, Method};

use crate::api::BASE as API;
use crate::api::error::{ApiError, cds};
use crate::settings::schema::Limits;
use crate::settings::snapshot::SettingsCache;

/// The seconds a caller over its bound waits before it tries again.
pub const RETRY_AFTER_SECONDS: u32 = 1;

/// The collections under `/ehr/{ehr_id}/` a `POST` to evaluates.
const EVALUATIONS: [&str; 2] = ["evaluation", "decision_trigger"];

/// Who an evaluation is counted against.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Client {
    /// A CDS client, by the `iss` of its JWT (section 11.2).
    Cds(String),
    /// An API client, by the OAuth 2.0 `client_id` of its access token, or
    /// its subject when the token names no client.
    Api(String),
}

impl Client {
    /// The client as the key its count is kept under.
    fn key(&self) -> CallerKey {
        CallerKey(Arc::from(match self {
            Self::Cds(issuer) => format!("cds {issuer}"),
            Self::Api(client) => format!("api {client}"),
        }))
    }
}

/// Where the bounds are read from at each call.
pub trait Bounds: Send + Sync + 'static {
    /// Returns the bounds in force, or `None` while they cannot be read.
    fn limits(&self) -> Option<Limits>;
}

impl Bounds for SettingsCache {
    fn limits(&self) -> Option<Limits> {
        self.current()
            .ok()
            .map(|snapshot| snapshot.groups().limits.clone())
    }
}

/// An evaluation over its client's bound, or while the bounds cannot be
/// read: `503` with `Retry-After`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the client has as many evaluations in flight as it may")]
pub struct Busy;

impl IntoResponse for Busy {
    fn into_response(self) -> Response {
        let mut response = ApiError::new(cds::UNAVAILABLE, self.to_string()).into_response();
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(RETRY_AFTER_SECONDS));
        response
    }
}

/// The evaluation concurrency of every client.
#[derive(Debug, Clone)]
pub struct Limiter(CallerConcurrency);

impl Limiter {
    /// The limiter reading its bounds from `bounds` at each call.
    #[must_use]
    pub fn new(bounds: Arc<dyn Bounds>) -> Self {
        Self(CallerConcurrency::new(move |key: &CallerKey| {
            // NOTE: docs/architecture.md section 25.11: settings that cannot be served admit no evaluation.
            let limits = bounds.limits()?;
            Some(if key.0.starts_with("cds ") {
                limits.per_cds_client
            } else {
                limits.per_api_client
            })
        }))
    }

    /// Admits one evaluation of `client`, or refuses it when the client has
    /// as many in flight as its bound allows or the bounds cannot be read.
    ///
    /// # Errors
    ///
    /// Returns [`Busy`] for an evaluation over the bound.
    pub fn admit(&self, client: &Client) -> Result<Permit, Busy> {
        self.0.take(&client.key()).map_err(|_busy| Busy)
    }

    /// Returns the evaluations `client` has in flight.
    #[must_use]
    pub fn in_flight(&self, client: &Client) -> u32 {
        self.0.in_flight(&client.key())
    }
}

/// Holds each evaluation of the REST API to its API client's bound.
///
/// An evaluation is a `POST` to `/ehr/{ehr_id}/evaluation` or
/// `/ehr/{ehr_id}/decision_trigger`, held for as long as its request runs
/// against the bound of the client the guard admitted; every other request
/// passes.
pub async fn evaluations(State(limiter): State<Limiter>, request: Request, next: Next) -> Response {
    if !is_evaluation(request.method(), request.uri().path()) {
        return next.run(request).await;
    }
    let client = request
        .extensions()
        .get::<Access>()
        .and_then(Access::caller)
        .map(|caller| caller.client_id().unwrap_or(caller.subject()).to_owned());
    let Some(client) = client else {
        return next.run(request).await;
    };
    match limiter.admit(&Client::Api(client)) {
        Ok(permit) => {
            let response = next.run(request).await;
            drop(permit);
            response
        }
        Err(busy) => busy.into_response(),
    }
}

/// Whether a request of `method` on `path` is an evaluation: a `POST`
/// whose path, below any base path, is `/ehr/{ehr_id}/evaluation` or
/// `/ehr/{ehr_id}/decision_trigger` under the binding's base.
fn is_evaluation(method: &Method, path: &str) -> bool {
    if method != Method::POST {
        return false;
    }
    let Some(rest) = path
        .find(API)
        .and_then(|at| path.get(at.saturating_add(API.len())..))
    else {
        return false;
    };
    let segments: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
    matches!(
        segments.as_slice(),
        ["ehr", ehr, collection] if !ehr.is_empty() && EVALUATIONS.contains(collection)
    )
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Busy, Client, Limiter, is_evaluation};
    use crate::settings::schema::Limits;
    use http::Method;
    use std::sync::{Arc, Mutex, PoisonError};

    /// Bounds a test changes at run time.
    #[derive(Default)]
    struct Set(Mutex<Option<Limits>>);

    impl Set {
        fn to(&self, cds: u32, api: u32) {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Limits {
                per_cds_client: cds,
                per_api_client: api,
            });
        }
    }

    impl Bounds for Set {
        fn limits(&self) -> Option<Limits> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    fn limiter(cds: u32, api: u32) -> (Limiter, Arc<Set>) {
        let set = Arc::new(Set::default());
        set.to(cds, api);
        (Limiter::new(set.clone()), set)
    }

    #[test]
    fn each_client_is_held_to_its_own_bound() {
        let (limiter, _) = limiter(1, 2);
        let epd = Client::Cds("https://epd.example".to_owned());
        let other = Client::Cds("https://other.example".to_owned());
        let held = limiter.admit(&epd).unwrap();
        assert_eq!(Err(Busy), limiter.admit(&epd).map(drop));
        assert!(
            limiter.admit(&other).is_ok(),
            "another client has its own bound"
        );
        let app = Client::Api("worklist-app".to_owned());
        let first = limiter.admit(&app).unwrap();
        let second = limiter.admit(&app).unwrap();
        assert_eq!(
            Err(Busy),
            limiter.admit(&app).map(drop),
            "the API bound"
        );
        drop((first, second));
        assert_eq!(0, limiter.in_flight(&app));
        drop(held);
        assert!(
            limiter.admit(&epd).is_ok(),
            "a place given back is taken again"
        );
    }

    #[test]
    fn a_bound_lowered_at_run_time_applies_to_the_next_call() {
        let (limiter, set) = limiter(3, 3);
        let client = Client::Api("worklist-app".to_owned());
        let held = [
            limiter.admit(&client).unwrap(),
            limiter.admit(&client).unwrap(),
        ];
        set.to(3, 1);
        assert_eq!(
            Err(Busy),
            limiter.admit(&client).map(drop),
            "two in flight are over the lowered bound"
        );
        drop(held);
        assert!(limiter.admit(&client).is_ok());
    }

    #[test]
    fn bounds_that_cannot_be_read_admit_nothing() {
        let set = Arc::new(Set::default());
        let limiter = Limiter::new(set);
        assert_eq!(
            Err(Busy),
            limiter
                .admit(&Client::Api("worklist-app".to_owned()))
                .map(drop)
        );
    }

    #[test]
    fn only_a_post_of_an_evaluation_or_a_trigger_is_an_evaluation() {
        let api = super::API;
        assert!(is_evaluation(
            &Method::POST,
            &format!("{api}/ehr/e1/evaluation")
        ));
        assert!(is_evaluation(
            &Method::POST,
            &format!("/task{api}/ehr/e1/decision_trigger")
        ));
        assert!(!is_evaluation(
            &Method::GET,
            &format!("{api}/ehr/e1/evaluation")
        ));
        assert!(!is_evaluation(
            &Method::POST,
            &format!("{api}/ehr/e1/evaluation/r1/feedback")
        ));
        assert!(!is_evaluation(
            &Method::POST,
            &format!("{api}/ehr/e1/evaluationx")
        ));
        assert!(!is_evaluation(
            &Method::POST,
            &format!("{api}/task_execution")
        ));
    }
}
