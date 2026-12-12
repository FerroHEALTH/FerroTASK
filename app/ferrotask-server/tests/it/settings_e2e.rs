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
use ferrotask_server::config::keys::JournalKey;
use ferrotask_server::indicator::{SETTINGS, SNAPSHOTS, SettingsIndicator};
use ferrotask_server::journal::Lane;
use ferrotask_server::retention;
use ferrotask_server::settings::migrate::{Migration, apply, plan, run, run_to};
use ferrotask_server::settings::rights::{Class, Person, Role};
use ferrotask_server::settings::service::{Committed, Refusal, SettingsService};
use ferrotask_server::settings::snapshot::{SettingsCache, Unavailable};
use ferrotask_server::settings::{Group, SCHEMA_VERSION};
use ferrotask_store::chain::{self, Link};
use ferrotask_store::history;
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

#[tokio::test]
async fn migrate_seeds_every_group_once_under_one_journal_entry() {
    if !admitted("migrate_seeds_every_group_once_under_one_journal_entry") {
        return;
    }
    let stores = stores().await;
    let report = run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    assert_eq!(Group::ALL.to_vec(), report.seeded, "every group seeded");
    assert_eq!(
        11,
        count(&stores.owner, "setting").await,
        "one row per group"
    );
    assert_eq!(
        1,
        count(&stores.owner, "journal_outbox").await,
        "one journalled change"
    );
    let published = report
        .published
        .expect("migrate publishes before it returns");
    assert_eq!(
        vec![1],
        published.published.appended,
        "the seed entry is in the sink"
    );
    assert_eq!(
        0,
        count_where(&stores.owner, "journal_outbox", "published_at IS NULL").await,
        "no unpublished row"
    );
    let again = run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    assert!(
        again.seeded.is_empty() && again.migrated.is_empty(),
        "a rerun does nothing"
    );
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let snapshot = cache.current().unwrap();
    assert_eq!(
        Group::ALL.len(),
        snapshot.defaults().len(),
        "every group at its default"
    );
    let (role, proposer): (String, String) = sqlx::query_as(
        "SELECT o.signing_role, s.proposer FROM setting s JOIN journal_outbox o ON o.entry_hash = s.journal_entry LIMIT 1",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        ("application", MIGRATE),
        (role.as_str(), proposer.as_str()),
        "signed under the application key"
    );
}

#[tokio::test]
async fn an_operational_change_is_effective_at_once_and_a_stale_version_refused() {
    if !admitted("an_operational_change_is_effective_at_once_and_a_stale_version_refused") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let committed = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":4,"per_api_client":4}"#,
        )
        .await
        .unwrap();
    let Committed::Approved { version: new } = committed else {
        panic!("at once, not {committed:?}");
    };
    assert_eq!(
        new,
        version(&stores.application, Group::Limits).await,
        "the current row"
    );
    let stale = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":2,"per_api_client":2}"#,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(stale, Refusal::Stale { current, .. } if current == new),
        "412: {stale:?}"
    );
    let invalid = service
        .propose(
            &admin("a1"),
            Group::Limits,
            new,
            r#"{"per_cds_client":0,"per_api_client":0}"#,
        )
        .await
        .unwrap_err();
    let Refusal::Invalid(invalid) = invalid else {
        panic!("422, not {invalid:?}");
    };
    assert_eq!(2, invalid.errors.len(), "every failing field");
    assert_eq!(
        2,
        count(&stores.owner, "journal_outbox").await,
        "nothing stored for a refusal"
    );
}

