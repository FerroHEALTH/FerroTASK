// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask-bench perf-arm`: one arm of the performance gate (#871), the
//! FerroTASK half of `ferrohealth-perf ab`.
//!
//! The arm starts the testkit's PostgreSQL over verified TLS and its
//! reference CDR, authenticated and over mutual TLS, trusting the testkit's
//! issuer, with the service identity granted the change feed. It hosts the
//! authorization server's token endpoint, which issues the service
//! identity's bound tokens and exchanges a person's token for the CDR
//! (RFC 8693). It migrates the store with this tree's code, seeds the
//! runtime settings, the `cdr` group naming that CDR, and the reference
//! load of [`Options::executions`] active executions of one approved work
//! plan, writes the configuration with its service identity, onward
//! exchange and access record lane, and starts `ferrotask serve` from
//! `--binary` on `--port`. It then writes `arm.env`
//! in `--dir`: the server's process id and URL, the database URL the tool
//! counts transactions on, and the plan's per-arm values. It stops the
//! server and the database on `SIGTERM` or `SIGINT`.
//!
//! The executions are named [`execution`]`(n)`, the same in every arm, so
//! the plan's counter reaches the same execution in both; each holds one
//! task a nurse performs, the role the token's `USER` claim maps to. No specification
//! governs the gate: our own design.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ehds_logging::map::CategoryMap;
use ehds_logging::record::AccessRecord;
use ehds_logging::sink::{AccessSink, Reservation, SinkError};
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::Create;
use ferrotask_server::audit::AccessLog;
use ferrotask_server::config::keys::{JournalKey, journal_user_id};
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::journal::Lane;
use ferrotask_server::settings::Group;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_server::settings::service::{Committed, SettingsService};
use ferrotask_store::executor;
use ferrotask_store::journal::{JournalSigner, SigningRole};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::containers::{cdr, postgres};
use ferrotask_testkit::issuer::{AUDIENCE, ISSUER, TestIssuer};
use ferrotask_testkit::tls::TlsMaterial;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use uuid::Uuid;

/// The service identity's client id and the change feed reader it is
/// granted.
const SERVICE: &str = "ferrotask";

/// The scope the onward exchange asks for, the `cdr` setting's ceiling.
const CEILING: &str = "user/composition-*.r";

/// The authentication assurance of the person's login.
const ACR: &str = "http://eidas.europa.eu/LoA/substantial";

/// The key-encryption key and the lookup key, as the configuration names
/// them; throwaway values of a throwaway database.
const KEK: (&str, [u8; 32]) = ("perf-kek", [0x4b; 32]);
const LOOKUP: (&str, [u8; 32]) = ("perf-lookup", [0x6c; 32]);

/// The executions seeded at once, each on a connection of its own.
const WORKERS: u32 = 16;

/// The EHRs the executions are spread over, each seeded on the CDR, whose
/// readability every request of the caller asks.
const EHRS: usize = 200;

/// The instant every seeding act takes effect at.
const AT: &str = "2027-01-04T12:00:00Z";

/// One arm of the gate.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// The `ferrotask` binary the arm serves.
    #[arg(long)]
    binary: PathBuf,
    /// The arm's work directory, which `arm.env` is written to.
    #[arg(long)]
    dir: PathBuf,
    /// The loopback port the server listens on.
    #[arg(long)]
    port: u16,
    /// The active executions seeded: the reference load.
    #[arg(long, default_value_t = 50_000)]
    executions: usize,
}

