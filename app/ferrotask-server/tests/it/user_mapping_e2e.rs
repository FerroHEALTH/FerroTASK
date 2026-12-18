// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Hooks user mapping and the user's CDR identity against the
//! store (`docs/architecture.md` sections 11.2 and 11.3): one
//! administrator's proposal never takes effect, a second administrator's
//! approval does and drops the subject's held tokens, every step is a
//! journal entry, and a call with no user, an unmapped user, a refused
//! exchange or an unreachable authorization server is answered with its
//! status and never read under the service identity.

#![expect(
    clippy::disallowed_types,
    reason = "the stub authorization server's tokens and answers are JSON on the wire"
)]

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrohealth_smart::client::assertion::AssertionKey;
use ferrohealth_smart::client::onward::Target;
use ferrohealth_smart::client::onward::exchange::Onward;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrohealth_smart::config::onward::OnwardLane;
use ferrohealth_smart::kind::IssuerKind;
use ferrohealth_smart::profile::{Profile, ProfileKeys};
use ferrohealth_smart::resource::Settings;
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::onward::CdrOnward;
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::rights::Person;
use ferrotask_server::smart::user::{CdsUsers, UserRefusal};
use ferrotask_server::user_mapping::{Refusal, UserMappings};
use ferrotask_store::store::Store;
use ferrotask_store::user_mapping::State;
use http::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::settings_e2e::{Stores, admin, admitted, stores};

const ISSUER: &str = "https://as.ferrotask.test";
const CLIENT: &str = "ferrotask";
pub(crate) const AUDIENCE: &str = "https://cdr.ferrotask.test";
const EPD: &str = "https://epd-a.ferrotask.test";
const USER: &str = "Practitioner/123";
const LIFETIME: Duration = Duration::from_secs(60);

async fn journal_entries(store: &Store) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(
        "SELECT count(*) FROM journal_outbox".to_owned(),
    ))
    .fetch_one(store.pool())
    .await
    .unwrap()
}

/// The token endpoint: it exchanges an assertion for a token naming its
/// `sub`, with FerroTASK as its actor and the assertion's `exp`.
pub(crate) struct Exchange;

impl Respond for Exchange {
    fn respond(&self, request: &Request) -> ResponseTemplate {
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
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        let issued = json!({
            "iss": ISSUER, "sub": claims["sub"], "aud": AUDIENCE, "iat": claims["iat"],
            "exp": claims["exp"], "jti": format!("issued-{}", claims["jti"]), "client_id": CLIENT,
            "scope": field("scope"), "act": { "sub": CLIENT },
        });
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","typ":"JWT"}"#);
        let token = format!(
            "{header}.{}.c2ln",
            URL_SAFE_NO_PAD.encode(issued.to_string())
        );
        let lifetime = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": token,
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
            "token_type": "Bearer",
            "expires_in": lifetime,
        }))
    }
}

/// The onward lane to the stub authorization server.
fn onward(server: &MockServer) -> CdrOnward {
    onward_at(&server.uri())
}

/// The onward lane to the authorization server at `base`.
pub(crate) fn onward_at(base: &str) -> CdrOnward {
    onward_to(base, AUDIENCE, "user/composition-*.r")
}

/// The onward lane to the authorization server at `base`, for the CDR
/// `audience` names, under the scope ceiling `ceiling`.
pub(crate) fn onward_to(base: &str, audience: &str, ceiling: &'static str) -> CdrOnward {
    let endpoint = Endpoint::Token(url::Url::parse(&format!("{base}/token")).unwrap());
    let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
        .unwrap()
        .serialize_pem();
    let key = AssertionKey::from_pem(pem.as_bytes(), None, None).unwrap();
    let credentials = ClientCredentials::with_private_key_jwt(endpoint, CLIENT.to_owned(), key);
    let mut settings = Settings::new(ISSUER, CLIENT, IssuerKind::Smart);
    settings.profile = Profile::default().with_keys(ProfileKeys {
        max_onward_lifetime: Some(ferrohealth_config::units::Duration::from_secs(3600)),
        ..ProfileKeys::default()
    });
    let lane = OnwardLane {
        onward: Onward::new(settings, credentials).unwrap(),
        target: Target::new([audience]).with_indicator(audience),
    };
    CdrOnward::new(lane, ISSUER, || Ok(ScopeSet::parse(ceiling).ok()))
}