#[tokio::test]
async fn a_security_change_waits_for_a_second_administrator() {
    if !admitted("a_security_change_waits_for_a_second_administrator") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Cdr).await;
    let value = r#"{"base_url":"https://cdr.example/openehr/v1"}"#;
    let clinician = Person::new("c1", [Role::ClinicalApprover]);
    assert!(
        matches!(
            service.propose(&clinician, Group::Cdr, seeded, value).await,
            Err(Refusal::Forbidden(Class::Security))
        ),
        "a clinician does not propose a security change"
    );
    let Committed::Proposed { proposal } = service
        .propose(&admin("a1"), Group::Cdr, seeded, value)
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    assert_eq!(
        seeded,
        version(&stores.application, Group::Cdr).await,
        "not yet effective"
    );
    assert!(
        matches!(
            service.approve(&admin("a1"), proposal).await,
            Err(Refusal::Forbidden(_))
        ),
        "never the proposer"
    );
    assert!(
        matches!(
            service.approve(&clinician, proposal).await,
            Err(Refusal::Forbidden(_))
        ),
        "not a clinician"
    );
    assert!(
        matches!(
            service.withdraw(&admin("a2"), proposal).await,
            Err(Refusal::Forbidden(_))
        ),
        "only the proposer withdraws"
    );
    let Committed::Approved { version: new } =
        service.approve(&admin("a2"), proposal).await.unwrap()
    else {
        panic!("approved");
    };
    assert_eq!(
        new,
        version(&stores.application, Group::Cdr).await,
        "effective on approval"
    );
    assert!(
        matches!(
            service.approve(&admin("a3"), proposal).await,
            Err(Refusal::NoProposal)
        ),
        "decided once"
    );
}

#[tokio::test]
async fn a_proposal_is_withdrawn_by_its_proposer_or_refused() {
    if !admitted("a_proposal_is_withdrawn_by_its_proposer_or_refused") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let new = version(&stores.application, Group::Cdr).await;
    let Committed::Proposed { proposal: second } = service
        .propose(
            &admin("a1"),
            Group::Cdr,
            new,
            r#"{"base_url":"https://cdr2.example/openehr/v1"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a second proposal");
    };
    assert_eq!(
        Committed::Withdrawn,
        service.withdraw(&admin("a1"), second).await.unwrap(),
        "withdrawn"
    );
    let Committed::Proposed { proposal: third } = service
        .propose(
            &admin("a1"),
            Group::Cdr,
            new,
            r#"{"base_url":"https://cdr3.example/openehr/v1"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a third proposal");
    };
    assert_eq!(
        Committed::Refused,
        service.refuse(&admin("a2"), third).await.unwrap(),
        "refused"
    );
    assert_eq!(
        new,
        version(&stores.application, Group::Cdr).await,
        "neither took effect"
    );
}

#[tokio::test]
async fn a_refusal_names_its_refuser_in_the_row_and_the_signed_entry() {
    if !admitted("a_refusal_names_its_refuser_in_the_row_and_the_signed_entry") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Cdr).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Cdr,
            seeded,
            r#"{"base_url":"https://cdr2.example/openehr/v1"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    service.refuse(&admin("a2"), proposal).await.unwrap();
    let (proposer, approver, refuser, entry): (String, Option<String>, Option<String>, Vec<u8>) =
        sqlx::query_as(
            "SELECT s.proposer, s.approver, s.refuser, o.entry FROM setting s \
             JOIN journal_outbox o ON o.seq = s.journal_seq WHERE s.state = 'refused'",
        )
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        ("a1", None, Some("a2")),
        (proposer.as_str(), approver.as_deref(), refuser.as_deref()),
        "the row names the refuser"
    );
    let frame = String::from_utf8(entry).unwrap();
    assert!(
        frame.contains(r#""refuser":"a2""#),
        "the signed entry names the refuser"
    );
}

