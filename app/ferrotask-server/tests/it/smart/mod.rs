// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The SMART App Launch 2.2.0 resource server (docs/architecture.md section
//! 11.5): every REST API route checked against the scope table with the
//! roles of the `roles` runtime setting, ML-DSA alone by default (section
//! 26.4), refusals as the binding's problem details, no token in a log line, and the CDS
//! Hooks client JWT check per trusted client (section 11.2), against an
//! issuer whose key set is a file and a CDS client key set on a stub.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::routing::{get, post};
use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_operator_api::settings::schema::Roles;
use ferrotask_server::config::Config;
use ferrotask_server::smart::Smart;
use ferrotask_server::smart::guard::{Acting, Roster, guard};
use ferrotask_server::smart::table;
use http::StatusCode;

mod cds_client;
mod configuration;
mod retry;

/// The issuer the API trusts.
pub(crate) const ISSUER: &str = "https://as.ferrotask.test";

/// FerroTASK's public base URL, the audience of its tokens.
pub(crate) const PUBLIC: &str = "https://task.ferrotask.test";

/// A key of `rcgen` algorithm `algorithm`, signing under `jws` with key id
/// `kid`.
fn key(algorithm: &'static rcgen::SignatureAlgorithm, jws: Algorithm, kid: &str) -> AssertionKey {
    let pem = rcgen::KeyPair::generate_for(algorithm)
        .unwrap()
        .serialize_pem();
    AssertionKey::from_pem(pem.as_bytes(), None, Some(kid.to_owned()))
        .unwrap()
        .with_algorithm(jws)
        .unwrap()
}

/// An ML-DSA-65 key (RFC 9964 §5).
pub(crate) fn ml_dsa(kid: &str) -> AssertionKey {
    key(&rcgen::PKCS_ML_DSA_65, Algorithm::MlDsa65, kid)
}

/// An RSA key signing RS256.
fn rs256(kid: &str) -> AssertionKey {
    key(&rcgen::PKCS_RSA_SHA256, Algorithm::Rs256, kid)
}

/// Returns an RFC 9068 access token of `key` for the person `subject`,
/// holding `scope` and `roles`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn token(key: &AssertionKey, subject: &str, scope: &str, roles: &[&str]) -> String {
    let now = jiff::Timestamp::now().as_second();
    let claims = serde_json::json!({
        "iss": ISSUER, "sub": subject, "client_id": "worklist-app", "aud": PUBLIC,
        "iat": now, "exp": now + 600, "jti": format!("{subject}-{}", jiff::Timestamp::now().as_nanosecond()),
        "scope": scope, "roles": roles, "fhirUser": "https://fhir.ferrotask.test/Practitioner/1",
    });
    key.sign("at+jwt", &claims).unwrap()
}

/// The role claims a test changes at run time.
#[derive(Default)]
pub(crate) struct Claims(Mutex<Roles>);

impl Claims {
    pub(crate) fn set(&self, roles: Roles) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = roles;
    }
}

