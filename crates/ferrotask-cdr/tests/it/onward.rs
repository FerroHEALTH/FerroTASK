// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A person's CDR calls carry a token exchanged for that person, never the
//! service identity's (`docs/architecture.md` sections 9.5, 11.2 and 11.3).

#![expect(
    clippy::disallowed_types,
    reason = "the stub authorization server's tokens and answers are JSON on the wire"
)]

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrohealth_smart::client::assertion::AssertionKey;
use ferrohealth_smart::client::onward::exchange::{Onward, WallClock};
use ferrohealth_smart::client::onward::{AssertedUser, Target};
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrohealth_smart::config::onward::OnwardLane;
use ferrohealth_smart::kind::{CallerKind, IssuerKind};
use ferrohealth_smart::profile::{Profile, ProfileKeys};
use ferrohealth_smart::resource::{Caller, Settings};
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::onward::{CdrOnward, CeilingUnread, OnwardRefusal, refusal_in};
use ferrotask_engine::cdr::{CdrPort, Subject};
use http::StatusCode;
use serde_json::{Map, Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::support::{Moving, config};

/// The CDR's authorization server, the issuer of the callers' tokens.
const ISSUER: &str = "https://as.ferrotask.test";

/// FerroTASK's client at that server.
const CLIENT: &str = "ferrotask";

/// The CDR's audience.
const AUDIENCE: &str = "https://cdr.ferrotask.test";

/// The clinician's subject.
const PERSON: &str = "clinician-1";

/// A clock the test moves.
#[derive(Debug)]
struct TestClock(AtomicI64);

impl WallClock for TestClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Returns an unsigned compact JWS of `claims`; the onward check reads the
/// payload of a token the server it asked issued.
fn jwt(claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("{header}.{payload}.c2lnbmF0dXJl")
}

/// Returns the claims of the compact JWS `token`.
fn claims_of(token: &str) -> Map<String, Value> {
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

/// Returns the form parameters of `request`.
fn form(request: &Request) -> Vec<(String, String)> {
    url::form_urlencoded::parse(&request.body)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

/// Returns the one value of `name` in `form`.
fn param<'a>(form: &'a [(String, String)], name: &str) -> Option<&'a str> {
    form.iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// The token endpoint: it issues a token for the subject token's `sub`,
/// with the scope asked, numbering each so a test can tell them apart.
struct Exchange {
    clock: Arc<TestClock>,
    issued: Arc<Mutex<u32>>,
    flaw: Flaw,
}

/// What the token endpoint gets wrong for an asserted user, which the
/// onward check must refuse (`docs/architecture.md` section 11.3, step 5).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flaw {
    /// Nothing.
    None,
    /// The issued token names no actor.
    NoActor,
    /// The issued token grants a scope beyond the ceiling.
    WideScope,
    /// A refresh token comes with it.
    RefreshToken,
    /// The issued token outlives the assertion.
    Outlives,
}

impl Respond for Exchange {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let form = form(request);
        let subject = claims_of(param(&form, "subject_token").unwrap());
        let asserted =
            param(&form, "subject_token_type") == Some("urn:ietf:params:oauth:token-type:jwt");
        let now = self.clock.now();
        let exp = match (asserted, self.flaw) {
            (true, Flaw::Outlives) => subject["exp"].as_i64().unwrap() + 60,
            (true, _) => subject["exp"].as_i64().unwrap(),
            (false, _) => now + 300,
        };
        let scope = match self.flaw {
            Flaw::WideScope => format!(
                "{} user/composition-*.c",
                param(&form, "scope").unwrap_or_default()
            ),
            _ => param(&form, "scope").unwrap_or_default().to_owned(),
        };
        let mut number = self.issued.lock().unwrap();
        *number += 1;
        let mut issued = json!({
            "iss": ISSUER, "sub": subject["sub"], "aud": AUDIENCE, "iat": now, "exp": exp,
            "jti": format!("issued-{number}"), "client_id": CLIENT,
            "scope": scope,
        });
        if asserted && self.flaw != Flaw::NoActor {
            issued["act"] = json!({ "sub": CLIENT });
        }
        let mut body = json!({
            "access_token": jwt(&issued),
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
            "token_type": "Bearer",
            "expires_in": exp - now,
        });
        if self.flaw == Flaw::RefreshToken {
            body["refresh_token"] = json!("refresh-1");
        }
        ResponseTemplate::new(200).set_body_json(body)
    }
}