#[tokio::test]
async fn concurrent_proposals_on_one_version_take_one_and_refuse_the_rest() {
    if !admitted("concurrent_proposals_on_one_version_take_one_and_refuse_the_rest") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let racers: Vec<_> = (1..=6)
        .map(|n| {
            let service = service.clone();
            tokio::spawn(async move {
                service
                    .propose(
                        &admin("a1"),
                        Group::Limits,
                        seeded,
                        &format!(r#"{{"per_cds_client":{n},"per_api_client":4}}"#),
                    )
                    .await
            })
        })
        .collect();
    let mut approved = Vec::new();
    let mut stale = 0;
    for racer in racers {
        match racer.await.unwrap() {
            Ok(Committed::Approved { version }) => approved.push(version),
            Err(Refusal::Stale { current, .. }) => {
                assert!(current > seeded, "names the winner's version");
                stale += 1;
            }
            other => panic!("approved or stale, not {other:?}"),
        }
    }
    assert_eq!(1, approved.len(), "one write takes the version");
    assert_eq!(5, stale, "every other is stale");
    let seqs: Vec<i64> = sqlx::query_scalar("SELECT seq FROM journal_outbox ORDER BY seq")
        .fetch_all(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        vec![1, 2],
        seqs,
        "one entry each for the seed and the winner"
    );
}

#[tokio::test]
async fn a_changed_cluster_identity_refuses_the_change_and_enters_safe_mode() {
    if !admitted("a_changed_cluster_identity_refuses_the_change_and_enters_safe_mode") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE journal_head SET cluster_system_identifier = cluster_system_identifier + 1",
    )
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let refused = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":4,"per_api_client":4}"#,
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::SafeMode), "{refused:?}");
    assert_eq!(
        1,
        count(&stores.owner, "safe_mode").await,
        "safe mode entered"
    );
    assert_eq!(11, count(&stores.owner, "setting").await, "no settings row");
    let again = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":4,"per_api_client":4}"#,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(again, Refusal::SafeMode),
        "still refused: {again:?}"
    );
    assert_eq!(1, count(&stores.owner, "safe_mode").await, "entered once");
}

#[tokio::test]
async fn privacy_and_unattended_clinical_take_their_own_approvers() {
    if !admitted("privacy_and_unattended_clinical_take_their_own_approvers") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, true);
    let privacy = Person::new("o1", [Role::PrivacyOfficer]);
    let clinician = Person::new("c1", [Role::ClinicalApprover]);
    let seeded = version(&stores.application, Group::DecisionRecord).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::DecisionRecord,
            seeded,
            r#"{"value_snapshots":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    assert!(
        matches!(
            service.approve(&admin("a2"), proposal).await,
            Err(Refusal::Forbidden(Class::Privacy))
        ),
        "not an administrator"
    );
    assert!(
        matches!(
            service.approve(&privacy, proposal).await,
            Ok(Committed::Approved { .. })
        ),
        "the privacy officer"
    );
    let seeded = version(&stores.application, Group::Automation).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Automation,
            seeded,
            r#"{"unattended_clinical":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    assert!(
        matches!(
            service.approve(&admin("a2"), proposal).await,
            Err(Refusal::Forbidden(Class::UnattendedOn))
        ),
        "an administrator alone never turns A2b on"
    );
    let Committed::Approved { version: on } = service.approve(&clinician, proposal).await.unwrap()
    else {
        panic!("a clinical approver");
    };
    let off = service
        .propose(
            &clinician,
            Group::Automation,
            on,
            r#"{"unattended_clinical":false}"#,
        )
        .await
        .unwrap();
    assert!(
        matches!(off, Committed::Approved { .. }),
        "turning A2b off takes one person, at once: {off:?}"
    );
}

/// A journal key that never signs.
struct Failing;

impl JournalSigner for Failing {
    fn role(&self) -> SigningRole {
        SigningRole::Application
    }

    fn fingerprint(&self) -> [u8; 32] {
        [0; 32]
    }

    fn sign(&self, _entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        Err("the key is unavailable".into())
    }
}

#[tokio::test]
async fn a_failed_outbox_write_refuses_the_change() {
    if !admitted("a_failed_outbox_write_refuses_the_change") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let failing = SettingsService::new(
        stores.application.clone(),
        stores.lane_signing(&stores.application, Arc::new(Failing)),
        "ferrotask-admin",
        CdrDeclaration::new(Declaration::Undeclared),
        crate::access::memory().0,
    );
    let seeded = version(&stores.application, Group::Journal).await;
    let refused = failing
        .propose(
            &admin("a1"),
            Group::Journal,
            seeded,
            r#"{"publish_interval_seconds":5}"#,
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Store(_)), "{refused:?}");
    assert_eq!(11, count(&stores.owner, "setting").await, "no row");
    assert_eq!(1, count(&stores.owner, "journal_outbox").await, "no entry");
    assert_eq!(
        seeded,
        version(&stores.application, Group::Journal).await,
        "the value stands"
    );
}

/// Waits until `cache` holds a snapshot at `version` or later, on the
/// cache's own signal, bounded so a missed notification fails the case.
async fn reaches(cache: &SettingsCache, version: i64) {
    tokio::time::timeout(Duration::from_secs(30), cache.reached(version))
        .await
        .unwrap_or_else(|_elapsed| panic!("the replica reads version {version}"));
}

