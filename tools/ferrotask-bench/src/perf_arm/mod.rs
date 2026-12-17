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
//! `--binary` on `--port`. It then writes the values file of
//! `ferrohealth-perf gate` at `--values`: the server's process id and URL,
//! the database URL the tool counts transactions on, the plan's per-arm
//! values, and the command that stops the arm. It stops the server and the
//! containers on `SIGTERM` or `SIGINT`.
//!
//! Each execution holds one task a nurse performs, the role the token's
//! `USER` claim maps to. The executions are named alike in every arm, and
//! the arm writes each one's task, in that order, to `tasks.jsonl` in the
//! directory its `ARM_DIR` value names, so the plan's `task` variable
//! moves the same task in both arms.
//!
//! The arm also serves the CDS Service: the notes module deployed for
//! `patient-view` as `notes`, one CDS client whose key it writes to
//! `cds-client.pem` in `ARM_DIR` for the plan's client assertion and whose
//! key set its token endpoint serves, and that client's user mapped to a
//! CDR subject. Each seeded EHR holds one note, so a hook call runs the
//! trust check, the mapping, the exchange, the EHR lookup and the module's
//! stored query, and its card fires. The server's change lane reads those
//! notes from the feed once it serves, so the arm waits for the database
//! to settle under `--settle-below` transactions a second, the plan's idle
//! limit, before it publishes its values, and writes what ran meanwhile
//! to `settle-statements.tsv` in `--diagnostics`. On a stop the arm writes the statements the run
//! made and the server's warnings to `--diagnostics`, which the gate's report
//! upload carries. No specification governs the gate: our own design.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_operator_api::settings::Group;
use ferrotask_server::journal::Lane;
use ferrotask_store::executor;
use ferrotask_store::journal::{JournalSigner, SigningRole};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::subject;
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::containers::postgres;
use ferrotask_testkit::issuer::{AUDIENCE, ISSUER, TestIssuer};
use ferrotask_testkit::module::SIGNER;
use ferrotask_testkit::seed::SUBJECT_NAMESPACE;

mod audit;
mod authority;
mod diagnostics;
mod hooks;
mod identity;
mod seed;
mod settle;

/// The service identity's client id and the change feed reader it is
/// granted.
const SERVICE: &str = "ferrotask";

/// The scopes the onward exchange asks for, the `cdr` setting's ceiling: the
/// compositions and the stored queries a hook's module reads.
const CEILING: [&str; 2] = ["user/composition-*.r", "user/aql-*.s"];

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