pub(crate) async fn exchanges(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/token")
        .count()
}

async fn ready(stores: &Stores, onward: Option<CdrOnward>) -> (UserMappings, CdsUsers) {
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let mappings = UserMappings::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        onward.clone(),
    );
    let users = CdsUsers::new(mappings.clone(), onward);
    (mappings, users)
}

#[tokio::test]
async fn a_mapping_takes_effect_only_on_a_second_administrators_approval_and_each_step_is_journalled()
 {
    if !admitted(
        "a_mapping_takes_effect_only_on_a_second_administrators_approval_and_each_step_is_journalled",
    ) {
        return;
    }
    let stores = stores().await;
    let (mappings, _users) = ready(&stores, None).await;
    let clinician = Person::new("clinician-1", [Role::ClinicalApprover]);
    let refused = mappings
        .propose(&clinician, None, EPD, USER, "cdr-clinician-1")
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Forbidden), "{refused:?}");
    let before = journal_entries(&stores.application).await;
    let proposed = mappings
        .propose(&admin("admin-a"), None, EPD, USER, "cdr-clinician-1")
        .await
        .unwrap();
    assert_eq!(proposed.state, State::Proposed);
    assert_eq!(
        None,
        mappings.subject(EPD, USER).await.unwrap(),
        "a proposal alone maps nobody"
    );
    let own = mappings
        .approve(&admin("admin-a"), proposed.mapping_id)
        .await
        .unwrap_err();
    assert!(matches!(own, Refusal::OwnProposal), "{own:?}");
    assert_eq!(None, mappings.subject(EPD, USER).await.unwrap());
    mappings
        .approve(&admin("admin-b"), proposed.mapping_id)
        .await
        .unwrap();
    assert_eq!(
        Some("cdr-clinician-1"),
        mappings.subject(EPD, USER).await.unwrap().as_deref()
    );
    let taken = mappings
        .propose(&admin("admin-a"), None, EPD, USER, "cdr-other")
        .await
        .unwrap_err();
    assert!(matches!(taken, Refusal::Conflict(_)), "{taken:?}");
    let change = mappings
        .propose(
            &admin("admin-a"),
            Some(proposed.mapping_id),
            EPD,
            USER,
            "cdr-other",
        )
        .await
        .unwrap();
    assert_eq!(
        Some("cdr-clinician-1"),
        mappings.subject(EPD, USER).await.unwrap().as_deref(),
        "a pending change leaves the approved subject in force"
    );
    mappings
        .retire(&admin("admin-a"), change.mapping_id)
        .await
        .unwrap();
    assert_eq!(
        None,
        mappings.subject(EPD, USER).await.unwrap(),
        "retired at once"
    );
    assert_eq!(
        before + 4,
        journal_entries(&stores.application).await,
        "every step that is taken is one journal entry, and a refused one none"
    );
    let listed = mappings.list(&admin("admin-b")).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, State::Retired);
}

#[tokio::test]
async fn a_cds_user_with_no_id_or_no_mapping_is_refused_with_403_and_never_exchanged() {
    if !admitted("a_cds_user_with_no_id_or_no_mapping_is_refused_with_403_and_never_exchanged") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(Exchange)
        .mount(&server)
        .await;
    let (_mappings, users) = ready(&stores, Some(onward(&server))).await;
    let none = users.acting(EPD, None, LIFETIME).await.unwrap_err();
    assert!(matches!(none, UserRefusal::NoUser), "{none:?}");
    assert_eq!(none.status(), StatusCode::FORBIDDEN);
    let unmapped = users.acting(EPD, Some(USER), LIFETIME).await.unwrap_err();
    assert!(matches!(unmapped, UserRefusal::Unmapped), "{unmapped:?}");
    assert_eq!(unmapped.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        0,
        exchanges(&server).await,
        "nothing is read under any identity"
    );
}