/// One case: the stub server, its clock, the ceiling it can lower and the
/// lane.
struct Case {
    server: MockServer,
    clock: Arc<TestClock>,
    ceiling: Arc<Mutex<Result<Option<ScopeSet>, CeilingUnread>>>,
    lane: CdrOnward,
}

impl Case {
    /// Starts a case whose lane asks for `ceiling`.
    async fn start(ceiling: Option<&str>) -> Self {
        Self::start_keyed(ceiling, &rcgen::KeyPair::generate().unwrap()).await
    }

    /// Starts a case whose lane asks for `ceiling` and signs with `pair`.
    async fn start_keyed(ceiling: Option<&str>, pair: &rcgen::KeyPair) -> Self {
        let server = MockServer::start().await;
        let clock = Arc::new(TestClock(AtomicI64::new(1_800_000_000)));
        let endpoint =
            Endpoint::Token(url::Url::parse(&format!("{}/token", server.uri())).unwrap());
        let pem = pair.serialize_pem();
        let key = AssertionKey::from_pem(pem.as_bytes(), None, None).unwrap();
        let credentials = ClientCredentials::with_private_key_jwt(endpoint, CLIENT.to_owned(), key);
        let mut settings = Settings::new(ISSUER, CLIENT, IssuerKind::Smart);
        settings.profile = Profile::default().with_keys(ProfileKeys {
            max_onward_lifetime: Some(ferrohealth_config::units::Duration::from_secs(3600)),
            ..ProfileKeys::default()
        });
        let shared: Arc<dyn WallClock> = Arc::<TestClock>::clone(&clock);
        let onward = Onward::with_clock(settings, credentials, shared).unwrap();
        let lane = OnwardLane {
            onward,
            target: Target::new([AUDIENCE]).with_indicator(AUDIENCE),
        };
        let ceiling = Arc::new(Mutex::new(Ok(
            ceiling.map(|scope| ScopeSet::parse(scope).unwrap())
        )));
        let read = Arc::clone(&ceiling);
        let lane = CdrOnward::new(lane, ISSUER, move || read.lock().unwrap().clone());
        Self {
            server,
            clock,
            ceiling,
            lane,
        }
    }

    /// Mounts the token endpoint that issues tokens.
    async fn issuing(&self) {
        self.issuing_with(Flaw::None).await;
    }

    /// Mounts the token endpoint that issues tokens with `flaw`.
    async fn issuing_with(&self, flaw: Flaw) {
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(Exchange {
                clock: Arc::clone(&self.clock),
                issued: Arc::new(Mutex::new(0)),
                flaw,
            })
            .mount(&self.server)
            .await;
    }

    /// Returns the clinician's caller and bearer token, issued by `issuer`.
    fn caller(&self, issuer: &str) -> (Caller, secrecy::SecretString) {
        let now = self.clock.now();
        let claims = json!({
            "iss": issuer, "sub": PERSON, "aud": CLIENT, "client_id": "portal",
            "iat": now, "exp": now + 600, "jti": "caller-1", "scope": "user/composition-*.r",
        });
        let map: Map<String, Value> = serde_json::from_value(claims.clone()).unwrap();
        let caller = Caller::new(
            PERSON.to_owned(),
            Some("portal".to_owned()),
            "user/composition-*.r",
            None,
            CallerKind::Person,
        )
        .with_issuer(issuer.to_owned())
        .with_claims(map);
        (caller, jwt(&claims).into())
    }

    /// Returns the token endpoint's requests, each as its form.
    async fn exchanges(&self) -> Vec<Vec<(String, String)>> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/token")
            .map(form)
            .collect()
    }

    /// Returns the requests that reached the CDR.
    async fn cdr_calls(&self) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path().starts_with("/openehr"))
            .collect()
    }

    /// Returns an adapter at the stub acting for `identity`.
    fn adapter(
        &self,
        identity: impl openehr_its::rest::client::CredentialsProvider + 'static,
    ) -> ItsRestCdr {
        let moving = Moving::default();
        moving.set(Some(&format!("{}/openehr/v1", self.server.uri())));
        ItsRestCdr::new(&config(), moving.location(), identity).unwrap()
    }
}