/// Why the arm did not start.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ArmError {
    /// The testkit could not start the database.
    #[error("the database did not start")]
    Harness(#[from] ferrotask_testkit::containers::HarnessError),
    /// A store URL did not read.
    #[error("a store URL did not read")]
    Transport(#[from] ferrotask_store::transport::TransportError),
    /// The store refused a connection, the migration or a statement.
    #[error("the store refused the arm")]
    Store(#[from] ferrotask_store::store::StoreError),
    /// A seeding statement failed.
    #[error("a seeding statement failed")]
    Sql(#[from] sqlx::Error),
    /// The executions could not be seeded.
    #[error("an execution was not seeded")]
    Executor(#[from] executor::ExecutorError),
    /// A subject key could not be made.
    #[error("a subject key was not made")]
    Subject(#[from] subject::SubjectError),
    /// A key could not be made or read.
    #[error("a key was not made")]
    Seal(#[from] ferrotask_store::seal::SealError),
    /// The journal key could not be made or encoded.
    #[error("the journal key was not made")]
    Journal(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The settings were not seeded.
    #[error("the settings were not seeded")]
    Settings(#[from] ferrotask_server::settings::migrate::MigrateError),
    /// The token key could not be made or used.
    #[error("the token key was not made")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A file of the arm could not be written.
    #[error("a file of the arm was not written")]
    Io(#[from] std::io::Error),
    /// A value did not read.
    #[error("a value did not read")]
    Json(#[from] serde_json::Error),
    /// The server did not answer ready.
    #[error("the server did not answer ready within {0:?}; see server.log")]
    NotReady(Duration),
}

/// The uid of execution `n`, the same in every arm: its last group is `n`
/// in twelve decimal digits, so the plan's counter names it.
pub(crate) fn execution(n: usize) -> Result<Uuid, uuid::Error> {
    Uuid::parse_str(&format!("0196f1f4-8c3a-4d2e-9b1a-{n:012}"))
}

/// The work plan every execution runs: one task with no performer.
fn plan() -> Result<WorkPlan, serde_json::Error> {
    serde_json::from_value(serde_json::json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.perf::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Ward round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": [{
                    "_type": "PERFORMABLE_TASK", "id": "t1", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "check obs"}, "required": true,
                    "performer": {"_type": "PERFORMER_SPEC", "roles": [{
                        "_type": "DV_CODED_TEXT", "value": "nurse",
                        "defining_code": {"_type": "CODE_PHRASE",
                            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                            "code_string": "nurse"}
                    }]}
                }]
            }
        }]
    }))
}

/// Creates and activates execution `n` of `plan` for the CDR's EHR `ehr`.
async fn seed_one(
    store: &Store,
    (plan, hash): (&WorkPlan, &str),
    keys: (&LookupKeys, &Kek),
    (n, ehr): (usize, &str),
) -> Result<(), ArmError> {
    let key = subject::key_for(store.pool(), ehr, keys.0, keys.1).await?;
    let recording = Recording {
        data_category: "default",
        subject: Some(&key),
        service: None,
        keyring: None,
    };
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: AT.to_owned(),
    };
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let id = execution(n).map_err(|error| ArmError::Token(Box::new(error)))?;
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    executor::create(
        store.pool(),
        &Create {
            definition: plan,
            content_hash: hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &subject,
            ehr_id: Some(HierObjectId::new(ehr).map_err(|error| ArmError::Token(Box::new(error)))?),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &[],
            uid: id.into(),
            history_head: Uuid::new_v4().into(),
            act: act(),
        },
        recording,
    )
    .await?;
    // NOTE: no specification governs this: our own design; the plan reads no context, so activation asks no CDR.
    executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        id,
        None,
        plan,
        act(),
        recording,
    )
    .await?;
    Ok(())
}

/// Seeds `count` executions of `plan` on [`WORKERS`] tasks, spread over
/// the CDR's EHRs `ehrs`.
async fn seed(store: &Store, owner: &Store, count: usize, ehrs: &[String]) -> Result<(), ArmError> {
    let plan = Arc::new(plan()?);
    let hash = Arc::<str>::from(
        crate::definition::artefact(owner, &serde_json::to_string(&*plan)?)
            .await
            .map_err(|error| ArmError::Token(Box::new(error)))?,
    );
    let keys = Arc::new((
        LookupKeys::new(vec![LookupKey::new(LOOKUP.0, &LOOKUP.1)?])?,
        Kek::new(KEK.0, &KEK.1)?,
    ));
    let mut running = tokio::task::JoinSet::new();
    for n in 0..count {
        if u32::try_from(running.len()).is_ok_and(|n| n >= WORKERS)
            && let Some(done) = running.join_next().await
        {
            done.map_err(|error| ArmError::Token(Box::new(error)))??;
        }
        let (store, plan, hash, keys) = (
            store.clone(),
            Arc::clone(&plan),
            Arc::clone(&hash),
            Arc::clone(&keys),
        );
        let ehr = ehrs.get(n % ehrs.len().max(1)).cloned().unwrap_or_default();
        running.spawn(async move {
            seed_one(&store, (&plan, &hash), (&keys.0, &keys.1), (n, &ehr)).await
        });
    }
    while let Some(done) = running.join_next().await {
        done.map_err(|error| ArmError::Token(Box::new(error)))??;
    }
    sqlx::query("ANALYZE").execute(owner.pool()).await?;
    Ok(())
}