impl Roster for Claims {
    fn roles(&self) -> Roles {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The guarded API of one case.
struct Api {
    base: String,
    client: reqwest::Client,
    claims: Arc<Claims>,
    _keys: tempfile::TempDir,
}

impl Api {
    async fn get(&self, route: &str, token: Option<&str>) -> reqwest::Response {
        self.send(self.client.get(format!("{}{route}", self.base)), token)
            .await
    }

    async fn post(&self, route: &str, token: Option<&str>) -> reqwest::Response {
        self.send(self.client.post(format!("{}{route}", self.base)), token)
            .await
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        token: Option<&str>,
    ) -> reqwest::Response {
        match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
        .send()
        .await
        .unwrap()
    }
}

/// The execution search, a route over every execution.
const DEFINITION: &str = "/ferrotask/rest/openehr/v1/work_plan_execution";

/// The members of the binding's problem details a refusal is read by.
#[derive(serde::Deserialize)]
struct ErrorBody {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    violations: Vec<String>,
    codes: Vec<CodedError>,
}

/// One code of the `codes` extension member.
#[derive(serde::Deserialize)]
struct CodedError {
    terminology: String,
    code: String,
}

/// The handler every API route answers with: the roles of the person the
/// guard admitted.
async fn whoami(acting: Acting) -> String {
    let person = acting.person();
    let roles: Vec<&str> = Role::ALL
        .iter()
        .filter(|role| person.holds(**role))
        .map(|role| match role {
            Role::Administrator => "administrator",
            Role::ClinicalApprover => "clinical_approver",
            Role::PrivacyOfficer => "privacy_officer",
            Role::Operator => "operator",
            Role::Reviewer => "reviewer",
            Role::Assigner => "assigner",
            Role::RecordCorrector => "record_corrector",
        })
        .collect();
    format!("{} {}", person.subject(), roles.join(","))
}

/// Returns `api` behind the guard, trusting `keys` as the issuer's key set,
/// with `extra` TOML under `[auth]` and the base path `base`, the role
/// claims the case sets and the directory holding the key set.
pub(crate) fn guarded(
    api: Router,
    keys: &[&AssertionKey],
    extra: &str,
    base: &str,
) -> (Router, Arc<Claims>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let jwks = dir.path().join("jwks.json");
    std::fs::File::create(&jwks)
        .unwrap()
        .write_all(jwk_set(keys).to_string().as_bytes())
        .unwrap();
    let text = format!(
        "[auth]\nadministrator_claim = \"ferrotask-admin\"\npublic_url = \"{PUBLIC}\"\n{extra}\n\
         [auth.issuer.main]\nissuer = \"{ISSUER}\"\njwks_file = \"{}\"\n",
        jwks.display()
    );
    let config = Config::from_sources(Some(&text), &BTreeMap::new()).unwrap();
    let smart = Smart::new(&config.auth.resolve().unwrap()).unwrap();
    let claims = Arc::new(Claims::default());
    let roles: Arc<dyn Roster> = Arc::<Claims>::clone(&claims);
    (guard(api, &smart, roles, base), claims, dir)
}

/// Serves the guarded API, trusting `keys` as the issuer's key set, with
/// `extra` TOML under `[auth]` and the base path `base`.
async fn serve(keys: &[&AssertionKey], extra: &str, base: &str) -> Api {
    let api = Router::new()
        .route(
            "/ferrotask/rest/openehr/v1/work_plan_execution",
            get(whoami),
        )
        .route("/ferrotask/rest/openehr/v1/halt", post(whoami))
        .route("/ferrotask/rest/openehr/v1/unattended_act", get(whoami))
        .route("/ferrotask/rest/openehr/v1/setting/{group}", get(whoami))
        .route("/ferrotask/rest/openehr/v1/unlisted", get(whoami))
        .route(
            "/ferrotask/rest/openehr/v1/held_commit/{commit_id}/decision",
            post(whoami),
        )
        .route(
            "/ferrotask/rest/openehr/v1/pending_commit/{commit_id}/retry",
            post(whoami),
        )
        .route(
            "/ferrotask/operator/v1/work_plan_execution/{uid}",
            get(whoami),
        )
        .route("/ferrotask/operator/v1/work_plan_execution", get(whoami))
        .route("/ferrotask/operator/v1/execution_count", get(whoami))
        .route("/ferrotask/operator/v1/daily_count", get(whoami))
        .route("/ferrotask/operator/v1/deployment", get(whoami))
        .route("/ferrotask/operator/v1/queue", get(whoami))
        .route("/ferrotask/operator/v1/commit_point", get(whoami))
        .route("/ferrotask/operator/v1/acceptance_rate", get(whoami))
        .route("/ferrotask/operator/v1/operator_action", get(whoami))
        .route("/health/live", get(|| async { "live" }));
    let (api, claims, dir) = guarded(api, keys, extra, base);
    let app = if base.is_empty() {
        api
    } else {
        Router::new().nest(base, api)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Api {
        base: format!("http://{address}{base}"),
        client: reqwest::Client::new(),
        claims,
        _keys: dir,
    }
}

#[tokio::test]
async fn a_route_over_every_resource_needs_its_family_and_permission_on_every_resource() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    let searcher = token(&key, "person-1", "user/execution-*.s", &[]);
    let response = api.get(DEFINITION, Some(&searcher)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "person-1 ");
    let narrow = token(&key, "person-1", "user/execution-org.example::*.s", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&narrow)).await.status(),
        StatusCode::FORBIDDEN,
        "a pattern of one namespace covers not every resource"
    );
    let writer = token(&key, "person-1", "user/execution-*.cu", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&writer)).await.status(),
        StatusCode::FORBIDDEN,
        "a create and update grant searches nothing"
    );
    let other = token(&key, "person-1", "user/task-*.cruds", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&other)).await.status(),
        StatusCode::FORBIDDEN,
        "another family grants nothing"
    );
    let legacy = token(&key, "person-1", "user/task-*.r", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&legacy)).await.status(),
        StatusCode::FORBIDDEN,
        "a scope of no registered family grants nothing"
    );
    // NOTE: docs/architecture.md section 11.5: the health routes stay outside the guard.
    assert_eq!(api.get("/health/live", None).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_route_the_scope_table_does_not_name_fails_closed() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    let every = "user/plan-*.cruds user/module-*.cruds user/execution-*.cruds \
                 user/task-*.cruds user/evaluation-*.cruds user/admin-*.cruds";
    let all = token(&key, "person-1", every, &["ferrotask-admin"]);
    let response = api
        .get("/ferrotask/rest/openehr/v1/unlisted", Some(&all))
        .await;
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "no scope reaches an unscoped route"
    );
    let unmatched = api
        .get("/ferrotask/rest/openehr/v1/nowhere/at/all", Some(&all))
        .await;
    assert_eq!(unmatched.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_missing_or_bad_token_answers_401_with_the_bearer_challenge_and_a_problem() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    let response = api.get(DEFINITION, None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let challenge = response.headers()["www-authenticate"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(challenge.starts_with("Bearer"), "{challenge}");
    assert!(challenge.contains("realm=\"ferrotask\""), "{challenge}");
    assert_eq!(
        response.headers()["content-type"],
        "application/problem+json"
    );
    let body: ErrorBody = response.json().await.unwrap();
    assert_eq!(body.kind, "https://ferrotask.eu/problems/unauthenticated");
    assert_eq!(body.codes[0].terminology, "openehr_proc");
    assert_eq!(body.codes[0].code, "P-UNAUTHENTICATED");
    let response = api
        .get("/ferrotask/rest/openehr/v1/unattended_act", None)
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let cds: ErrorBody = response.json().await.unwrap();
    assert_eq!(cds.codes[0].terminology, "openehr_cds");
    assert_eq!(cds.codes[0].code, "B-UNAUTHENTICATED");
    assert_eq!(0, body.violations.len());
    let stranger = ml_dsa("pq-2");
    let foreign = token(&stranger, "person-1", "user/execution-*.s", &[]);
    let response = api.get(DEFINITION, Some(&foreign)).await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "a key the issuer does not hold"
    );
    let challenge = response.headers()["www-authenticate"].to_str().unwrap();
    assert!(challenge.contains("invalid_token"), "{challenge}");
}

#[tokio::test]
async fn the_guard_holds_routes_under_a_base_path() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "/task").await;
    assert_eq!(
        api.get(DEFINITION, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let reader = token(&key, "person-1", "user/execution-*.s", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&reader)).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn an_ml_dsa_token_is_accepted_and_an_rs256_one_refused_by_default() {
    let pq = ml_dsa("pq-1");
    let classical = rs256("rsa-1");
    let api = serve(&[&pq, &classical], "", "").await;
    let quantum_safe = token(&pq, "person-1", "user/execution-*.s", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&quantum_safe)).await.status(),
        StatusCode::OK
    );
    let rsa = token(&classical, "person-1", "user/execution-*.s", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&rsa)).await.status(),
        StatusCode::UNAUTHORIZED,
        "post_quantum_only is on unless set"
    );
}