/// The subject every case resolves.
fn subject() -> Subject {
    Subject::new("synthetic-subject-1", "ferrotask.test")
}

#[tokio::test]
async fn an_api_callers_cdr_calls_carry_the_token_exchanged_for_them() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&case.server)
        .await;
    let (caller, token) = case.caller(ISSUER);
    let acting = case.lane.for_caller(&caller, token).await.unwrap();
    let cdr = case.adapter(acting);
    cdr.ehr_of(&subject()).await.unwrap();
    cdr.ehr_of(&subject()).await.unwrap();
    let exchanges = case.exchanges().await;
    assert_eq!(
        1,
        exchanges.len(),
        "both calls reuse the one exchanged token"
    );
    let exchange = &exchanges[0];
    assert_eq!(
        Some("urn:ietf:params:oauth:grant-type:token-exchange"),
        param(exchange, "grant_type")
    );
    assert_eq!(Some("user/composition-*.r"), param(exchange, "scope"));
    assert_eq!(None, param(exchange, "actor_token"));
    assert_eq!(
        Some("urn:ietf:params:oauth:client-assertion-type:jwt-bearer"),
        param(exchange, "client_assertion_type"),
        "FerroTASK authenticates by private_key_jwt"
    );
    for call in case.cdr_calls().await {
        let bearer = call.headers.get("authorization").unwrap().to_str().unwrap();
        let claims = claims_of(bearer.strip_prefix("Bearer ").unwrap());
        assert_eq!(
            Some(PERSON),
            claims["sub"].as_str(),
            "the CDR sees the clinician"
        );
    }
}

#[tokio::test]
async fn a_token_of_another_issuer_is_refused_before_anything_is_sent() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    let (caller, token) = case.caller("https://elsewhere.ferrotask.test");
    let refused = case.lane.for_caller(&caller, token).await.unwrap_err();
    assert!(
        matches!(refused, OnwardRefusal::ForeignIssuer),
        "{refused:?}"
    );
    assert_eq!(0, case.exchanges().await.len());
}

#[tokio::test]
async fn a_refused_exchange_is_typed_with_the_upstream_status_and_reaches_no_cdr() {
    let case = Case::start(Some("user/composition-*.r")).await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"})))
        .mount(&case.server)
        .await;
    let (caller, token) = case.caller(ISSUER);
    let refused = case.lane.for_caller(&caller, token).await.unwrap_err();
    assert!(matches!(refused, OnwardRefusal::Exchange(_)), "{refused:?}");
    assert_eq!(Some(StatusCode::BAD_REQUEST), refused.status());
    assert!(
        case.cdr_calls().await.is_empty(),
        "no read under any other identity"
    );
}

#[tokio::test]
async fn an_unreachable_authorization_server_is_a_typed_failure() {
    let case = Case::start(Some("user/composition-*.r")).await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&case.server)
        .await;
    let (caller, token) = case.caller(ISSUER);
    let refused = case.lane.for_caller(&caller, token).await.unwrap_err();
    assert_eq!(Some(StatusCode::SERVICE_UNAVAILABLE), refused.status());
    let gone = Case::start(Some("user/composition-*.r")).await;
    let (caller, token) = gone.caller(ISSUER);
    drop(gone.server);
    let refused = gone.lane.for_caller(&caller, token).await.unwrap_err();
    assert!(matches!(refused, OnwardRefusal::Exchange(_)), "{refused:?}");
}

#[tokio::test]
async fn no_ceiling_asks_for_nothing() {
    let case = Case::start(None).await;
    case.issuing().await;
    let (caller, token) = case.caller(ISSUER);
    let refused = case.lane.for_caller(&caller, token).await.unwrap_err();
    assert!(matches!(refused, OnwardRefusal::NoCeiling), "{refused:?}");
    assert_eq!(0, case.exchanges().await.len());
}

