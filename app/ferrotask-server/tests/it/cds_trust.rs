// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every check of CDS Hooks 2.0.1, Trusting CDS Clients, refuses its own
//! JWT, and the trusted clients are the `cds_clients` runtime setting as
//! each call reads it (`docs/architecture.md` sections 11.2, 25.11 and
//! 26.4): an ML-DSA-65 JWT from an allow-listed `jku` verifies by default
//! and is refused once the client's `algorithms` leave ML-DSA out, a client
//! added at run time is trusted on its next call, a removed one is refused
//! at once, and a fresh deployment trusts no client.

use std::sync::{Arc, Mutex, PoisonError};

use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::jws::compact::{Header, encode};
use ferrohealth_smart::jws::key::{PrivateKey, SigningKey};
use ferrohealth_smart::resource::cds_hooks::{CdsRefusal, Endpoint};
use ferrohealth_smart::sender::replay::MemoryReplayStore;
use ferrotask_operator_api::settings::schema::CdsClient;
use ferrotask_server::smart::cds::{CdsCheck, CdsTrust, Clients};
use http::StatusCode;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// FerroTASK's public base URL.
const PUBLIC: &str = "https://task.ferrotask.test";

/// The client the cases trust.
pub(crate) const EPD: &str = "https://epd-a.example";

/// A client's signing key: its PEM, the JWK Set entry under its `kid`, and
/// the algorithm it signs with.
pub(crate) struct ClientKey {
    pem: String,
    pub(crate) public: AssertionKey,
    alg: Algorithm,
}

impl ClientKey {
    pub(crate) fn new(
        algorithm: &'static rcgen::SignatureAlgorithm,
        alg: Algorithm,
        kid: &str,
    ) -> Self {
        let pem = rcgen::KeyPair::generate_for(algorithm)
            .unwrap()
            .serialize_pem();
        let public = AssertionKey::from_pem(pem.as_bytes(), None, Some(kid.to_owned()))
            .unwrap()
            .with_algorithm(alg)
            .unwrap();
        Self { pem, public, alg }
    }

    /// Returns a JWT with the header members given, signed with this key.
    pub(crate) fn jwt(
        &self,
        kid: Option<&str>,
        typ: Option<&str>,
        jku: Option<&str>,
        claims: &Claims,
    ) -> String {
        let signing =
            SigningKey::new(PrivateKey::from_pem(self.pem.as_bytes()).unwrap(), self.alg).unwrap();
        let mut header = Header::new(self.alg);
        header.kid = kid.map(str::to_owned);
        header.typ = typ.map(str::to_owned);
        header.jku = jku.map(str::to_owned);
        encode(&header, &claims.json(), &signing).unwrap()
    }
}

/// The claims of a client JWT, each settable.
pub(crate) struct Claims {
    pub(crate) iss: String,
    pub(crate) aud: String,
    pub(crate) iat: i64,
    pub(crate) exp: i64,
}

impl Claims {
    pub(crate) fn now(aud: &str) -> Self {
        let now = jiff::Timestamp::now().as_second();
        Self {
            iss: EPD.to_owned(),
            aud: aud.to_owned(),
            iat: now,
            exp: now + 60,
        }
    }

    #[expect(
        clippy::disallowed_types,
        reason = "a JWT's claims are JSON on the wire"
    )]
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "iss": self.iss, "aud": self.aud, "iat": self.iat, "exp": self.exp,
            "jti": format!("jti-{}", jiff::Timestamp::now().as_nanosecond()),
        })
    }
}

/// The trusted clients, changeable as a runtime setting is.
#[derive(Default)]
struct Setting(Mutex<Vec<CdsClient>>);

impl Setting {
    fn set(&self, clients: Vec<CdsClient>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = clients;
    }
}