#[tokio::test]
async fn both_tokens_are_accepted_with_post_quantum_only_off() {
    let pq = ml_dsa("pq-1");
    let classical = rs256("rsa-1");
    let api = serve(&[&pq, &classical], "post_quantum_only = false", "").await;
    let quantum_safe = token(&pq, "person-1", "user/execution-*.s", &[]);
    let rsa = token(&classical, "person-1", "user/execution-*.s", &[]);
    assert_eq!(
        api.get(DEFINITION, Some(&quantum_safe)).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        api.get(DEFINITION, Some(&rsa)).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_role_claim_set_at_run_time_admits_its_holder_on_the_next_request() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    let clinician = token(
        &key,
        "clinician-1",
        "user/admin-halt.c",
        &["cardiology-approver"],
    );
    assert_eq!(
        api.post("/ferrotask/rest/openehr/v1/halt", Some(&clinician))
            .await
            .status(),
        StatusCode::FORBIDDEN,
        "no clinical approver claim is set"
    );
    api.claims.set(Roles {
        clinical_approver: Some(String::from("cardiology-approver")),
        ..Roles::default()
    });
    let response = api
        .post("/ferrotask/rest/openehr/v1/halt", Some(&clinician))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.text().await.unwrap(),
        "clinician-1 clinical_approver"
    );
}