#[tokio::test]
async fn an_unread_ceiling_asks_for_nothing_and_never_reads_as_no_ceiling() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    *case.ceiling.lock().unwrap() = Err(CeilingUnread);
    let (caller, token) = case.caller(ISSUER);
    let refused = case.lane.for_caller(&caller, token).await.unwrap_err();
    assert!(
        matches!(refused, OnwardRefusal::CeilingUnread),
        "{refused:?}"
    );
    assert_eq!(None, refused.status());
    assert_eq!(0, case.exchanges().await.len());
}

/// Mounts a CDR that knows no EHR of any subject.
async fn no_ehr(case: &Case) {
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&case.server)
        .await;
}

#[tokio::test]
async fn a_deferred_identity_exchanges_on_its_first_call_and_reuses_it_after() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    no_ehr(&case).await;
    let (caller, token) = case.caller(ISSUER);
    let cdr = case.adapter(case.lane.deferred(&caller, token));
    assert_eq!(0, case.exchanges().await.len(), "nothing before a call");
    cdr.ehr_of(&subject()).await.unwrap();
    cdr.ehr_of(&subject()).await.unwrap();
    assert_eq!(1, case.exchanges().await.len(), "one exchange for both");
    for call in case.cdr_calls().await {
        let bearer = call.headers.get("authorization").unwrap().to_str().unwrap();
        let claims = claims_of(bearer.strip_prefix("Bearer ").unwrap());
        assert_eq!(
            Some(PERSON),
            claims["sub"].as_str(),
            "the CDR sees the clinician"
        );
    }
}

#[tokio::test]
async fn a_deferred_identity_with_no_ceiling_fails_its_call_with_the_typed_refusal() {
    let case = Case::start(None).await;
    case.issuing().await;
    no_ehr(&case).await;
    let (caller, token) = case.caller(ISSUER);
    let cdr = case.adapter(case.lane.deferred(&caller, token));
    let failed = cdr.ehr_of(&subject()).await.unwrap_err();
    assert!(
        matches!(refusal_in(&failed), Some(OnwardRefusal::NoCeiling)),
        "{failed:?}"
    );
    assert_eq!(0, case.exchanges().await.len());
    assert!(case.cdr_calls().await.is_empty(), "nothing reaches the CDR");
}

#[tokio::test]
async fn a_deferred_identity_with_an_unread_ceiling_fails_its_call_with_the_typed_refusal() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    no_ehr(&case).await;
    *case.ceiling.lock().unwrap() = Err(CeilingUnread);
    let (caller, token) = case.caller(ISSUER);
    let cdr = case.adapter(case.lane.deferred(&caller, token));
    let failed = cdr.ehr_of(&subject()).await.unwrap_err();
    assert!(
        matches!(refusal_in(&failed), Some(OnwardRefusal::CeilingUnread)),
        "{failed:?}"
    );
    assert_eq!(0, case.exchanges().await.len());
    assert!(case.cdr_calls().await.is_empty(), "nothing reaches the CDR");
}

#[tokio::test]
async fn a_deferred_identity_of_another_issuer_fails_its_call_before_anything_is_sent() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    no_ehr(&case).await;
    let (caller, token) = case.caller("https://elsewhere.ferrotask.test");
    let cdr = case.adapter(case.lane.deferred(&caller, token));
    let failed = cdr.ehr_of(&subject()).await.unwrap_err();
    assert!(
        matches!(refusal_in(&failed), Some(OnwardRefusal::ForeignIssuer)),
        "{failed:?}"
    );
    assert_eq!(0, case.exchanges().await.len());
    assert!(case.cdr_calls().await.is_empty());
}

#[tokio::test]
async fn a_deferred_identity_keeps_a_refused_exchange_with_its_upstream_status() {
    let case = Case::start(Some("user/composition-*.r")).await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"})))
        .mount(&case.server)
        .await;
    no_ehr(&case).await;
    let (caller, token) = case.caller(ISSUER);
    let cdr = case.adapter(case.lane.deferred(&caller, token));
    for _ in 0..2 {
        let failed = cdr.ehr_of(&subject()).await.unwrap_err();
        let refusal = refusal_in(&failed).unwrap();
        assert!(matches!(refusal, OnwardRefusal::Exchange(_)), "{refusal:?}");
        assert_eq!(Some(StatusCode::BAD_REQUEST), refusal.status());
    }
    assert_eq!(1, case.exchanges().await.len(), "the refusal is kept");
    assert!(case.cdr_calls().await.is_empty());
}