/// One arm of the gate.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// The `ferrotask` binary the arm serves.
    #[arg(long)]
    binary: PathBuf,
    /// The arm's work directory: its keys, configuration and logs.
    #[arg(long)]
    dir: PathBuf,
    /// The values file `ferrohealth-perf gate` reads the arm from
    /// (`FERROHEALTH_PERF_VALUES`).
    #[arg(long)]
    values: PathBuf,
    /// The loopback port the server listens on.
    #[arg(long)]
    port: u16,
    /// The active executions seeded: the reference load.
    #[arg(long, default_value_t = 50_000)]
    executions: usize,
    /// Where the arm writes its statements and the server's warnings on a
    /// stop; nowhere when unset.
    #[arg(long)]
    diagnostics: Option<PathBuf>,
    /// The transactions a second the database must settle under before
    /// the arm publishes its values: the plan's
    /// `idle.max_transactions_per_second`.
    #[arg(long)]
    settle_below: f64,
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
    /// The statement counter could not be loaded.
    #[error("the statement counter was not loaded")]
    Statements(#[from] ferrotask_testkit::statements::GateError),
    /// The CDS Service could not be prepared.
    #[error("the CDS Service was not prepared")]
    Hooks(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The token key could not be made or used.
    #[error("the token key was not made")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A file of the arm could not be written.
    #[error("a file of the arm was not written")]
    Io(#[from] std::io::Error),
    /// A value did not read.
    #[error("a value did not read")]
    Json(#[from] serde_json::Error),
    /// The settings the server runs with could not be read.
    #[error("the server's settings were not read")]
    SettingsUnread(#[from] ferrotask_server::settings::snapshot::Unavailable),
    /// The server did not settle under the idle limit.
    #[error(
        "the database ran {rate} transactions a second, over {limit}; see settle-statements.tsv"
    )]
    NotSettled {
        /// The rate of the last window.
        rate: f64,
        /// The limit it had to settle under.
        limit: f64,
    },
    /// The server did not answer ready.
    #[error("the server did not answer ready within {0:?}; see server.log")]
    NotReady(Duration),
    /// The seeding left other than one available task per execution.
    #[error("{available} available tasks for {seeded} seeded executions")]
    Tasks {
        /// The executions seeded.
        seeded: usize,
        /// The available tasks found.
        available: usize,
    },
}

/// The configuration of the arm's server, its token endpoint at
/// `authority` and its audit record repository at `repository`.
fn config(dir: &Path, port: u16, store_url: &str, (authority, repository): (&str, &str)) -> String {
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

[[keys.artefact_trust]]
namespace = "{SIGNER}"
file = {artefact_trust:?}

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
cleartext = true

[audit.endpoint]
url = "{repository}/fhir"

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
        artefact_trust = path("artefact-trust.json"),
        jwks = path("jwks.json"),
        sink = path("journal"),
        client_key = path("service-key.pem"),
        cdr_ca = path("cdr-ca.pem"),
        client_identity = path("cdr-client.pem"),
        spool = path("audit"),
    )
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
/// `server.log`, with the arm's root as the platform's roots, which the CDS
/// client's key set is fetched under.
fn serve(binary: &Path, dir: &Path) -> Result<Child, ArmError> {
    let log = std::fs::File::create(dir.join("server.log"))?;
    Ok(Command::new(binary)
        .arg("--config")
        .arg(dir.join("ferrotask.toml"))
        .arg("serve")
        .env("FERROTASK__USAGE_REPORT__ENABLED", "false")
        .env("SSL_CERT_FILE", dir.join("cdr-ca.pem"))
        .env_remove("RUST_LOG")
        .stdout(log.try_clone()?)
        .stderr(log)
        .stdin(Stdio::null())
        .spawn()?)
}

/// Writes `values` to the values file `path` at once, one `KEY=VALUE` a
/// line, so the gate never reads half of it (`ferrohealth-perf gate`, the
/// values file).
fn publish(path: &Path, values: &[(&str, String)]) -> Result<(), ArmError> {
    let text = values.iter().fold(String::new(), |text, (name, value)| {
        text + name + "=" + value + "\n"
    });
    let written = path.with_extension("tmp");
    std::fs::write(&written, text)?;
    std::fs::rename(written, path)?;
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
    // NOTE: no specification governs this: our own design; the role's password
    // is made per run, so no credential is a literal in the tree.
    let password = uuid::Uuid::now_v7().simple().to_string();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE ROLE task_app LOGIN PASSWORD '{password}' IN ROLE ferrotask_application"
    )))
    .execute(owner.pool())
    .await?;
    let url = database.url();
    let (_, rest) = url
        .split_once('@')
        .ok_or_else(|| ArmError::Token("the database URL names no host".into()))?;
    let application_url = format!("postgres://task_app:{password}@{rest}&sslrootcert={ca}");
    let application_options =
        StoreOptions::from_url("store.url", &SecretUrl::new(application_url.clone()))?;
    let application = Store::connect(&application_options, WORKERS).await?;
    Ok((database, owner, application, application_url))
}