#[tokio::test]
async fn two_replicas_follow_one_change_and_an_acting_transaction_reads_the_row() {
    if !admitted("two_replicas_follow_one_change_and_an_acting_transaction_reads_the_row") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, true);
    let replicas = [
        SettingsCache::new(stores.application.clone()),
        SettingsCache::new(stores.application.clone()),
    ];
    let followers: Vec<_> = replicas
        .iter()
        .map(|cache| {
            let cache = Arc::clone(cache);
            tokio::spawn(cache.follow(Duration::from_secs(3600)))
        })
        .collect();
    for cache in &replicas {
        tokio::time::timeout(Duration::from_secs(30), cache.listening())
            .await
            .expect("the replica listens before the change commits");
    }
    let seeded = version(&stores.application, Group::Automation).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Automation,
            seeded,
            r#"{"unattended_clinical":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    let Committed::Approved { version: on } = service
        .approve(&Person::new("c1", [Role::ClinicalApprover]), proposal)
        .await
        .unwrap()
    else {
        panic!("approved");
    };
    for cache in &replicas {
        reaches(cache, on).await;
        assert!(
            cache
                .current()
                .unwrap()
                .groups()
                .automation
                .unattended_clinical,
            "A2b on in every replica"
        );
    }
    let Committed::Approved { version: off } = service
        .propose(
            &admin("a1"),
            Group::Automation,
            on,
            r#"{"unattended_clinical":false}"#,
        )
        .await
        .unwrap()
    else {
        panic!("off at once");
    };
    let mut acting = stores.application.pool().begin().await.unwrap();
    let row = current_in(&mut acting, "automation")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        off, row.id,
        "the acting transaction reads the committed row, not a snapshot"
    );
    assert!(row.value.contains("false"), "so the next A2b action stops");
    for cache in &replicas {
        reaches(cache, off).await;
        assert!(
            !cache
                .current()
                .unwrap()
                .groups()
                .automation
                .unattended_clinical,
            "A2b off in every replica"
        );
    }
    for follower in followers {
        follower.abort();
    }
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

#[expect(
    clippy::unnecessary_wraps,
    reason = "a migration step has the signature Migration names"
)]
fn unchanged(value: &str) -> Result<String, &'static str> {
    Ok(value.to_owned())
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "a migration step has the signature Migration names"
)]
fn limits_v2(value: &str) -> Result<String, &'static str> {
    Ok(value.replace("per_cds_client", "per_cds_client_v2"))
}