#[test]
fn an_error_with_no_exchange_refusal_names_none() {
    let failed = ferrotask_cdr::error::CdrError::Unset;
    assert!(refusal_in(&failed).is_none());
}

#[tokio::test]
async fn a_lowered_ceiling_bounds_the_next_exchange() {
    let case = Case::start(Some("user/composition-*.r user/composition-*.c")).await;
    case.issuing().await;
    let (caller, token) = case.caller(ISSUER);
    case.lane.for_caller(&caller, token.clone()).await.unwrap();
    *case.ceiling.lock().unwrap() = Ok(Some(ScopeSet::parse("user/composition-*.r").unwrap()));
    case.lane.for_caller(&caller, token).await.unwrap();
    let exchanges = case.exchanges().await;
    assert_eq!(2, exchanges.len(), "the lowered ceiling is a new exchange");
    assert_eq!(
        Some("user/composition-*.r"),
        param(&exchanges[1], "scope"),
        "the next exchange asks for the lowered ceiling only"
    );
}

#[tokio::test]
async fn the_cache_keys_by_subject_and_scope_and_never_serves_past_exp_minus_the_skew() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    let (caller, token) = case.caller(ISSUER);
    let start = case.clock.now();
    case.lane.for_caller(&caller, token.clone()).await.unwrap();
    // NOTE: ferrohealth-smart's default refresh margin is 30 s, so a token living 300 s is renewed at 270 s.
    case.clock.0.store(start + 269, Ordering::SeqCst);
    case.lane.for_caller(&caller, token.clone()).await.unwrap();
    assert_eq!(
        1,
        case.exchanges().await.len(),
        "served from memory before the margin"
    );
    case.clock.0.store(start + 270, Ordering::SeqCst);
    case.lane.for_caller(&caller, token).await.unwrap();
    assert_eq!(
        2,
        case.exchanges().await.len(),
        "renewed at exp minus the skew"
    );
}

#[tokio::test]
async fn a_cdr_401_drops_the_exchanged_token_and_exchanges_once_more() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(401))
        .up_to_n_times(1)
        .mount(&case.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&case.server)
        .await;
    let (caller, token) = case.caller(ISSUER);
    let cdr = case.adapter(case.lane.for_caller(&caller, token).await.unwrap());
    assert_eq!(None, cdr.ehr_of(&subject()).await.unwrap());
    assert_eq!(2, case.exchanges().await.len());
}

#[tokio::test]
async fn a_user_through_two_cds_clients_gets_two_tokens() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    let through = |client: &str| {
        AssertedUser::new(PERSON)
            .unwrap()
            .with_claim("cds_client", Value::from(client))
            .unwrap()
    };
    case.lane
        .for_user(through("https://epd-a.test"))
        .await
        .unwrap();
    case.lane
        .for_user(through("https://epd-a.test"))
        .await
        .unwrap();
    assert_eq!(
        1,
        case.exchanges().await.len(),
        "one client's calls share a token"
    );
    case.lane
        .for_user(through("https://epd-b.test"))
        .await
        .unwrap();
    let exchanges = case.exchanges().await;
    assert_eq!(2, exchanges.len(), "another client never reuses it");
    for exchange in &exchanges {
        assert_eq!(None, param(exchange, "actor_token"));
        let assertion = claims_of(param(exchange, "subject_token").unwrap());
        assert_eq!(Some(PERSON), assertion["sub"].as_str());
    }
}

/// The clinician asserted through the CDS client `client`.
fn asserted(client: &str) -> AssertedUser {
    AssertedUser::new(PERSON)
        .unwrap()
        .with_claim("cds_client", Value::from(client))
        .unwrap()
}

/// Returns the JOSE header of the compact JWS `token`.
fn header_of(token: &str) -> Map<String, Value> {
    let header = token.split('.').next().unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).unwrap()).unwrap()
}

