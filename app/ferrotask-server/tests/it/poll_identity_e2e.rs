// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The AQL poll under the service identity against the reference CDR with
//! authentication on (`docs/architecture.md` section 9.3).
//!
//! The testkit's issuer signs each token with the scope its request asks
//! for, which the token endpoint grants when `docs/deployment.md` names it,
//! so the CDR judges exactly what the lane asks. With no watched template
//! the poll asks the CDR nothing, moves no position and is no error; the first poll after a deployment registers the change query and
//! reads from the position held. The case says it skipped and returns at
//! once without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::client_tls;
use ferrotask_server::change::ChangeLane;
use ferrotask_server::config::credentials::PrivacyCdr;
use ferrotask_server::watch::Watches;
use ferrotask_store::poll;
use ferrotask_testkit::containers::{CdrOptions, cdr_with};
use ferrotask_testkit::issuer::{ISSUER, TestIssuer};
use ferrotask_testkit::seed::{Plan, Seeder, TEMPLATE, TEMPLATE_ID};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::deploy_e2e::run_sql;
use crate::documented_scopes;
use crate::executing::{approve_setting, lookup};
use crate::settings_e2e::{Stores, admitted, offered, seeded};
use crate::support::read_settings;

/// FerroTASK's service identity.
const SERVICE: &str = "ferrotask";

/// A token endpoint that grants the scope a request asks for (RFC 6749
/// §4.4.2) when `docs/deployment.md` names it for one of the client's calls,
/// and refuses any other with `invalid_scope` (§5.2).
struct Granting(TestIssuer, &'static str);

impl Respond for Granting {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let scope = url::form_urlencoded::parse(&request.body)
            .find(|(name, _)| name == "scope")
            .map_or_default(|(_, scope)| scope.into_owned());
        if documented_scopes::call(&scope).is_none() {
            return ResponseTemplate::new(400)
                .set_body_raw(r#"{"error":"invalid_scope"}"#, "application/json");
        }
        let token = self.0.token(self.1, &scope, &[], None).unwrap();
        ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"{{"access_token":"{token}","token_type":"Bearer","expires_in":600,"scope":"{scope}"}}"#
            ),
            "application/json",
        )
    }
}

/// Starts a token endpoint that signs as `issuer`, and returns it with the
/// identity of `client` there, whose grant asks for no scope of its own.
pub(crate) async fn granting(issuer: TestIssuer, client: &'static str) -> (MockServer, PrivacyCdr) {
    let authorization = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(Granting(issuer, client))
        .mount(&authorization)
        .await;
    let endpoint =
        Endpoint::Token(url::Url::parse(&format!("{}/token", authorization.uri())).unwrap());
    let identity = PrivacyCdr {
        grant: ClientCredentials::new(endpoint, client.to_owned(), "stub".to_owned().into()),
        tls: Box::new(client_tls(rustls::RootCertStore::empty()).unwrap()),
        mutual_tls: false,
    };
    (authorization, identity)
}

/// Deploys an artefact compiled against the seeded compositions' template.
pub(crate) async fn deploy(stores: &Stores) {
    let content = hex::encode(TEMPLATE);
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('\\x7b7d'::bytea), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO template (content_hash, template_id, content) \
             VALUES (decode(repeat('b1', 32), 'hex'), '{TEMPLATE_ID}', '\\x{content}'); \
             INSERT INTO artefact_template (artefact_hash, template_hash) \
             VALUES (sha256('\\x7b7d'::bytea), decode(repeat('b1', 32), 'hex')); \
             INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
             VALUES (gen_random_uuid(), 1, sha256('\\x7b7d'::bytea), '{{}}', 'admin', decode(repeat('ee', 32), 'hex'))"
        ),
    )
    .await;
}

#[tokio::test]
async fn a_poll_with_no_watched_template_asks_nothing_and_the_first_after_a_deployment_reads_from_the_position_held()
 {
    const CASE: &str = "a_poll_with_no_watched_template_asks_nothing_and_the_first_after_a_deployment_reads_from_the_position_held";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    if offered(CASE, cdr.grant_system_queries(ISSUER, SERVICE).await).is_none() {
        return;
    }
    let stores = seeded().await;
    let held = poll::since(stores.application.pool()).await.unwrap();
    let commits = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 2,
            concurrency: 1,
        })
        .await
        .unwrap()
        .compositions();
    let issuer = TestIssuer::new().unwrap();
    cdr.restart_authenticated(&issuer, "", None).await.unwrap();
    approve_setting(
        &stores,
        "cdr",
        &format!(r#"{{"base_url":"{}"}}"#, cdr.base_url()),
    )
    .await;
    let (authorization, identity) = granting(issuer, SERVICE).await;
    let lane = ChangeLane::new(
        stores.application.clone(),
        read_settings(&stores.application).await,
        stores.lane(&stores.application),
        identity,
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
        crate::access::memory().0,
    )
    .unwrap();

    let idle = lane.poll().await;
    let idle_tokens = authorization.received_requests().await.unwrap().len();
    let kept = poll::since(stores.application.pool()).await.unwrap();
    deploy(&stores).await;
    let polled = lane.poll().await;
    let idle = idle.unwrap_or_else(|error| panic!("no template: {error:?}; then: {polled:?}"));
    assert_eq!(0, idle.applied);
    assert_eq!(None, idle.since);
    assert_eq!(held, kept, "no position moves");
    assert_eq!(0, idle_tokens, "not even a token is asked for");
    let polled = polled.unwrap();
    assert_eq!(
        commits, polled.applied,
        "the commits since the position held, those before the deployment included"
    );
    assert!(
        polled.since.is_some_and(|since| since > held),
        "the position moves to the last of them"
    );
}