#[tokio::test]
async fn the_bootstrap_administrator_claim_names_the_administrator() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    let admin = token(
        &key,
        "admin-1",
        "user/admin-setting.r",
        &["ferrotask-admin"],
    );
    let response = api
        .get("/ferrotask/rest/openehr/v1/setting/runtime", Some(&admin))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "admin-1 administrator");
    let nobody = token(&key, "person-1", "user/admin-setting.r", &["clinician"]);
    assert_eq!(
        api.get("/ferrotask/rest/openehr/v1/setting/runtime", Some(&nobody))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

/// A writer the subscriber logs into, read back after the requests.
#[derive(Clone, Default)]
pub(crate) struct Captured(pub(crate) Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

#[test]
fn no_token_reaches_a_log_line() {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(captured.clone())
        .finish();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let key = ml_dsa("pq-1");
    let stranger = ml_dsa("pq-2");
    let admitted = token(&key, "person-1", "user/execution-*.s", &[]);
    let forbidden = token(&key, "person-1", "user/task-*.r", &[]);
    let invalid = token(&stranger, "person-1", "user/execution-*.s", &[]);
    tracing::subscriber::with_default(subscriber, || {
        runtime.block_on(async {
            let api = serve(&[&key], "", "").await;
            assert_eq!(
                api.get(DEFINITION, Some(&admitted)).await.status(),
                StatusCode::OK
            );
            assert_eq!(
                api.get(DEFINITION, Some(&forbidden)).await.status(),
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                api.get(DEFINITION, Some(&invalid)).await.status(),
                StatusCode::UNAUTHORIZED
            );
        });
    });
    let log = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("/ferrotask/rest/openehr/v1/work_plan_execution"),
        "the audit lines were captured: {log}"
    );
    for token in [&admitted, &forbidden, &invalid] {
        let signature = token.rsplit('.').next().unwrap();
        let payload = token.split('.').nth(1).unwrap();
        assert!(
            !log.contains(signature),
            "a token signature reached the log"
        );
        assert!(!log.contains(payload), "a token payload reached the log");
    }
}

#[test]
fn the_deployment_page_lists_every_rule_the_table_enforces() {
    let page = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/deployment.md"
    ))
    .unwrap();
    for rule in table::RULES.iter() {
        let row = format!(
            "| `{}` | `{}` | `{}` |",
            rule.method,
            rule.route,
            rule.example_scope()
        );
        assert!(page.contains(&row), "docs/deployment.md lists {row}");
    }
}

/// The operator instance views: one execution, by a uid invented for the
/// case, and the executions that need attention.
const INSTANCES: [&str; 2] = [
    "/ferrotask/operator/v1/work_plan_execution/0b5a6f1e-7c2d-4e8a-9f10-3c4d5e6f7a8b",
    "/ferrotask/operator/v1/work_plan_execution?attention=true",
];