impl Clients for Setting {
    fn clients(&self) -> Vec<CdsClient> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The client trusted with the `jku` allow-list `jku`.
fn trusted(jku: &str, algorithms: Option<Vec<Algorithm>>) -> CdsClient {
    CdsClient {
        iss: EPD.to_owned(),
        jku: vec![jku.to_owned()],
        jwks_uri: None,
        clock_tolerance_seconds: 30,
        language: None,
        algorithms: algorithms.map(|list| {
            list.iter()
                .map(|algorithm| algorithm.name().to_owned())
                .collect()
        }),
    }
}

/// A stub serving `keys` as the JWK Set at `/jwks`.
pub(crate) async fn key_set(keys: &[&AssertionKey]) -> MockServer {
    let stub = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(jwk_set(keys)))
        .mount(&stub)
        .await;
    stub
}

fn trust(setting: Arc<Setting>) -> CdsTrust {
    CdsTrust::new(
        Some(PUBLIC.to_owned()),
        setting,
        Arc::new(MemoryReplayStore::with_capacity(64)),
    )
}

async fn refusal(trust: &CdsTrust, jwt: &str) -> CdsRefusal {
    match trust
        .verify(jwt, &Endpoint::Service("sepsis".to_owned()))
        .await
    {
        Err(CdsCheck::Refused(refusal)) => refusal,
        other => panic!("refused by a check, got {other:?}"),
    }
}

// NOTE: CDS Hooks 2.0.1, Trusting CDS Clients and JWT Signing Algorithm; owner decision 17:
// ML-DSA-65 from an allow-listed jku verifies by default, and not once the client leaves it out.
#[tokio::test]
async fn an_ml_dsa_jwt_from_an_allow_listed_jku_verifies_until_its_algorithm_is_left_out() {
    let key = ClientKey::new(&rcgen::PKCS_ML_DSA_65, Algorithm::MlDsa65, "epd-1");
    let stub = key_set(&[&key.public]).await;
    let jku = format!("{}/jwks", stub.uri());
    let setting = Arc::new(Setting::default());
    setting.set(vec![trusted(&jku, None)]);
    let trust = trust(Arc::clone(&setting));
    let aud = format!("{PUBLIC}/cds-services/sepsis");
    let jwt = key.jwt(Some("epd-1"), Some("JWT"), Some(&jku), &Claims::now(&aud));
    let client = trust
        .verify(&jwt, &Endpoint::Service("sepsis".to_owned()))
        .await
        .unwrap();
    assert_eq!(EPD, client.issuer());
    setting.set(vec![trusted(&jku, Some(vec![Algorithm::Es384]))]);
    let again = key.jwt(Some("epd-1"), Some("JWT"), Some(&jku), &Claims::now(&aud));
    assert!(matches!(
        refusal(&trust, &again).await,
        CdsRefusal::Algorithm
    ));
}

