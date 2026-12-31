// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings against PostgreSQL 19 (or 18): the seed, each step with its
//! journal entry, the rights, the reload on every replica, the schema
//! migration and the health document. Each case says it skipped and returns
//! at once without `FERROTASK_E2E=1`.

use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_operator_api::settings::rights::{Class, Role};
use ferrotask_operator_api::settings::{Group, SCHEMA_VERSION};
use ferrotask_server::config::keys::JournalKey;
use ferrotask_server::indicator::{SETTINGS, SNAPSHOTS, SettingsIndicator};
use ferrotask_server::journal::Lane;
use ferrotask_server::retention;
use ferrotask_server::settings::migrate::{Migration, apply, plan, run, run_to};
use ferrotask_server::settings::rights::Person;
use ferrotask_server::settings::service::{Committed, Refusal, SettingsService};
use ferrotask_server::settings::snapshot::{SettingsCache, Unavailable};
use ferrotask_store::chain::{self, Link};
use ferrotask_store::history;
use ferrotask_store::journal::replay::Keyring;
use ferrotask_store::journal::{JournalSigner, SigningRole};
use ferrotask_store::settings::MIGRATE;
use ferrotask_store::settings::current_in;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::containers::{
    CDR_SELECTION, CdrKind, E2E_GATE, E2E_GATE_VALUE, HarnessError, Postgres, e2e_enabled,
    postgres, selected_cdr,
};
use ferrotask_testkit::standby::StandbyPair;
use sqlx::AssertSqlSafe;
use tempfile::TempDir;

use crate::support::{Journal, file, free_address, get, job, serve_logged, terminate};

pub(crate) fn admitted(case: &str) -> bool {
    let admitted = e2e_enabled();
    if !admitted {
        eprintln!("skipped {case}: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers");
    }
    admitted
}

/// Returns whether `case`, which needs the CDR `kind`, runs against the
/// CDR `FERROTASK_E2E_CDR` selects, saying on standard error why not.
pub(crate) fn runs_against(kind: CdrKind, case: &str) -> bool {
    let selected = selected_cdr().unwrap();
    let runs = selected == kind;
    if !runs {
        eprintln!(
            "skipped {case}: it runs against {}, and {CDR_SELECTION} selects {}",
            kind.name(),
            selected.name()
        );
    }
    runs
}

/// Returns what the harness answered `case`, or `None` after saying on
/// standard error that the CDR it started does not offer what the case
/// asked of it: a feature of the reference CDR, which EHRbase lacks by
/// design and no expected-failure marker covers.
///
/// # Panics
///
/// Panics on any other harness error, which fails the case.
pub(crate) fn offered<T>(case: &str, answer: Result<T, HarnessError>) -> Option<T> {
    match answer {
        Ok(value) => Some(value),
        Err(HarnessError::NotOffered { cdr, what }) => {
            eprintln!("skipped {case}: the {cdr} CDR does not offer {what}");
            None
        }
        Err(error) => panic!("{case}: {error}"),
    }
}

/// Runs `body`, the case `case`, against the selected CDR. On EHRbase the
/// case meets the deviations from ITS-REST 1.1.0 or the RM that the
/// upstream reports `issues` record, so there it must fail: its failure is
/// reported as expected, and a pass fails the case with "now passes,
/// remove the marker". Against the reference CDR it runs as any case does.
pub(crate) async fn deviates_on_ehrbase<F>(issues: &[u32], case: &str, body: F)
where
    F: Future<Output = ()>,
{
    let reports = issues
        .iter()
        .map(|issue| format!("#{issue}"))
        .collect::<Vec<_>>()
        .join(", ");
    let ran = CatchUnwind(Box::pin(body)).await;
    match (selected_cdr().unwrap(), ran) {
        (CdrKind::Reference, Ok(())) => {}
        (CdrKind::Reference, Err(failed)) => std::panic::resume_unwind(failed),
        (CdrKind::Ehrbase, Err(_failed)) => eprintln!(
            "expected failure of {case} against EHRbase: the deviation upstream reports {reports} record"
        ),
        (CdrKind::Ehrbase, Ok(())) => panic!(
            "{case} now passes against EHRbase: remove the expected-failure marker of {reports} and check whether those reports are fixed"
        ),
    }
}

/// A future that answers the panic of the one it wraps as an `Err`.
struct CatchUnwind<F>(std::pin::Pin<Box<F>>);

impl<F: Future> Future for CatchUnwind<F> {
    type Output = std::thread::Result<F::Output>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let inner = self.get_mut().0.as_mut();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.poll(cx))) {
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Ok(std::task::Poll::Ready(output)) => std::task::Poll::Ready(Ok(output)),
            Err(failed) => std::task::Poll::Ready(Err(failed)),
        }
    }
}

/// The journal key every case signs with, made once per test binary.
pub(crate) fn key() -> &'static Key {
    static KEY: OnceLock<Key> = OnceLock::new();
    KEY.get_or_init(|| {
        Key::generate(&["FerroTASK application journal key <journal@ferrotask.invalid>"]).unwrap()
    })
}