#[tokio::test]
async fn an_operator_instance_view_needs_admin_operator_read_and_the_operator_role() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    api.claims.set(Roles {
        operator: Some(String::from("ward-operator")),
        ..Roles::default()
    });
    let operator = token(
        &key,
        "operator-1",
        "user/admin-operator.r",
        &["ward-operator"],
    );
    for instance in INSTANCES {
        let response = api.get(instance, Some(&operator)).await;
        assert_eq!(response.status(), StatusCode::OK, "{instance}");
        assert_eq!(response.text().await.unwrap(), "operator-1 operator");
        for (scope, roles, why) in [
            (
                "user/admin-operator.r",
                &[][..],
                "the scope without the operator role",
            ),
            (
                "user/admin-operator.r",
                &["ferrotask-admin"][..],
                "an administrator is no operator",
            ),
            (
                "user/execution-*.r",
                &["ward-operator"][..],
                "the REST read scope reads no operator view",
            ),
            (
                "user/admin-halt.cruds",
                &["ward-operator"][..],
                "another area grants nothing",
            ),
            (
                "user/admin-operator.s",
                &["ward-operator"][..],
                "a search grant reads no instance",
            ),
        ] {
            let refused = token(&key, "operator-1", scope, roles);
            assert_eq!(
                api.get(instance, Some(&refused)).await.status(),
                StatusCode::FORBIDDEN,
                "{instance}: {why}"
            );
        }
        assert_eq!(
            api.get(instance, None).await.status(),
            StatusCode::UNAUTHORIZED,
            "{instance}"
        );
    }
}

/// The operator reads that show no instance.
const GOVERNANCE: [&str; 7] = [
    "/ferrotask/operator/v1/execution_count",
    "/ferrotask/operator/v1/daily_count",
    "/ferrotask/operator/v1/deployment",
    "/ferrotask/operator/v1/queue",
    "/ferrotask/operator/v1/commit_point",
    "/ferrotask/operator/v1/acceptance_rate",
    "/ferrotask/operator/v1/operator_action",
];

#[tokio::test]
async fn each_governance_read_needs_admin_operator_read_and_the_operator_role() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    api.claims.set(Roles {
        operator: Some(String::from("ward-operator")),
        ..Roles::default()
    });
    let operator = token(
        &key,
        "operator-1",
        "user/admin-operator.r",
        &["ward-operator"],
    );
    for route in GOVERNANCE {
        let response = api.get(route, Some(&operator)).await;
        assert_eq!(response.status(), StatusCode::OK, "{route}");
        assert_eq!(response.text().await.unwrap(), "operator-1 operator");
        for (scope, roles, why) in [
            (
                "user/admin-operator.r",
                &[][..],
                "the scope without the operator role",
            ),
            (
                "user/admin-operator.r",
                &["ferrotask-admin"][..],
                "an administrator is no operator",
            ),
            (
                "user/plan-*.rs user/module-*.rs user/evaluation-*.rs",
                &["ward-operator"][..],
                "the REST artefact and evaluation scopes read no operator view",
            ),
            (
                "user/admin-setting.rs user/admin-halt.cruds",
                &["ward-operator"][..],
                "another area grants nothing",
            ),
            (
                "user/admin-operator.s",
                &["ward-operator"][..],
                "a search grant reads nothing",
            ),
        ] {
            let refused = token(&key, "operator-1", scope, roles);
            assert_eq!(
                api.get(route, Some(&refused)).await.status(),
                StatusCode::FORBIDDEN,
                "{route}: {why}"
            );
        }
        assert_eq!(
            api.get(route, None).await.status(),
            StatusCode::UNAUTHORIZED,
            "{route}"
        );
    }
}

#[tokio::test]
async fn an_operator_takes_no_halt_held_commit_or_settings_step() {
    let key = ml_dsa("pq-1");
    let api = serve(&[&key], "", "").await;
    api.claims.set(Roles {
        operator: Some(String::from("ward-operator")),
        ..Roles::default()
    });
    let steps = "user/admin-operator.r user/admin-halt.cruds user/admin-setting.rs";
    let operator = token(&key, "operator-1", steps, &["ward-operator"]);
    for (post, route) in [
        (true, "/ferrotask/rest/openehr/v1/halt"),
        (
            true,
            "/ferrotask/rest/openehr/v1/held_commit/0b5a6f1e-7c2d-4e8a-9f10-3c4d5e6f7a8b/decision",
        ),
        (false, "/ferrotask/rest/openehr/v1/setting/limits"),
    ] {
        let response = if post {
            api.post(route, Some(&operator)).await
        } else {
            api.get(route, Some(&operator)).await
        };
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{route}");
    }
    let admin = token(
        &key,
        "admin-1",
        "user/admin-operator.r",
        &["ferrotask-admin"],
    );
    assert_eq!(
        api.post("/ferrotask/rest/openehr/v1/halt", Some(&admin))
            .await
            .status(),
        StatusCode::FORBIDDEN,
        "the operator scope takes no halt step"
    );
}