/// One refused JWT: what it breaks, the JWT, and the refusal it gets.
type Case = (&'static str, String, fn(&CdsRefusal) -> bool);

/// The JWTs that each break one header check.
fn header_cases(key: &ClientKey, rsa: &ClientKey, jku: &str, now: &Claims) -> Vec<Case> {
    vec![
        (
            "an alg off the list",
            rsa.jwt(Some("epd-rsa"), Some("JWT"), Some(jku), now),
            |r| matches!(r, CdsRefusal::Algorithm),
        ),
        ("no kid", key.jwt(None, Some("JWT"), Some(jku), now), |r| {
            matches!(r, CdsRefusal::NoKid)
        }),
        (
            "a typ other than JWT",
            key.jwt(Some("epd-1"), Some("at+jwt"), Some(jku), now),
            |r| matches!(r, CdsRefusal::Type),
        ),
        (
            "a jku off the allow-list",
            key.jwt(
                Some("epd-1"),
                Some("JWT"),
                Some("https://keys.elsewhere.example/jwks"),
                now,
            ),
            |r| matches!(r, CdsRefusal::Jku),
        ),
        (
            "an unknown kid",
            key.jwt(Some("epd-9"), Some("JWT"), Some(jku), now),
            |r| matches!(r, CdsRefusal::UnknownKey),
        ),
    ]
}

/// The JWTs that each break one claim check.
fn claim_cases(key: &ClientKey, jku: &str, aud: &str) -> Vec<Case> {
    let now = Claims::now(aud);
    let signed = |claims: &Claims| key.jwt(Some("epd-1"), Some("JWT"), Some(jku), claims);
    vec![
        (
            "an expired JWT",
            signed(&Claims {
                iat: now.iat - 600,
                exp: now.iat - 300,
                ..Claims::now(aud)
            }),
            |r| matches!(r, CdsRefusal::Expired),
        ),
        (
            "an iat in the future",
            signed(&Claims {
                iat: now.iat + 300,
                exp: now.iat + 360,
                ..Claims::now(aud)
            }),
            |r| matches!(r, CdsRefusal::IssuedInFuture),
        ),
        (
            "an aud of another endpoint",
            signed(&Claims::now(&format!("{PUBLIC}/cds-services/other"))),
            |r| matches!(r, CdsRefusal::Audience),
        ),
        (
            "an iss no client carries",
            signed(&Claims {
                iss: "https://epd-z.example".to_owned(),
                ..Claims::now(aud)
            }),
            |r| matches!(r, CdsRefusal::Issuer),
        ),
    ]
}

#[tokio::test]
async fn each_header_and_claim_check_refuses_its_own_jwt_with_401() {
    let key = ClientKey::new(&rcgen::PKCS_ECDSA_P384_SHA384, Algorithm::Es384, "epd-1");
    let rsa = ClientKey::new(&rcgen::PKCS_RSA_SHA256, Algorithm::Rs256, "epd-rsa");
    let stub = key_set(&[&key.public, &rsa.public]).await;
    let jku = format!("{}/jwks", stub.uri());
    let setting = Arc::new(Setting::default());
    setting.set(vec![trusted(&jku, None)]);
    let trust = trust(setting);
    let aud = format!("{PUBLIC}/cds-services/sepsis");
    let mut cases = header_cases(&key, &rsa, &jku, &Claims::now(&aud));
    cases.extend(claim_cases(&key, &jku, &aud));
    for (case, jwt, expected) in cases {
        let refused = refusal(&trust, &jwt).await;
        assert!(expected(&refused), "{case}: {refused:?}");
        assert_eq!(StatusCode::UNAUTHORIZED, refused.status(), "{case}");
    }
    let signed = key.jwt(Some("epd-1"), Some("JWT"), Some(&jku), &Claims::now(&aud));
    let mut tampered = signed.clone();
    tampered.push('A');
    assert!(
        matches!(
            refusal(&trust, &tampered).await,
            CdsRefusal::Signature | CdsRefusal::Malformed
        ),
        "a signature that does not verify"
    );
    trust
        .verify(&signed, &Endpoint::Service("sepsis".to_owned()))
        .await
        .unwrap();
    assert!(
        matches!(refusal(&trust, &signed).await, CdsRefusal::Replayed),
        "a jti seen before"
    );
}

#[tokio::test]
async fn the_trusted_clients_are_read_at_each_call() {
    let key = ClientKey::new(&rcgen::PKCS_ML_DSA_65, Algorithm::MlDsa65, "epd-1");
    let stub = key_set(&[&key.public]).await;
    let jku = format!("{}/jwks", stub.uri());
    let setting = Arc::new(Setting::default());
    let trust = trust(Arc::clone(&setting));
    let aud = format!("{PUBLIC}/cds-services/sepsis");
    let jwt = || key.jwt(Some("epd-1"), Some("JWT"), Some(&jku), &Claims::now(&aud));
    assert!(
        matches!(refusal(&trust, &jwt()).await, CdsRefusal::Issuer),
        "a fresh deployment trusts no client"
    );
    setting.set(vec![trusted(&jku, None)]);
    trust
        .verify(&jwt(), &Endpoint::Service("sepsis".to_owned()))
        .await
        .expect("a client added at run time is trusted on its next call");
    setting.set(Vec::new());
    assert!(
        matches!(refusal(&trust, &jwt()).await, CdsRefusal::Issuer),
        "a removed client is refused at once"
    );
}