/// Writes the application's journal key and the three roles' certificates
/// into `dir`, and returns the key for the settings migration's lane.
fn journal(dir: &Path) -> Result<JournalKey, ArmError> {
    let boxed = |error: ferrohealth_openpgp_pq::error::Error| ArmError::Journal(Box::new(error));
    let key =
        Key::generate(&[journal_user_id(SigningRole::Application).as_str()]).map_err(boxed)?;
    let mut certificates = vec![key.certificate().clone()];
    for role in [SigningRole::Privacy, SigningRole::Signer] {
        certificates.push(
            Key::generate(&[journal_user_id(role).as_str()])
                .map_err(boxed)?
                .certificate()
                .clone(),
        );
    }
    std::fs::write(
        dir.join("journal-key.asc"),
        encode(&[key.signed().clone()], Encoding::Armored).map_err(boxed)?,
    )?;
    std::fs::write(
        dir.join("journal-certificates.asc"),
        ferrohealth_openpgp_pq::certificate::encode_all(&certificates, Encoding::Armored)
            .map_err(boxed)?,
    )?;
    JournalKey::from_key(&key).map_err(|error| ArmError::Journal(Box::new(error)))
}

/// The configuration of the arm's server, its token endpoint at
/// `authority`.
fn config(dir: &Path, port: u16, store_url: &str, authority: &str) -> String {
    let hex = |bytes: &[u8; 32]| hex::encode(bytes);
    let path = |name: &str| dir.join(name).display().to_string();
    format!(
        r#"profile = "development"

[server]
listen = "127.0.0.1:{port}"

[store]
url = "{store_url}"

[keys]
journal_file = {journal:?}
journal_certificates_file = {certificates:?}

[[keys.lookup]]
id = "{lookup_id}"
secret = "{lookup}"

[keys.kek]
id = "{kek_id}"
secret = "{kek}"

[credentials.service_cdr.oauth]
token_endpoint = "{authority}/token"
client_id = "{SERVICE}"
client_auth = "private_key_jwt"
private_key_file = {client_key:?}

[credentials.service_cdr.tls]
trust_roots_file = {cdr_ca:?}
client_identity_file = {client_identity:?}

[credentials.onward]
issuer = "{ISSUER}"
token_endpoint = "{authority}/token"
audiences = ["{AUDIENCE}"]

[credentials.onward.profile]
max_onward_lifetime = "10min"

[auth]
public_url = "http://127.0.0.1:{port}"

[auth.issuer.perf]
issuer = "{ISSUER}"
jwks_file = {jwks:?}

[audit]
spool_dir = {spool:?}

[audit.endpoint]
url = "https://127.0.0.1:9/fhir"
timeout = "1s"

[audit.endpoint.retry]
max_backoff = "1h"

[journal.sink]
kind = "file"
directory = {sink:?}
"#,
        journal = path("journal-key.asc"),
        certificates = path("journal-certificates.asc"),
        lookup_id = LOOKUP.0,
        lookup = hex(&LOOKUP.1),
        kek_id = KEK.0,
        kek = hex(&KEK.1),
        jwks = path("jwks.json"),
        sink = path("journal"),
        client_key = path("service-key.pem"),
        cdr_ca = path("cdr-ca.pem"),
        client_identity = path("cdr-client.pem"),
        spool = path("audit"),
    )
}

/// A token of `issuer` for a person who reads and moves the plan's
/// executions and tasks at the server on `port`, living `lifetime`.
fn token(issuer: &TestIssuer, port: u16, lifetime: Duration) -> Result<String, ArmError> {
    let exp = jiff::Timestamp::now()
        .as_second()
        .saturating_add(i64::try_from(lifetime.as_secs()).unwrap_or(i64::MAX));
    issuer
        .person_token(
            "perf-nurse",
            "perf-client",
            "user/execution-*.cruds user/task-*.cruds",
            ACR,
            &[&format!("http://127.0.0.1:{port}")],
            exp,
        )
        .map_err(|error| ArmError::Token(Box::new(error)))
}

