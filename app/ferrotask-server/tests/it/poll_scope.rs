// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The AQL poller compares the scope its token was granted with the scope
//! it asked for (RFC 6749 §5.1), and reports each watched template the
//! grant narrowed away in the log and the health document; a feed gap the
//! CDR's pruning opened is reported there too.

use std::collections::BTreeSet;

use ferrohealth_health::registry::Outcome;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::change::health::FeedGaps;
use ferrotask_server::change::scope::NarrowedScope;
use ferrotask_server::indicator::{feed_gap_outcome, poll_scope_outcome};
use openehr_its::rest::client::CredentialsProvider;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The scope the poller asks for while two templates are watched.
const REQUESTED: &str = "system/aql-eu.ferrotask::changes_since.crs \
system/composition-synthetic.vitals.v1.r system/composition-synthetic.labs.v1.r";

/// A token answer of RFC 6749 §5.1, naming `scope` when one is given.
fn issued(token: &str, scope: Option<&str>) -> ResponseTemplate {
    let scope = scope.map_or_else(String::new, |scope| format!(r#","scope":"{scope}""#));
    ResponseTemplate::new(200).set_body_raw(
        format!(r#"{{"access_token":"{token}","token_type":"Bearer","expires_in":300{scope}}}"#),
        "application/json",
    )
}

/// The service token asking for [`REQUESTED`] at `server`'s token endpoint.
fn token(server: &MockServer) -> ServiceToken {
    let endpoint = Endpoint::Token(url::Url::parse(&format!("{}/token", server.uri())).unwrap());
    let mut grant = ClientCredentials::new(
        endpoint,
        "ferrotask-service".to_owned(),
        "test-secret".to_owned().into(),
    );
    grant.scope = Some(requested());
    ServiceToken::new(grant).unwrap()
}

fn requested() -> ScopeSet {
    ScopeSet::parse(REQUESTED).unwrap()
}

/// Fetches a token and records what its grant narrowed away, returning the
/// templates warned about.
async fn observe(token: &ServiceToken, narrowed: &NarrowedScope) -> BTreeSet<String> {
    token.credentials().await.unwrap();
    let granted = token.granted_scope().expect("a token is held");
    narrowed.observe(&requested(), &granted)
}

fn set(templates: &[&str]) -> BTreeSet<String> {
    templates
        .iter()
        .map(|&template| template.to_owned())
        .collect()
}

#[tokio::test]
async fn a_narrowed_grant_reports_each_template_it_dropped_by_name() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued(
            "narrowed",
            Some(
                "system/aql-eu.ferrotask::changes_since.crs system/composition-synthetic.vitals.v1.r",
            ),
        ))
        .mount(&server)
        .await;
    let narrowed = NarrowedScope::default();
    let warned = observe(&token(&server), &narrowed).await;
    assert_eq!(set(&["synthetic.labs.v1"]), warned, "the log names it");
    assert_eq!(set(&["synthetic.labs.v1"]), narrowed.templates());
    let outcome = poll_scope_outcome(&narrowed.templates());
    assert_eq!(
        Outcome::degraded(
            "the AQL poller's granted scope does not read the watched template(s) \
             synthetic.labs.v1; their changes are missed until the CDR client's registered \
             ceiling covers them"
        ),
        outcome,
        "the health document names it"
    );
}

#[tokio::test]
async fn a_grant_that_covers_every_template_reports_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued("full", Some(REQUESTED)))
        .mount(&server)
        .await;
    let narrowed = NarrowedScope::default();
    assert!(observe(&token(&server), &narrowed).await.is_empty());
    assert!(narrowed.templates().is_empty());
    assert_eq!(Outcome::up(), poll_scope_outcome(&narrowed.templates()));
}

#[tokio::test]
async fn an_omitted_scope_grants_the_request_and_reports_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued("omitted", None))
        .mount(&server)
        .await;
    let narrowed = NarrowedScope::default();
    assert!(observe(&token(&server), &narrowed).await.is_empty());
    assert_eq!(Outcome::up(), poll_scope_outcome(&narrowed.templates()));
}

#[tokio::test]
async fn a_renewal_that_changes_the_grant_changes_the_report() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued(
            "first",
            Some(
                "system/aql-eu.ferrotask::changes_since.crs system/composition-synthetic.labs.v1.r",
            ),
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued(
            "second",
            Some(
                "system/aql-eu.ferrotask::changes_since.crs system/composition-synthetic.vitals.v1.r",
            ),
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued("third", Some(REQUESTED)))
        .mount(&server)
        .await;
    let token = token(&server);
    let narrowed = NarrowedScope::default();
    assert_eq!(
        set(&["synthetic.vitals.v1"]),
        observe(&token, &narrowed).await
    );
    token.refused();
    assert_eq!(
        set(&["synthetic.labs.v1"]),
        observe(&token, &narrowed).await,
        "only the newly dropped template is warned about"
    );
    assert_eq!(set(&["synthetic.labs.v1"]), narrowed.templates());
    token.refused();
    assert!(observe(&token, &narrowed).await.is_empty());
    assert!(
        narrowed.templates().is_empty(),
        "the renewed grant covers both"
    );
    assert_eq!(Outcome::up(), poll_scope_outcome(&narrowed.templates()));
}

#[test]
fn a_feed_gap_is_reported_degraded_naming_its_domain() {
    let gaps = FeedGaps::default();
    assert_eq!(Outcome::up(), feed_gap_outcome(&gaps.gaps()));
    gaps.clone().report(FeedDomain::Clinical, Some(120));
    let outcome = feed_gap_outcome(&gaps.gaps());
    assert_ne!(
        Outcome::up(),
        outcome,
        "a clone reports into the one record"
    );
    let text = format!("{outcome:?}");
    assert!(text.contains("clinical (oldest held 120)"), "{text}");
    assert!(text.contains("retention"), "{text}");
}