#[tokio::test]
async fn the_user_assertion_carries_exactly_its_claims_and_lives_sixty_seconds() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    case.lane
        .for_user(asserted("https://epd-a.test"))
        .await
        .unwrap();
    let exchanges = case.exchanges().await;
    let token = param(&exchanges[0], "subject_token").unwrap();
    assert_eq!(
        Some("urn:ietf:params:oauth:token-type:jwt"),
        param(&exchanges[0], "subject_token_type")
    );
    assert_eq!(
        Some("user-assertion+jwt"),
        header_of(token)["typ"].as_str(),
        "RFC 8725 §3.11 explicit typing"
    );
    let claims = claims_of(token);
    let names: std::collections::BTreeSet<&str> = claims.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        ["aud", "cds_client", "exp", "iat", "iss", "jti", "sub"].into(),
        "no acr and no hook instance"
    );
    assert_eq!(Some(CLIENT), claims["iss"].as_str());
    assert_eq!(Some(PERSON), claims["sub"].as_str());
    assert_eq!(
        Some(format!("{}/token", case.server.uri()).as_str()),
        claims["aud"].as_str(),
        "RFC 7523 §3: the token endpoint"
    );
    assert_eq!(Some("https://epd-a.test"), claims["cds_client"].as_str());
    assert_eq!(
        60,
        claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap()
    );
}

#[tokio::test]
async fn repeated_calls_sign_a_new_assertion_each_and_reuse_one_exchanged_token() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&case.server)
        .await;
    let cdr = case.adapter(
        case.lane
            .for_user(asserted("https://epd-a.test"))
            .await
            .unwrap(),
    );
    cdr.ehr_of(&subject()).await.unwrap();
    cdr.ehr_of(&subject()).await.unwrap();
    assert_eq!(
        1,
        case.exchanges().await.len(),
        "one exchange within the token's lifetime"
    );
}

#[tokio::test]
async fn forgetting_a_subject_drops_its_tokens_so_the_next_call_exchanges_again() {
    let case = Case::start(Some("user/composition-*.r")).await;
    case.issuing().await;
    case.lane
        .for_user(asserted("https://epd-a.test"))
        .await
        .unwrap();
    case.lane
        .for_user(asserted("https://epd-b.test"))
        .await
        .unwrap();
    case.lane
        .for_user(asserted("https://epd-a.test"))
        .await
        .unwrap();
    assert_eq!(2, case.exchanges().await.len());
    case.lane.forget(PERSON);
    case.lane
        .for_user(asserted("https://epd-a.test"))
        .await
        .unwrap();
    case.lane
        .for_user(asserted("https://epd-b.test"))
        .await
        .unwrap();
    assert_eq!(
        4,
        case.exchanges().await.len(),
        "a mapping change drops every client's token of the subject"
    );
}

#[tokio::test]
async fn an_issued_token_the_onward_check_refuses_reaches_no_cdr() {
    for flaw in [
        Flaw::NoActor,
        Flaw::WideScope,
        Flaw::RefreshToken,
        Flaw::Outlives,
    ] {
        let case = Case::start(Some("user/composition-*.r")).await;
        case.issuing_with(flaw).await;
        let refused = case
            .lane
            .for_user(asserted("https://epd-a.test"))
            .await
            .unwrap_err();
        assert!(matches!(refused, OnwardRefusal::Exchange(_)), "{refused:?}");
        assert!(case.cdr_calls().await.is_empty());
    }
}

#[tokio::test]
async fn the_user_assertion_and_the_client_assertion_are_signed_ml_dsa_65() {
    let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65).unwrap();
    let case = Case::start_keyed(Some("user/composition-*.r"), &pair).await;
    case.issuing().await;
    case.lane
        .for_user(asserted("https://epd-a.test"))
        .await
        .unwrap();
    let exchanges = case.exchanges().await;
    for name in ["subject_token", "client_assertion"] {
        let token = param(&exchanges[0], name).unwrap();
        assert_eq!(
            Some("ML-DSA-65"),
            header_of(token)["alg"].as_str(),
            "{name} is signed ML-DSA-65 (RFC 9964 §5)"
        );
    }
}