#[tokio::test]
async fn an_unknown_schema_version_is_refused_and_named_in_the_health_document() {
    if !admitted("an_unknown_schema_version_is_refused_and_named_in_the_health_document") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let partial = [Migration {
        group: Group::Limits,
        from: SCHEMA_VERSION,
        to: SCHEMA_VERSION + 1,
        step: limits_v2,
    }];
    let refused = run_to(
        &stores.owner,
        &stores.lane(&stores.owner),
        &partial,
        SCHEMA_VERSION + 1,
    )
    .await;
    assert!(
        matches!(
            &refused,
            Err(ferrotask_server::settings::migrate::MigrateError::NoPath { .. })
        ),
        "a group with no path stops the run: {refused:?}"
    );
    assert_eq!(
        1,
        count(&stores.owner, "journal_outbox").await,
        "before anything is written"
    );
    let fixture: Vec<Migration> = Group::ALL
        .into_iter()
        .map(|group| Migration {
            group,
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION + 1,
            step: if group == Group::Limits {
                limits_v2
            } else {
                unchanged
            },
        })
        .collect();
    let report = run_to(
        &stores.owner,
        &stores.lane(&stores.owner),
        &fixture,
        SCHEMA_VERSION + 1,
    )
    .await
    .unwrap();
    assert_eq!(
        Group::ALL.len(),
        report.migrated.len(),
        "every group migrated"
    );
    assert_eq!(
        1 + 11,
        count(&stores.owner, "journal_outbox").await,
        "one entry per group"
    );
    let migrated: (i32, String) = sqlx::query_as(
        "SELECT schema_version, value::text FROM setting WHERE setting_group = 'limits' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(SCHEMA_VERSION + 1, migrated.0, "limits at the new version");
    assert!(
        migrated.1.contains("per_cds_client_v2"),
        "by the fixture step"
    );
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    assert!(
        matches!(cache.current(), Err(Unavailable::UnknownSchema { version, .. }) if version == SCHEMA_VERSION + 1),
        "this build refuses version 2"
    );
    let indicator = SettingsIndicator::new(Arc::clone(&cache));
    let outcome = ferrohealth_health::registry::HealthIndicator::check(&indicator).await;
    assert_eq!(
        ferrohealth_health::document::State::Down,
        outcome.state(),
        "not ready"
    );
    assert!(
        outcome.detail().unwrap().contains("schema version 2"),
        "{:?}",
        outcome.detail()
    );
}

#[tokio::test]
async fn a_row_approved_after_the_plan_is_migrated_and_never_overwritten() {
    if !admitted("a_row_approved_after_the_plan_is_migrated_and_never_overwritten") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let fixture: Vec<Migration> = Group::ALL
        .into_iter()
        .map(|group| Migration {
            group,
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION + 1,
            step: if group == Group::Limits {
                limits_v2
            } else {
                unchanged
            },
        })
        .collect();
    let planned = plan(&stores.owner, &fixture, SCHEMA_VERSION + 1)
        .await
        .unwrap();
    assert_eq!(
        Group::ALL.len(),
        planned.groups().len(),
        "every group is behind"
    );
    let seeded = version(&stores.application, Group::Limits).await;
    let Committed::Approved { version: between } = service(&stores, false)
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":3,"per_api_client":3}"#,
        )
        .await
        .unwrap()
    else {
        panic!("at once");
    };
    let migrated = apply(&stores.owner, &stores.lane(&stores.owner), &planned)
        .await
        .unwrap();
    assert_eq!(
        Group::ALL.len(),
        migrated.len(),
        "every group migrated once"
    );
    let (replaces, value): (i64, String) = sqlx::query_as(
        "SELECT replaces, value::text FROM setting WHERE setting_group = 'limits' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        between, replaces,
        "the migration replaces the row approved in between"
    );
    assert!(
        value.contains(r#""per_cds_client_v2": 3"#),
        "migrated from that row's value: {value}"
    );
    let rerun = apply(&stores.owner, &stores.lane(&stores.owner), &planned)
        .await
        .unwrap();
    assert!(
        rerun.is_empty(),
        "a second run of the plan migrates nothing"
    );
    assert_eq!(
        1 + 1 + 11,
        count(&stores.owner, "journal_outbox").await,
        "the seed, the change and one migration per group"
    );
}

#[tokio::test]
async fn the_served_binary_reports_the_settings_and_the_snapshot_opt_in() {
    if !admitted("the_served_binary_reports_the_settings_and_the_snapshot_opt_in") {
        return;
    }
    let stores = stores().await;
    let ca = file(stores.postgres.ca());
    let root = ca.path().display();
    let owner = format!("{}&sslrootcert={root}", stores.postgres.url());
    let (_, rest) = stores
        .postgres
        .url()
        .split_once('@')
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    let application = format!("postgres://task_app:task_app@{rest}&sslrootcert={root}");
    let journal = Journal::of(key());
    let address = free_address();
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"{application}\"\nowner_url = \"{owner}\"\n\
         [keys]\n{}{}",
        journal.key_line(),
        journal.sink_table()
    ));
    let output = job(config.path(), &["migrate"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("the retention settings are seeded at their defaults"),
        "{stdout}"
    );
    let log = tempfile::NamedTempFile::new().unwrap();
    let server = serve_logged(config.path(), address, log.path());
    // NOTE: FerroTASK #277, docs/architecture.md section 25.11: a replica reads the
    // settings within one tick of starting.
    let info = eventually(address, "/health/info", "\"settings_version\"").await;
    assert!(info.contains("\"settings_version\""), "{info}");
    assert!(
        info.contains("\"settings_at_default\"") && info.contains("\"retention\""),
        "{info}"
    );
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::DecisionRecord).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::DecisionRecord,
            seeded,
            r#"{"value_snapshots":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    service
        .approve(&Person::new("o1", [Role::PrivacyOfficer]), proposal)
        .await
        .unwrap();
    let readiness = eventually(address, "/health/readiness", "degraded").await;
    assert!(
        readiness.contains(SNAPSHOTS) && readiness.contains("degraded"),
        "{readiness}"
    );
    assert!(readiness.contains(SETTINGS), "{readiness}");
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "{status:?}");
}