/// The journal certificates of a case whose sink holds entries under [`key`]
/// alone: the other two roles' keys sign nothing in it.
pub(crate) fn certificates() -> Arc<Keyring> {
    let other = |role| {
        Key::generate(&[ferrotask_server::config::keys::journal_user_id(role).as_str()])
            .unwrap()
            .certificate()
            .clone()
    };
    Arc::new(Keyring::new(
        key().certificate().clone(),
        other(SigningRole::Privacy),
        other(SigningRole::Signer),
    ))
}

pub(crate) fn journal() -> Arc<JournalKey> {
    Arc::new(JournalKey::from_key(key()).unwrap())
}

/// The store's database: one PostgreSQL, or a primary with a streaming
/// standby behind one address.
pub(crate) enum Database {
    /// One PostgreSQL.
    Single(Box<Postgres>),
    /// A primary with a standby the case may promote.
    Pair(Box<StandbyPair>),
}

impl Database {
    /// The superuser's URL, the server verified.
    pub(crate) fn url(&self) -> String {
        match self {
            Self::Single(postgres) => postgres.url(),
            Self::Pair(pair) => pair.url(),
        }
    }

    /// The authority the server's certificate chains to.
    pub(crate) fn ca(&self) -> &str {
        match self {
            Self::Single(postgres) => postgres.ca(),
            Self::Pair(pair) => pair.ca(),
        }
    }
}

pub(crate) struct Stores {
    pub(crate) postgres: Database,
    pub(crate) owner: Store,
    pub(crate) application: Store,
    pub(crate) sink: TempDir,
}

impl Stores {
    /// The journal lane of a process connected as `store`, publishing to
    /// the case's sink.
    pub(crate) fn lane(&self, store: &Store) -> Arc<Lane> {
        self.lane_signing(store, journal())
    }

    fn lane_signing(&self, store: &Store, signer: Arc<dyn JournalSigner>) -> Arc<Lane> {
        Lane::new(
            store.clone(),
            Sink::File(FileSink::new(self.sink.path())),
            signer,
        )
    }
}

pub(crate) async fn stores() -> Stores {
    stores_on(Database::Single(Box::new(postgres().await.unwrap()))).await
}

/// The migrated store on `postgres`, with the application's login role.
pub(crate) async fn stores_on(postgres: Database) -> Stores {
    let owner_options = StoreOptions::from_url("store.owner_url", &SecretUrl::new(postgres.url()))
        .unwrap()
        .with_root_certificate(postgres.ca().as_bytes().to_vec());
    migrate(&owner_options).await.unwrap();
    let owner = Store::connect(&owner_options, 2).await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(
        "CREATE ROLE task_app LOGIN PASSWORD 'task_app' IN ROLE ferrotask_application".to_owned(),
    ))
    .execute(owner.pool())
    .await
    .unwrap();
    let (_, rest) = postgres
        .url()
        .split_once('@')
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    let application_options = StoreOptions::from_url(
        "store.url",
        &SecretUrl::new(format!("postgres://task_app:task_app@{rest}")),
    )
    .unwrap()
    .with_root_certificate(postgres.ca().as_bytes().to_vec());
    let application = Store::connect(&application_options, 4).await.unwrap();
    Stores {
        postgres,
        owner,
        application,
        sink: tempfile::tempdir().unwrap(),
    }
}

/// The stores with every settings group seeded by the migration run.
pub(crate) async fn seeded() -> Stores {
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    stores
}

pub(crate) fn service(stores: &Stores, declared: bool) -> SettingsService {
    recording(stores, declared, crate::access::memory().0)
}

/// The settings service over `stores`, recording each step in `log`.
fn recording(
    stores: &Stores,
    declared: bool,
    log: ferrotask_server::audit::AccessLog,
) -> SettingsService {
    SettingsService::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        "ferrotask-admin",
        CdrDeclaration::new(if declared {
            Declaration::Declared
        } else {
            Declaration::Undeclared
        }),
        log,
    )
}

pub(crate) async fn version(store: &Store, group: Group) -> i64 {
    let mut tx = store.pool().begin().await.unwrap();
    current_in(&mut tx, group.name()).await.unwrap().unwrap().id
}

async fn count(store: &Store, table: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(store.pool())
        .await
        .unwrap()
}

async fn count_where(store: &Store, table: &str, condition: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {table} WHERE {condition}"
    )))
    .fetch_one(store.pool())
    .await
    .unwrap()
}

pub(crate) fn admin(subject: &str) -> Person {
    Person::new(subject, [Role::Administrator])
}

/// Returns the body of `path` once it contains `needle`, or the last one
/// after 10 s.
async fn eventually(address: std::net::SocketAddr, path: &str, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let body = get(address, path);
        if body.contains(needle) || Instant::now() > deadline {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

mod approvers;
mod replicas;
mod retention_run;
mod schema;
mod steps;