#[tokio::test]
async fn an_approved_change_drops_the_subjects_tokens() {
    if !admitted("an_approved_change_drops_the_subjects_tokens") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(Exchange)
        .mount(&server)
        .await;
    let (mappings, users) = ready(&stores, Some(onward(&server))).await;
    let proposed = mappings
        .propose(&admin("admin-a"), None, EPD, USER, "cdr-clinician-1")
        .await
        .unwrap();
    mappings
        .approve(&admin("admin-b"), proposed.mapping_id)
        .await
        .unwrap();
    users.acting(EPD, Some(USER), LIFETIME).await.unwrap();
    users.acting(EPD, Some(USER), LIFETIME).await.unwrap();
    assert_eq!(1, exchanges(&server).await, "one token within its lifetime");
    let change = mappings
        .propose(
            &admin("admin-a"),
            Some(proposed.mapping_id),
            EPD,
            USER,
            "cdr-clinician-2",
        )
        .await
        .unwrap();
    mappings
        .approve(&admin("admin-b"), change.mapping_id)
        .await
        .unwrap();
    let change = mappings
        .propose(
            &admin("admin-a"),
            Some(proposed.mapping_id),
            EPD,
            USER,
            "cdr-clinician-1",
        )
        .await
        .unwrap();
    mappings
        .approve(&admin("admin-b"), change.mapping_id)
        .await
        .unwrap();
    users.acting(EPD, Some(USER), LIFETIME).await.unwrap();
    assert_eq!(
        2,
        exchanges(&server).await,
        "the token held before the change is never served after it"
    );
}

#[tokio::test]
async fn a_refused_exchange_is_403_and_an_unreachable_authorization_server_503_with_retry() {
    if !admitted("a_refused_exchange_is_403_and_an_unreachable_authorization_server_503_with_retry")
    {
        return;
    }
    let stores = stores().await;
    let refusing = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"})))
        .mount(&refusing)
        .await;
    let (mappings, users) = ready(&stores, Some(onward(&refusing))).await;
    let proposed = mappings
        .propose(&admin("admin-a"), None, EPD, USER, "cdr-clinician-1")
        .await
        .unwrap();
    mappings
        .approve(&admin("admin-b"), proposed.mapping_id)
        .await
        .unwrap();
    // NOTE: docs/architecture.md section 11.3: a clinician with no live grant is refused by the authorisation server.
    let refused = users.acting(EPD, Some(USER), LIFETIME).await.unwrap_err();
    assert!(matches!(refused, UserRefusal::Refused(_)), "{refused:?}");
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(!refused.retry());
    let failing = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&failing)
        .await;
    let users = CdsUsers::new(mappings.clone(), Some(onward(&failing)));
    let outage = users.acting(EPD, Some(USER), LIFETIME).await.unwrap_err();
    assert!(matches!(outage, UserRefusal::Unavailable(_)), "{outage:?}");
    assert_eq!(outage.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(outage.retry(), "Retry-After");
    // NOTE: wiremock pools its servers, so a dropped one still answers; a released port has no listener.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let lane = onward_at(&format!("http://127.0.0.1:{port}"));
    let users = CdsUsers::new(mappings, Some(lane));
    let unreachable = users.acting(EPD, Some(USER), LIFETIME).await.unwrap_err();
    assert!(
        matches!(unreachable, UserRefusal::Unavailable(_)),
        "{unreachable:?}"
    );
    assert!(unreachable.retry());
}
