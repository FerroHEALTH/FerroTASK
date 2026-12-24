// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console a test drives: signed in at a `wiremock` OpenID Provider that
//! signs its ID Tokens with ML-DSA-65, and calling a `wiremock` FerroTASK
//! server that answers the invented fixtures under `tests/fixtures/ferrotask/`.

use std::collections::BTreeMap;
use std::error::Error;

use app::config::{Config, Server};
use app::ferrotask::Ferrotask;
use app::sign_in::sign_in;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrohealth_session::clock::Clock;
use ferrohealth_session::config::oidc::OidcSection;
use ferrohealth_session::config::session::SessionSection;
use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use laravel::Application;
use laravel::testing::{MakesHttpRequests as _, TestResponse};
use serde::Serialize;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::stub::Stub;

/// The operator's synthetic access token.
pub(crate) const ACCESS: &str = "synthetic-operator-access-token";

/// The operator's synthetic refresh token.
pub(crate) const REFRESH: &str = "synthetic-operator-refresh-token";

/// The cookie that names the operator's session.
pub(crate) const SESSION_COOKIE: &str = "ferrotask_console_session";

/// The console's client id at the provider.
const CLIENT_ID: &str = "ferrotask-console";

/// The operator API's root under the server.
const OPERATOR: &str = "/ferrotask/operator/v1";

/// The claims of a synthetic ID Token (OpenID Connect Core 1.0 §2).
#[derive(Serialize)]
struct IdToken<'a> {
    iss: &'a str,
    sub: &'a str,
    aud: &'a str,
    exp: i64,
    iat: i64,
    nonce: &'a str,
    name: &'a str,
}

/// The fixture `name`, as the stub server of the browser suite answers it.
pub(crate) fn fixture(name: &str) -> Result<String, Box<dyn Error>> {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ferrotask")
        .join(name);
    Ok(std::fs::read_to_string(file)?)
}

/// A console signed in at a test provider, over a `wiremock` server.
pub(crate) struct Console {
    /// The app.
    pub(crate) app: Application,
    /// The provider.
    pub(crate) provider: Stub,
    /// The provider's signing key.
    key: AssertionKey,
    /// The FerroTASK server.
    pub(crate) ferrotask: Stub,
}

impl Console {
    /// A console whose provider and server are fresh.
    pub(crate) async fn start() -> Result<Self, Box<dyn Error>> {
        let ferrotask = MockServer::start().await;
        let base = format!("{}/", ferrotask.uri());
        Self::over(ferrotask, base, Server::default()).await
    }

    /// A console whose provider and server are fresh, behind a proxy in
    /// `10.0.0.0/8`.
    pub(crate) async fn proxied() -> Result<Self, Box<dyn Error>> {
        let ferrotask = MockServer::start().await;
        let base = format!("{}/", ferrotask.uri());
        let server = Server {
            trusted_proxies: vec!["10.0.0.0/8".parse()?],
        };
        Self::over(ferrotask, base, server).await
    }

    /// A console whose server address answers nothing.
    pub(crate) async fn unreachable() -> Result<Self, Box<dyn Error>> {
        let released = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        Self::over(
            MockServer::start().await,
            format!("http://{released}/"),
            Server::default(),
        )
        .await
    }

