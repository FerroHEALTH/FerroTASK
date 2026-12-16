// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The assurance minimum and the per-client concurrency limit a hook call
//! meets.

use super::{Bed, USER, cards, map, registering, set, stub_adapter, switchable};
use crate::cds_trust::EPD;
use crate::reference_cdr_e2e::seeded;
use crate::settings_e2e::{admitted, offered};
use crate::user_mapping_e2e::Exchange;
use base64::Engine as _;
use ferrotask_operator_api::settings::Group;
use ferrotask_server::user_mapping::UserMappings;
use ferrotask_testkit::containers::cdr;
use ferrotask_testkit::issuer::{AUDIENCE as ISSUED_AUDIENCE, TestIssuer};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request as Posted, Respond, ResponseTemplate};

/// The user whose own login is below the CDR's assurance minimum.
const LOW_USER: &str = "Practitioner/456";

/// The CDR subject [`LOW_USER`] is mapped to.
const LOW_CLINICIAN: &str = "cdr-clinician-low";

/// An authorization server that issues a person's token signed by the
/// testkit's issuer, its `acr` the assurance of the person's own login
/// (`docs/architecture.md` section 11.3, FerroSMART #1192).
struct Issuing(Arc<TestIssuer>);

impl Respond for Issuing {
    fn respond(&self, request: &Posted) -> ResponseTemplate {
        let form: Vec<(String, String)> = url::form_urlencoded::parse(&request.body)
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        let field = |name: &str| {
            form.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap()
        };
        let assertion = field("subject_token");
        let payload = assertion.split('.').nth(1).unwrap();
        let claims: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .unwrap(),
        )
        .unwrap();
        let subject = claims["sub"].as_str().unwrap();
        let acr = if subject == LOW_CLINICIAN {
            "http://eidas.europa.eu/LoA/low"
        } else {
            "http://eidas.europa.eu/LoA/substantial"
        };
        let exp = claims["exp"].as_i64().unwrap();
        let token = self
            .0
            .person_token(
                subject,
                "ferrotask",
                &field("scope"),
                acr,
                &[ISSUED_AUDIENCE],
                exp,
            )
            .unwrap();
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": token,
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
            "token_type": "Bearer",
            "expires_in": exp - claims["iat"].as_i64().unwrap(),
        }))
    }
}

/// The assurance minimum of the reference CDR (FerroEHR book,
/// `installation/config-authz.md`, `[authz.assurance]`).
const ASSURANCE: &str = r#"[authz.assurance]
minimum = "substantial"

[authz.assurance.levels]
"http://eidas.europa.eu/LoA/substantial" = "substantial"
"http://eidas.europa.eu/LoA/low" = "low"
"#;

// NOTE: docs/architecture.md section 11.3: the exchanged token carries the acr of the clinician's
// own login, and a login below the CDR's minimum answers the hook 403.
#[tokio::test]
async fn a_login_that_meets_the_assurance_minimum_gets_cards_and_one_below_it_gets_403() {
    const CASE: &str =
        "a_login_that_meets_the_assurance_minimum_gets_cards_and_one_below_it_gets_403";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr().await.unwrap();
    let seed = seeded(&cdr, 1, 2).await;
    let at = Arc::new(std::sync::Mutex::new(
        url::Url::parse(cdr.base_url()).unwrap(),
    ));
    let issuer = Arc::new(TestIssuer::new().unwrap());
    let bed = Bed::to(
        switchable(Arc::clone(&at)),
        Issuing(Arc::clone(&issuer)),
        ISSUED_AUDIENCE,
    )
    .await;
    let mappings = UserMappings::new(
        bed.stores.application.clone(),
        bed.stores.lane(&bed.stores.application),
        None,
    );
    map(&mappings, EPD, LOW_USER, LOW_CLINICIAN).await;
    if offered(
        CASE,
        cdr.restart_authenticated(&issuer, ASSURANCE, None).await,
    )
    .is_none()
    {
        return;
    }
    *at.lock().unwrap() = url::Url::parse(cdr.base_url()).unwrap();
    let patient = seed.ehrs[0].subject.id().to_owned();
    let met = cards(
        bed.call(0, &patient, Some(USER), &Uuid::now_v7().to_string())
            .await,
    )
    .await;
    assert_eq!(1, met.len(), "a login at the minimum gets the card");
    let below = bed
        .call(0, &patient, Some(LOW_USER), &Uuid::now_v7().to_string())
        .await;
    assert_eq!(reqwest::StatusCode::FORBIDDEN, below.status());
    assert!(!below.headers().contains_key("retry-after"));
}

// NOTE: docs/architecture.md sections 11.2 and 25.6: a call over its client's concurrency limit
// answers 503 with Retry-After, and the permit goes back when the call in flight ends.
#[tokio::test]
async fn a_call_over_its_clients_concurrency_limit_answers_503_with_retry_after() {
    if !admitted("a_call_over_its_clients_concurrency_limit_answers_503_with_retry_after") {
        return;
    }
    let cdr = registering().await;
    let bed = Bed::new(stub_adapter(&cdr), Exchange).await;
    set(
        &bed.stores,
        Group::Limits,
        r#"{"per_cds_client":1,"per_api_client":8}"#,
    )
    .await;
    bed.cache.refresh().await;
    Mock::given(method("GET"))
        .and(path("/ehr"))
        .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_millis(1500)))
        .mount(&cdr)
        .await;
    let instance = Uuid::now_v7().to_string();
    let first = bed.call(0, "p-1", Some(USER), &instance);
    let second = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        bed.call(0, "p-1", Some(USER), &Uuid::now_v7().to_string())
            .await
    };
    let (first, second) = tokio::join!(first, second);
    assert!(
        cards(first).await.is_empty(),
        "the call in flight is answered"
    );
    assert_eq!(reqwest::StatusCode::SERVICE_UNAVAILABLE, second.status());
    assert!(second.headers().contains_key("retry-after"), "Retry-After");
    let body: Value = second.json().await.unwrap();
    assert!(body.get("cards").is_none(), "no card list: {body}");
    let after = bed
        .call(0, "p-1", Some(USER), &Uuid::now_v7().to_string())
        .await;
    assert!(cards(after).await.is_empty(), "the permit went back");
}
