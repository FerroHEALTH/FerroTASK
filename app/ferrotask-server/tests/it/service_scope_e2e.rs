// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The background client of the service identity against the reference CDR
//! with authentication on (`docs/architecture.md` section 9.5).
//!
//! The testkit's issuer signs each token with the scope its request asks
//! for, which the token endpoint grants when `docs/deployment.md` names it,
//! so the CDR judges exactly what a call asks and the page says it. The
//! scheduler and the dispatch lane reach a person's EHR by its subject, a
//! callback places its entries by reading them, a data requirement
//! registers and runs its query, and a restore fetches templates and reads
//! what it lost: each is answered under its own scope, and refused under
//! the scope of the change feed. The timer and the callback cases run their
//! lane over the same client ([`judged`]). The case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::lost;
use ferrotask_cdr::credentials::ServiceCdr;
use ferrotask_cdr::error::{CdrError, Refusal};
use ferrotask_engine::cdr::{CdrPort, Query, QueryRequest, StoredQuery, TemplateId};
use ferrotask_engine::change;
use ferrotask_server::cdr::{background_cdr, service_cdr};
use ferrotask_server::recovery;
use ferrotask_store::poll;
use ferrotask_testkit::containers::{Cdr, CdrOptions, cdr_with};
use ferrotask_testkit::issuer::{ISSUER, TestIssuer};
use ferrotask_testkit::seed::{SeededEhr, TEMPLATE_ID};
use wiremock::MockServer;

use crate::executing::approve_setting;
use crate::poll_identity_e2e::{deploy, granting};
use crate::settings_e2e::{Stores, admitted, offered, seeded};
use crate::support::read_settings;

/// FerroTASK's service identity.
const SERVICE: &str = "ferrotask";

/// The scopes the tokens at `authorization` were asked for, in order.
pub(crate) async fn asked(authorization: &MockServer) -> Vec<String> {
    authorization
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter_map(|request| {
            url::form_urlencoded::parse(&request.body)
                .find(|(name, _)| name == "scope")
                .map(|(_, scope)| scope.into_owned())
        })
        .collect()
}

/// Restarts `cdr` with authentication on, and returns the background client
/// of [`SERVICE`] over `stores` as `serve` builds it, with the token
/// endpoint that grants the scopes the deployment page names; `None` when
/// the CDR of the case `case` offers no such restart.
pub(crate) async fn judged(
    case: &str,
    stores: &Stores,
    cdr: &mut Cdr,
) -> Option<(ServiceCdr, MockServer)> {
    let issuer = TestIssuer::new().unwrap();
    offered(case, cdr.restart_authenticated(&issuer, "", None).await)?;
    approve_setting(
        stores,
        "cdr",
        &format!(r#"{{"base_url":"{}"}}"#, cdr.base_url()),
    )
    .await;
    let (authorization, identity) = granting(issuer, SERVICE).await;
    let settings = read_settings(&stores.application).await;
    let client = background_cdr(&identity, &settings, &stores.application).unwrap();
    Some((client, authorization))
}

/// Makes each call a background lane makes through `port` on `person`, in
/// one order, and returns what each found, or its refusal.
async fn calls(
    requirement: &StoredQuery,
    port: &ItsRestCdr,
    person: &SeededEhr,
    since: jiff::Timestamp,
) -> [(&'static str, Result<bool, CdrError>); 5] {
    [
        (
            "the EHR of a subject",
            port.ehr_of(&person.subject)
                .await
                .map(|ehr| ehr.as_ref() == Some(&person.ehr_id)),
        ),
        (
            "a composition",
            port.composition(&person.ehr_id, &person.versions[0])
                .await
                .map(|read| read.is_some()),
        ),
        (
            "a template",
            port.template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
                .await
                .map(|_| true),
        ),
        (
            "a query registered",
            port.register_query(requirement).await.map(|()| true),
        ),
        (
            "a query run",
            port.query(&QueryRequest {
                query: requirement.query().clone(),
                ..change::poll::request(since, 0, 10)
            })
            .await
            .map(|rows| !rows.rows.is_empty()),
        ),
    ]
}

#[tokio::test]
async fn a_cdr_that_judges_scopes_answers_each_background_call_under_the_scope_it_asks_for() {
    const CASE: &str =
        "a_cdr_that_judges_scopes_answers_each_background_call_under_the_scope_it_asks_for";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    if offered(CASE, cdr.grant_system_queries(ISSUER, SERVICE).await).is_none() {
        return;
    }
    let stores = seeded().await;
    let since = poll::since(stores.application.pool()).await.unwrap();
    let seed = crate::reference_cdr_e2e::seeded(&cdr, 1, 1).await;
    let person = &seed.ehrs[0];
    deploy(&stores).await;
    let issuer = TestIssuer::new().unwrap();
    cdr.restart_authenticated(&issuer, "", None).await.unwrap();
    approve_setting(
        &stores,
        "cdr",
        &format!(r#"{{"base_url":"{}"}}"#, cdr.base_url()),
    )
    .await;
    let settings = read_settings(&stores.application).await;
    let (authorization, mut identity) = granting(issuer, SERVICE).await;
    identity.grant.scope = Some(ScopeSet::parse("__ferroehr.outbox").unwrap());

    // The change query under the name of a data requirement.
    let requirement = StoredQuery::new(
        Query::derived(&[7; 32], "/context/0"),
        change::poll::stored().aql(),
    );
    let feed_alone = service_cdr(&identity, &settings, None).unwrap().into_cdr();
    for (call, answered) in calls(&requirement, &feed_alone, person, since).await {
        assert_eq!(
            Some(Refusal::Forbidden),
            answered.as_ref().err().and_then(CdrError::class),
            "{call} under the change feed's scope: {answered:?}"
        );
    }
    assert_eq!(vec!["__ferroehr.outbox"], asked(&authorization).await);

    let background = background_cdr(&identity, &settings, &stores.application)
        .unwrap()
        .into_cdr();
    for (call, answered) in calls(&requirement, &background, person, since).await {
        assert!(matches!(answered, Ok(true)), "{call}: {answered:?}");
    }
    let templates = [TEMPLATE_ID.to_owned()].into();
    let restore = ScopeSet::parse(&recovery::scopes(&templates)).unwrap();
    let restore = service_cdr(&identity, &settings, Some(restore))
        .unwrap()
        .into_cdr();
    restore.register_query(&lost::query()).await.unwrap();
    let lost = lost::executions(&restore, since).await.unwrap();
    assert!(lost.is_empty(), "no seeded commit carries a key: {lost:?}");

    let name = requirement.query().name();
    assert_eq!(
        vec![
            "system/composition-*.r".to_owned(),
            format!("system/composition-{TEMPLATE_ID}.r"),
            format!("system/template-{TEMPLATE_ID}.r"),
            format!("system/aql-{name}.cr"),
            format!("system/aql-{name}.s system/composition-{TEMPLATE_ID}.r"),
            recovery::scopes(&templates),
        ],
        asked(&authorization).await[1..],
        "each call asks for what it needs and nothing broader"
    );
}