    async fn over(
        ferrotask: MockServer,
        base: String,
        server: Server,
    ) -> Result<Self, Box<dyn Error>> {
        let ferrotask = Stub::from(ferrotask);
        crate::served::guard(&ferrotask).await?;
        let provider = Stub::from(MockServer::start().await);
        let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)?.serialize_pem();
        let key = AssertionKey::from_pem(pem.as_bytes(), None, Some(String::from("synthetic-1")))?;
        Mock::given(method("GET"))
            .and(path("/jwks"))
            .respond_with(ResponseTemplate::new(200).set_body_string(jwk_set(&[&key]).to_string()))
            .mount(&provider)
            .await;
        let issuer = provider.uri();
        let mut oidc = OidcSection {
            issuer: SecretUrl::new(issuer.clone()),
            authorization_endpoint: Some(SecretUrl::new(format!("{issuer}/authorize"))),
            token_endpoint: Some(SecretUrl::new(format!("{issuer}/token"))),
            jwks_uri: Some(SecretUrl::new(format!("{issuer}/jwks"))),
            end_session_endpoint: Some(SecretUrl::new(format!("{issuer}/logout"))),
            post_logout_redirect_uri: Some(SecretUrl::new("http://127.0.0.1:3000/signed-out")),
            client_id: String::from(CLIENT_ID),
            redirect_uri: SecretUrl::new("http://127.0.0.1:3000/auth/callback"),
            ..OidcSection::default()
        };
        oidc.launch.audience = Some(base.clone());
        let config = Config {
            server,
            ferrotask: app::config::Ferrotask {
                base_url: base,
                ..app::config::Ferrotask::default()
            },
            oidc: Some(oidc),
            session: SessionSection {
                secure_cookie: false,
                ..SessionSection::default()
            },
            ..Config::default()
        };
        let settings = config.resolve()?;
        let sign_in = sign_in(&settings, Clock::system()).await?;
        let app = app::testing::configure(
            settings.server,
            settings.site,
            sign_in,
            Ferrotask::new(&settings.ferrotask)?,
        )
        .create();
        Ok(Self {
            app,
            provider,
            key,
            ferrotask,
        })
    }

    /// Mounts every fixture the Overview reads at its operator API address.
    pub(crate) async fn serve_fixtures(&self) -> Result<(), Box<dyn Error>> {
        for (at, name) in [
            ("/execution_count", "execution-count.json"),
            ("/work_plan_execution", "executions-attention.json"),
            ("/queue", "queue.json"),
            ("/daily_count", "daily-count.json"),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("{OPERATOR}{at}")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_raw(fixture(name)?, "application/json"),
                )
                .mount(&self.ferrotask)
                .await;
        }
        Ok(())
    }

    /// Signs an operator in and returns the session cookie's value, with
    /// every answer of the flow for a test that inspects them.
    pub(crate) async fn sign_in(&self) -> Result<(String, Vec<TestResponse>), Box<dyn Error>> {
        let begun = self.app.get("/login?return=%2F").await;
        let location = Url::parse(begun.header("location").ok_or("a redirect")?)?;
        let query: BTreeMap<String, String> = location.query_pairs().into_owned().collect();
        let nonce = query.get("nonce").ok_or("a nonce")?;
        let state = query.get("state").ok_or("a state")?;
        let now = jiff::Timestamp::now().as_second();
        let issuer = self.provider.uri();
        let id_token = self.key.sign(
            "JWT",
            &IdToken {
                iss: &issuer,
                sub: "synthetic-operator",
                aud: CLIENT_ID,
                exp: now + 600,
                iat: now,
                nonce,
                name: "Synthetic Operator",
            },
        )?;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"access_token":"{ACCESS}","token_type":"Bearer","expires_in":3600,"refresh_token":"{REFRESH}","scope":"openid","id_token":"{id_token}"}}"#
            )))
            .up_to_n_times(1)
            .mount(&self.provider)
            .await;
        let back = self
            .app
            .get(format!("/auth/callback?code=synthetic-code&state={state}"))
            .with_cookies_from(&begun)
            .await;
        let session = back.cookie(SESSION_COOKIE).ok_or("a session cookie")?;
        Ok((session, vec![begun, back]))
    }
}

/// Everything `response` carries: its status, every header and its body.
pub(crate) fn carried(response: &TestResponse) -> String {
    let headers: Vec<String> = response
        .headers()
        .iter()
        .map(|(name, value)| format!("{name}: {}", String::from_utf8_lossy(value.as_bytes())))
        .collect();
    format!(
        "{}\n{}\n{}",
        response.status(),
        headers.join("\n"),
        response.text()
    )
}