/// The SQL literal of `bytes`.
fn bytea(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut literal = String::from("decode('");
    for byte in bytes {
        write!(literal, "{byte:02x}").unwrap();
    }
    literal.push_str("', 'hex')");
    literal
}

/// Writes four rows of one chain, the first three recorded 400 days ago,
/// and an anchor over the first two, as the owner; returns the instance id.
async fn aged_chain(owner: &Store) -> String {
    const ID: [u8; 16] = [0xd2; 16];
    let instance = "d2d2d2d2-d2d2-d2d2-d2d2-d2d2d2d2d2d2";
    let now: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM date_trunc('microseconds', clock_timestamp())) * 1000000)::bigint",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    let mut prev: Option<[u8; 32]> = None;
    for (seq, age) in [400_i64, 400, 400, 1].into_iter().enumerate() {
        let seq = i64::try_from(seq).unwrap() + chain::ORIGIN;
        let recorded = now - age * 86_400_000_000;
        let hash = chain::hash(&Link {
            hash_algorithm: "sha-256",
            instance_id: ID,
            seq,
            prev_hash: prev,
            event_kind: "task_event",
            recorded_at_micros: recorded,
            artefact_kind: "tp",
            data_category: "default",
            key_id: None,
            seal_algorithm: None,
            body: b"{}",
        })
        .unwrap();
        let prev_literal = prev.map_or_else(|| "NULL".to_owned(), |prev| bytea(&prev));
        sqlx::raw_sql(AssertSqlSafe(format!(
            "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
             data_category, body, prev_hash, chain_hash, hash_algorithm) \
             VALUES ('{instance}', {seq}, 'task_event', \
             'epoch'::timestamptz + {recorded} * interval '1 microsecond', 'tp', 'default', \
             '\\x7b7d', {prev_literal}, {}, 'sha-256')",
            bytea(&hash)
        )))
        .execute(owner.pool())
        .await
        .unwrap();
        if seq == 2 {
            let signature = key()
                .unlock(&pgp::types::Password::empty())
                .unwrap()
                .sign(
                    &b"an anchor"[..],
                    ferrohealth_openpgp_pq::mode::Mode::Binary,
                )
                .unwrap();
            let packet = encode(&[signature], Encoding::Binary).unwrap();
            sqlx::raw_sql(AssertSqlSafe(format!(
                "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, \
                 signature, signature_algorithm, hash_algorithm) \
                 VALUES ('{instance}', 1, 2, {}, {}, {}, 'openpgp-v6-id30', 'sha-256')",
                bytea(&hash),
                bytea(key().fingerprint().as_bytes()),
                bytea(&packet)
            )))
            .execute(owner.pool())
            .await
            .unwrap();
        }
        prev = Some(hash);
    }
    instance.to_owned()
}

#[tokio::test]
async fn retention_run_reads_its_periods_from_the_setting_at_each_run() {
    if !admitted("retention_run_reads_its_periods_from_the_setting_at_each_run") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(
        "CREATE ROLE task_retention LOGIN PASSWORD 'task_retention' IN ROLE ferrotask_retention"
            .to_owned(),
    ))
    .execute(stores.owner.pool())
    .await
    .unwrap();
    let rest = stores.postgres.url().split_once('@').unwrap().1.to_owned();
    let retention_store = Store::connect(
        &StoreOptions::from_url(
            "store.retention_url",
            &SecretUrl::new(format!("postgres://task_retention:task_retention@{rest}")),
        )
        .unwrap()
        .with_root_certificate(stores.postgres.ca().as_bytes().to_vec()),
        1,
    )
    .await
    .unwrap();
    let instance = aged_chain(&stores.owner).await;

    // The seeded three years keep every row.
    let first = retention::run(&retention_store).await.unwrap();
    assert_eq!((0, 1095), (first.deleted, first.default_days));

    // A one-year period, approved by the privacy officer, applies to the
    // next run of the same process.
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Retention).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Retention,
            seeded,
            r#"{"default_days":365,"floor_days":365,"floor_assessment":"DPIA-2026-14"}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    service
        .approve(&Person::new("o1", [Role::PrivacyOfficer]), proposal)
        .await
        .unwrap();
    let second = retention::run(&retention_store).await.unwrap();
    assert_eq!((2, 365), (second.deleted, second.default_days));
    let instance = instance.parse().unwrap();
    let head = history::verify(stores.owner.pool(), instance)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(4, head.seq, "the chain verifies from its anchor");
}