/// The authorization server's token endpoint: a bound token of the
/// service identity for its client credentials grant, and a person's token
/// for the CDR for a token exchange (RFC 8693 section 2.2).
struct Authority {
    issuer: Arc<TestIssuer>,
    thumbprint: String,
}

async fn issue(
    axum::extract::State(authority): axum::extract::State<Arc<Authority>>,
    body: String,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let issued = if body.contains("token-exchange") {
        let exp = jiff::Timestamp::now().as_second().saturating_add(600);
        authority
            .issuer
            .person_token("perf-nurse", SERVICE, CEILING, ACR, &[AUDIENCE], exp)
    } else {
        authority.issuer.bound_token(
            SERVICE,
            "__ferroehr.outbox",
            &["ADMIN"],
            &authority.thumbprint,
        )
    };
    match issued {
        Ok(token) => axum::Json(serde_json::json!({
            "access_token": token, "token_type": "Bearer", "expires_in": 600,
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
        }))
        .into_response(),
        Err(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Serves the token endpoint over TLS under the CDR listener's server
/// certificate, which names `127.0.0.1`, so one root verifies both; returns
/// its origin.
async fn authority(
    dir: &Path,
    issuer: &Arc<TestIssuer>,
    listener: &TlsMaterial,
) -> Result<String, ArmError> {
    let boxed = |error: Box<dyn std::error::Error + Send + Sync>| ArmError::Token(error);
    std::fs::write(dir.join("authority.pem"), listener.server_certificate())?;
    std::fs::write(dir.join("authority-key.pem"), listener.server_key())?;
    let section: ferrohealth_server::section::TlsSection =
        serde_json::from_value(serde_json::json!({
            "certificate_file": dir.join("authority.pem"),
            "key_file": dir.join("authority-key.pem"),
        }))?;
    let tls = Arc::new(
        ferrohealth_server::tls::ReloadableTls::new(&section)
            .map_err(|error| boxed(Box::new(error)))?,
    );
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("https://127.0.0.1:{}", tcp.local_addr()?.port());
    let app = axum::Router::new()
        .route("/token", axum::routing::post(issue))
        .with_state(Arc::new(Authority {
            issuer: Arc::clone(issuer),
            thumbprint: listener.client_thumbprint().to_owned(),
        }));
    tokio::spawn(ferrohealth_server::serve::serve_tls(
        tcp,
        app,
        tls,
        ferrohealth_health::lifecycle::Lifecycle::default(),
        std::future::pending(),
        Duration::ZERO,
        Duration::from_secs(1),
    ));
    Ok(origin)
}

/// An access record sink that keeps nothing: the gate measures the server,
/// and the records of the settings it seeds are no part of that.
#[derive(Debug)]
struct Discard;

#[derive(Debug)]
struct Discarded;

#[async_trait::async_trait]
impl Reservation for Discarded {
    async fn store(self: Box<Self>, _record: AccessRecord) -> Result<(), SinkError> {
        Ok(())
    }
}

#[async_trait::async_trait]
impl AccessSink for Discard {
    async fn store(&self, _record: AccessRecord) -> Result<(), SinkError> {
        Ok(())
    }

    async fn reserve(&self) -> Result<Box<dyn Reservation>, SinkError> {
        Ok(Box::new(Discarded))
    }
}

/// Sets each runtime settings group of `values` by two administrators.
async fn settings(
    store: &Store,
    lane: Arc<Lane>,
    values: &[(Group, String)],
) -> Result<(), ArmError> {
    let refused = |what: String| ArmError::Token(what.into());
    let log = AccessLog::new(
        Arc::new(Discard),
        CategoryMap::declare(&[], &BTreeMap::new(), &BTreeMap::new())
            .map_err(|error| refused(error.to_string()))?,
    );
    let service = SettingsService::new(
        store.clone(),
        lane,
        "perf-admin",
        CdrDeclaration::new(Declaration::Declared),
        log,
    );
    let admin = |subject: &str| Person::new(subject, [Role::Administrator]);
    for (group, value) in values {
        let mut tx = store.pool().begin().await?;
        let version = ferrotask_store::settings::current_in(&mut tx, group.name())
            .await
            .map_err(|error| refused(format!("{error:?}")))?
            .map_or(0, |row| row.id);
        drop(tx);
        match service
            .propose(&admin("perf-admin-a"), *group, version, value)
            .await
            .map_err(|error| refused(format!("{error:?}")))?
        {
            Committed::Proposed { proposal } => {
                service
                    .approve(&admin("perf-admin-b"), proposal)
                    .await
                    .map_err(|error| refused(format!("{error:?}")))?;
            }
            Committed::Approved { .. } => {}
            other => return Err(refused(format!("{other:?}"))),
        }
    }
    Ok(())
}

/// Waits until `GET /health/readiness` on `port` answers 200.
fn ready(port: u16, bound: Duration) -> Result<(), ArmError> {
    let deadline = Instant::now() + bound;
    while Instant::now() < deadline {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            let mut answer = String::new();
            let asked = write!(
                stream,
                "GET /health/readiness HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )
            .and_then(|()| stream.read_to_string(&mut answer));
            if asked.is_ok() && answer.starts_with("HTTP/1.1 200") {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(ArmError::NotReady(bound))
}

/// Starts `binary serve` under the arm's configuration, its output to
/// `server.log`.
fn serve(binary: &Path, dir: &Path) -> Result<Child, ArmError> {
    let log = std::fs::File::create(dir.join("server.log"))?;
    Ok(Command::new(binary)
        .arg("--config")
        .arg(dir.join("ferrotask.toml"))
        .arg("serve")
        .env("FERROTASK__USAGE_REPORT__ENABLED", "false")
        .env_remove("RUST_LOG")
        .stdout(log.try_clone()?)
        .stderr(log)
        .stdin(Stdio::null())
        .spawn()?)
}

/// Starts the reference CDR, authenticated and over mutual TLS, with the
/// service identity granted its change feed, and the token endpoint; writes
/// the CDR's root, the client identity and the service identity's
/// assertion key into `dir`.
async fn identity(
    dir: &Path,
    issuer: &Arc<TestIssuer>,
) -> Result<(ferrotask_testkit::containers::Cdr, String, Vec<String>), ArmError> {
    let mut reference = cdr().await?;
    reference
        .grant_change_feed_to(ISSUER, SERVICE, SERVICE)
        .await?;
    let seeded = ferrotask_testkit::seed::Seeder::new(reference.base_url())
        .map_err(|error| ArmError::Token(Box::new(error)))?
        .seed(&ferrotask_testkit::seed::Plan {
            ehrs: EHRS,
            compositions_per_ehr: 0,
            concurrency: 8,
        })
        .await
        .map_err(|error| ArmError::Token(Box::new(error)))?;
    let ehrs = seeded
        .ehrs
        .iter()
        .map(|ehr| ehr.ehr_id.as_str().to_owned())
        .collect();
    let listener: TlsMaterial = reference
        .restart_authenticated_mutual_tls(issuer, "[authz.rbac]\nrole_issuers = [\"e2e\"]\n")
        .await?;
    std::fs::write(dir.join("cdr-ca.pem"), listener.ca())?;
    std::fs::write(
        dir.join("cdr-client.pem"),
        format!("{}{}", listener.client_certificate(), listener.client_key()),
    )?;
    std::fs::write(
        dir.join("service-key.pem"),
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
            .map_err(|error| ArmError::Token(Box::new(error)))?
            .serialize_pem(),
    )?;
    let authority = authority(dir, issuer, &listener).await?;
    Ok((reference, authority, ehrs))
}

/// Writes `values` into `arm.env` in `dir` at once, one `NAME=VALUE` a
/// line, so a reader that sees the file sees all of it.
fn publish(dir: &Path, values: &[(&str, String)]) -> Result<(), ArmError> {
    let text = values.iter().fold(String::new(), |text, (name, value)| {
        text + name + "=" + value + "\n"
    });
    std::fs::write(dir.join("arm.env.tmp"), text)?;
    std::fs::rename(dir.join("arm.env.tmp"), dir.join("arm.env"))?;
    Ok(())
}

/// Starts the arm's PostgreSQL, migrates it and makes the application's
/// login role; returns the database, the owner's and the application's
/// stores, and the application's URL, its root in `dir`.
async fn store(
    dir: &Path,
) -> Result<
    (
        ferrotask_testkit::containers::Postgres,
        Store,
        Store,
        String,
    ),
    ArmError,
> {
    let database = postgres().await?;
    std::fs::write(dir.join("ca.pem"), database.ca())?;
    let ca = dir.join("ca.pem").display().to_string();
    let owner_options = StoreOptions::from_url("store.owner_url", &SecretUrl::new(database.url()))?
        .with_root_certificate(database.ca().as_bytes().to_vec());
    migrate(&owner_options).await?;
    let owner = Store::connect(&owner_options, 2).await?;
    sqlx::raw_sql("CREATE ROLE task_app LOGIN PASSWORD 'task_app' IN ROLE ferrotask_application")
        .execute(owner.pool())
        .await?;
    let rest = database
        .url()
        .split_once('@')
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_default();
    let application_url = format!("postgres://task_app:task_app@{rest}&sslrootcert={ca}");
    let application_options =
        StoreOptions::from_url("store.url", &SecretUrl::new(application_url.clone()))?;
    let application = Store::connect(&application_options, WORKERS).await?;
    Ok((database, owner, application, application_url))
}

/// Prepares and serves one arm until a stop signal.
///
/// # Errors
///
/// Returns [`ArmError`] when a step of the preparation fails.
pub(crate) async fn run(options: &Options) -> Result<bool, ArmError> {
    let dir = std::path::absolute(&options.dir)?;
    std::fs::create_dir_all(dir.join("journal"))?;
    let (database, owner, application, application_url) = store(&dir).await?;
    let ca = dir.join("ca.pem").display().to_string();
    let signer: Arc<dyn JournalSigner> =
        Arc::new(journal(&dir)?.into_role(SigningRole::Application));
    let lane = Lane::new(
        owner.clone(),
        Sink::File(FileSink::new(dir.join("journal"))),
        Arc::clone(&signer),
    );
    ferrotask_server::settings::migrate::run(&owner, &lane).await?;
    let issuer = Arc::new(TestIssuer::new().map_err(|error| ArmError::Token(Box::new(error)))?);
    let (reference, authority, ehrs) = identity(&dir, &issuer).await?;
    settings(
        &application,
        Lane::new(
            application.clone(),
            Sink::File(FileSink::new(dir.join("journal"))),
            signer,
        ),
        &[
            (
                Group::Cdr,
                serde_json::json!({
                    "base_url": reference.base_url(),
                    "change_feed_reader": SERVICE,
                    "scope_ceiling": [CEILING],
                })
                .to_string(),
            ),
            (
                Group::Roles,
                r#"{"performers":[{"claim":"USER","terminology":"local","code":"nurse"}]}"#
                    .to_owned(),
            ),
        ],
    )
    .await?;
    seed(&application, &owner, options.executions, &ehrs).await?;
    drop(application);
    let version: i64 =
        sqlx::query_scalar("SELECT row_version FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution(0).map_err(|error| ArmError::Token(Box::new(error)))?)
            .fetch_one(owner.pool())
            .await?;
    drop(owner);
    for (file, bytes) in issuer.files() {
        if file.ends_with("jwks.json") {
            std::fs::write(dir.join("jwks.json"), bytes)?;
        }
    }
    std::fs::write(
        dir.join("ferrotask.toml"),
        config(&dir, options.port, &application_url, &authority),
    )?;
    let mut server = serve(&options.binary, &dir)?;
    if let Err(error) = ready(options.port, Duration::from_secs(60)) {
        server.kill()?;
        return Err(error);
    }
    publish(
        &dir,
        &[
            ("PID", server.id().to_string()),
            ("URL", format!("http://127.0.0.1:{}", options.port)),
            (
                "DATABASE_URL",
                format!("{}&sslrootcert={ca}", database.url()),
            ),
            (
                "TOKEN",
                token(&issuer, options.port, Duration::from_hours(4))?,
            ),
            ("VERSION", version.to_string()),
        ],
    )?;
    println!("perf-arm: ready on port {}", options.port);
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    server.kill()?;
    server.wait()?;
    drop((authority, reference, database));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{config, execution};

    #[test]
    fn the_plans_counter_names_the_seeded_execution() {
        assert_eq!(
            "0196f1f4-8c3a-4d2e-9b1a-000000000042",
            execution(42).unwrap().to_string()
        );
    }

    #[test]
    fn the_server_reads_the_arms_configuration() {
        let text = config(
            std::path::Path::new("/arm"),
            18080,
            "postgres://task_app:task_app@localhost:5432/ferrotask?sslmode=verify-full",
            "https://127.0.0.1:9443",
        );
        ferrotask_server::config::Config::from_sources(Some(&text), &BTreeMap::new()).unwrap();
    }
}