/// The runtime settings the arm sets: the `cdr` group naming the CDR at
/// `base_url`, the CDS client whose key set the token endpoint at
/// `authority` serves, the locale and the performer roles.
fn runtime(base_url: &str, authority: &str) -> Result<Vec<(Group, String)>, ArmError> {
    Ok(vec![
        (
            Group::Cdr,
            format!(
                r#"{{"base_url":{},"change_feed_reader":"{SERVICE}","subject_namespace":"{SUBJECT_NAMESPACE}","scope_ceiling":{}}}"#,
                serde_json::to_string(base_url)?,
                serde_json::to_string(&CEILING)?
            ),
        ),
        (
            Group::CdsClients,
            format!(
                r#"[{{"iss":"{}","jwks_uri":"{authority}/jwks"}}]"#,
                hooks::CLIENT
            ),
        ),
        (
            Group::Locale,
            r#"{"default_language":"en","time_zone":"Europe/Amsterdam","territory":"NL"}"#
                .to_owned(),
        ),
        (
            Group::Roles,
            r#"{"performers":[{"claim":"USER","terminology":"local","code":"nurse"}]}"#.to_owned(),
        ),
    ])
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
        Arc::new(identity::journal(&dir)?.into_role(SigningRole::Application));
    let lane = Lane::new(
        owner.clone(),
        Sink::File(FileSink::new(dir.join("journal"))),
        Arc::clone(&signer),
    );
    ferrotask_server::settings::migrate::run(&owner, &lane).await?;
    let issuer = Arc::new(TestIssuer::new().map_err(|error| ArmError::Token(Box::new(error)))?);
    let application_lane = Lane::new(
        application.clone(),
        Sink::File(FileSink::new(dir.join("journal"))),
        signer,
    );
    let (mut reference, ehrs) = identity::reference().await?;
    hooks::deploy(
        &dir,
        (&application, &owner, &application_lane),
        reference.base_url(),
    )
    .await?;
    hooks::map(&application, &application_lane).await?;
    let authority = identity::secure(&dir, &issuer, &mut reference, hooks::client(&dir)?).await?;
    seed::settings(
        &application,
        Arc::clone(&application_lane),
        &runtime(reference.base_url(), &authority)?,
    )
    .await?;
    seed::seed(&application, &owner, options.executions, &ehrs).await?;
    drop((application_lane, application));
    let tasks = dir.join("tasks.jsonl");
    seed::tasks(&owner, options.executions, &tasks).await?;
    for (file, bytes) in issuer.files() {
        if file.ends_with("jwks.json") {
            std::fs::write(dir.join("jwks.json"), bytes)?;
        }
    }
    std::fs::write(
        dir.join("ferrotask.toml"),
        config(
            &dir,
            options.port,
            &application_url,
            (&authority, &audit::repository().await?),
        ),
    )?;
    let mut server = serve(&options.binary, &dir)?;
    if let Err(error) = ready(options.port, Duration::from_secs(60)) {
        server.kill()?;
        return Err(error);
    }
    if let Err(error) =
        settle::quiet(&owner, options.settle_below, options.diagnostics.as_deref()).await
    {
        server.kill()?;
        return Err(error);
    }
    publish(
        &options.values,
        &[
            ("PID", server.id().to_string()),
            ("URL", format!("http://127.0.0.1:{}", options.port)),
            (
                "DATABASE_URL",
                format!("{}&sslrootcert={ca}", database.url()),
            ),
            (
                "VAR",
                format!(
                    "TOKEN={}",
                    identity::token(&issuer, options.port, Duration::from_hours(4))?
                ),
            ),
            ("VAR", format!("ARM_DIR={}", dir.display())),
            ("STOP", format!("kill -TERM {}", std::process::id())),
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
    if let Some(out) = &options.diagnostics {
        diagnostics::write(&owner, &dir, out).await?;
    }
    drop((owner, authority, reference, database));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::config;

    #[test]
    fn the_server_reads_the_arms_configuration() {
        let text = config(
            std::path::Path::new("/arm"),
            18080,
            "postgres://task_app@localhost:5432/ferrotask?sslmode=verify-full",
            ("https://127.0.0.1:9443", "http://127.0.0.1:9444"),
        );
        ferrotask_server::config::Config::from_sources(Some(&text), &BTreeMap::new()).unwrap();
    }

    #[test]
    fn every_runtime_setting_the_arm_sets_validates() {
        let context = ferrotask_server::settings::validate::Context {
            administrator_claim: "perf-admin",
            cdr_declaration: ferrotask_server::declaration::Declaration::Declared,
        };
        for (group, value) in
            super::runtime("https://127.0.0.1:9443/ehr", "https://127.0.0.1:9444").unwrap()
        {
            if let Err(invalid) =
                ferrotask_server::settings::validate::parse(group, &value, &context)
            {
                panic!("{group:?} {value}: {invalid:?}");
            }
        }
    }
}