#[tokio::test]
async fn each_settings_step_taken_or_refused_writes_one_access_record() {
    if !admitted("each_settings_step_taken_or_refused_writes_one_access_record") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let (log, sink) = crate::access::memory();
    let service = recording(&stores, false, log);
    let seeded = version(&stores.application, Group::Cdr).await;
    let propose = |host: &'static str| {
        let service = &service;
        async move {
            let Committed::Proposed { proposal } = service
                .propose(
                    &admin("a1"),
                    Group::Cdr,
                    seeded,
                    &format!(r#"{{"base_url":"https://{host}.example/openehr/v1"}}"#),
                )
                .await
                .unwrap()
            else {
                panic!("a security change is proposed first");
            };
            proposal
        }
    };
    let mut proposals = vec![propose("cdr2").await];
    service.withdraw(&admin("a1"), proposals[0]).await.unwrap();
    proposals.push(propose("cdr3").await);
    service.refuse(&admin("a2"), proposals[1]).await.unwrap();
    proposals.push(propose("cdr4").await);
    let forbidden = service.approve(&admin("a1"), proposals[2]).await;
    assert!(
        matches!(forbidden, Err(Refusal::Forbidden(_))),
        "the proposer never approves: {forbidden:?}"
    );
    service.approve(&admin("a2"), proposals[2]).await.unwrap();
    let records = sink.records();
    let steps: Vec<String> = records
        .iter()
        .map(|record| {
            format!(
                "{} {} {:?} {}",
                record.request.operation,
                record.accessor.subject,
                record.outcome,
                record.request.resource.as_deref().unwrap_or_default()
            )
        })
        .collect();
    let [first, second, third] = [0, 1, 2].map(|at| proposals[at]);
    assert_eq!(
        vec![
            format!("settings_propose a1 Success settings/cdr/proposal/{first}"),
            format!("settings_withdraw a1 Success settings/cdr/proposal/{first}"),
            format!("settings_propose a1 Success settings/cdr/proposal/{second}"),
            format!("settings_refuse a2 Success settings/cdr/proposal/{second}"),
            format!("settings_propose a1 Success settings/cdr/proposal/{third}"),
            format!("settings_approve a1 MinorFailure settings/cdr/proposal/{third}"),
            format!("settings_approve a2 Success settings/cdr/proposal/{third}"),
        ],
        steps,
        "each step, taken or refused, names the person, the group and the step"
    );
    for record in &records {
        assert!(
            record
                .accessor
                .roles
                .iter()
                .any(|role| role.code == "administrator"),
            "the record names the role the step was taken under"
        );
        let text = crate::access::written(record);
        assert!(!text.contains(".example"), "no setting value is recorded");
    }
}

#[tokio::test]
async fn a_settings_step_whose_record_has_no_place_is_refused_before_it_commits() {
    if !admitted("a_settings_step_whose_record_has_no_place_is_refused_before_it_commits") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let current = version(&stores.application, Group::Journal).await;
    let unrecorded = recording(&stores, false, crate::access::full())
        .propose(
            &admin("a1"),
            Group::Journal,
            current,
            r#"{"publish_interval_seconds":5}"#,
        )
        .await;
    assert!(
        matches!(unrecorded, Err(Refusal::Unrecorded(_))),
        "{unrecorded:?}"
    );
    assert_eq!(
        current,
        version(&stores.application, Group::Journal).await,
        "a step whose record has no place is refused before it commits"
    );
}
