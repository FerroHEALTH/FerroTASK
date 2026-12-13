// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `erasure reconcile`, `erasure confirm` and `erasure dismiss` as the
//! privacy role against the store: with no CDR set the reconciliation
//! raises nothing, a dismissal erases nothing, a confirm queues the erasure,
//! and each decision is journalled, published before the job exits and
//! recorded in the key's history.

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_server::reconcile::{CONFIRMED_EVENT, DISMISSED_EVENT};
use ferrotask_store::reconcile::{self, Status, UNWRAP_EVENT};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, e2e_enabled, postgres};
use sqlx::AssertSqlSafe;
use uuid::Uuid;

use crate::support::{Journal, file, job};

const EHR: &str = "4c3b2a19-0807-4f6e-9d5c-4b3a2f1e0d9c";
const OTHER_EHR: &str = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

/// The journal records in the sink directory.
fn published(journal: &Journal) -> Vec<String> {
    let mut lines = Vec::new();
    for segment in std::fs::read_dir(journal.sink()).unwrap() {
        let text = std::fs::read_to_string(segment.unwrap().path()).unwrap();
        lines.extend(
            text.lines()
                .filter(|line| line.contains("\"kind\":\"journal\""))
                .map(str::to_owned),
        );
    }
    lines
}

async fn count(owner: &Store, statement: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(statement.to_owned()))
        .fetch_one(owner.pool())
        .await
        .unwrap()
}

/// A migrated store with the application and privacy roles and a config
/// naming them, the journal, the key-encryption key and the privacy CDR
/// client.
struct Fixture {
    _postgres: ferrotask_testkit::containers::Postgres,
    _files: Vec<tempfile::NamedTempFile>,
    config: tempfile::NamedTempFile,
    journal: Journal,
    spool: crate::access::Spool,
    owner: Store,
    app: Store,
    privacy: Store,
}

async fn fixture() -> Fixture {
    let postgres = postgres().await.unwrap();
    let ca = file(postgres.ca());
    let root = ca.path().display();
    let owner_url = format!("{}&sslrootcert={root}", postgres.url());
    let rest = postgres.url().split_once('@').unwrap().1.to_owned();
    let application = format!("postgres://task_app:task_app@{rest}&sslrootcert={root}");
    let privacy = format!("postgres://task_privacy:task_privacy@{rest}&sslrootcert={root}");
    let journal = Journal::new();
    let spool = crate::access::Spool::new();
    let generated = rcgen::generate_simple_self_signed(vec!["cdr.example".to_owned()]).unwrap();
    let ml_dsa = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65).unwrap();
    let assertion_key = file(&ml_dsa.serialize_pem());
    let cdr_roots = file(&generated.cert.pem());
    let config = file(&format!(
        "profile = \"development\"\n\
         [store]\nurl = \"{application}\"\nowner_url = \"{owner_url}\"\nprivacy_url = \"{privacy}\"\n\
         [keys]\n{}[[keys.lookup]]\nid = \"lookup-a\"\nsecret = \"{}\"\n\
         [keys.kek]\nid = \"kek-1\"\nsecret = \"{}\"\n\
         [credentials.privacy_cdr.oauth]\ntoken_endpoint = \"https://auth.example/token\"\n\
         client_id = \"ferrotask-privacy\"\nclient_auth = \"private_key_jwt\"\nprivate_key_file = \"{}\"\n\
         [credentials.privacy_cdr.tls]\ntrust_roots_file = \"{}\"\n{}{}",
        journal.key_line(),
        "6c".repeat(32),
        "4b".repeat(32),
        assertion_key.path().display(),
        cdr_roots.path().display(),
        spool.table(),
        journal.sink_table()
    ));
    let output = job(config.path(), &["migrate"]);
    assert!(output.status.success(), "{output:?}");
    let owner = Store::connect(
        &StoreOptions::from_url("store.owner_url", &SecretUrl::new(owner_url)).unwrap(),
        1,
    )
    .await
    .unwrap();
    sqlx::raw_sql(AssertSqlSafe(
        "CREATE ROLE task_app LOGIN PASSWORD 'task_app' IN ROLE ferrotask_application; \
         CREATE ROLE task_privacy LOGIN PASSWORD 'task_privacy' IN ROLE ferrotask_privacy"
            .to_owned(),
    ))
    .execute(owner.pool())
    .await
    .unwrap();
    let app = Store::connect(
        &StoreOptions::from_url("store.url", &SecretUrl::new(application)).unwrap(),
        1,
    )
    .await
    .unwrap();
    let privacy_store = Store::connect(
        &StoreOptions::from_url("store.privacy_url", &SecretUrl::new(privacy)).unwrap(),
        1,
    )
    .await
    .unwrap();
    Fixture {
        _postgres: postgres,
        _files: vec![ca, assertion_key, cdr_roots],
        config,
        journal,
        spool,
        owner,
        app,
        privacy: privacy_store,
    }
}

/// The keys the application role makes for both EHRs.
async fn keys(app: &Store) -> Vec<Uuid> {
    let mut keys = Vec::new();
    for ehr in [EHR, OTHER_EHR] {
        keys.push(
            subject::key_for(app.pool(), ehr, &lookup(), &kek())
                .await
                .unwrap()
                .key_id(),
        );
    }
    keys
}

/// Runs `erasure <verb> <candidate> <flag> <value> --by privacy-officer`.
fn decide(fixture: &Fixture, verb: &str, candidate: i64, flag: &str, value: &str) -> bool {
    job(
        fixture.config.path(),
        &[
            "erasure",
            verb,
            &candidate.to_string(),
            flag,
            value,
            "--by",
            "privacy-officer",
        ],
    )
    .status
    .success()
}

#[tokio::test]
async fn with_no_cdr_set_the_reconciliation_unwraps_and_raises_nothing() {
    if !e2e_enabled() {
        eprintln!(
            "skipped with_no_cdr_set_the_reconciliation_unwraps_and_raises_nothing: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers"
        );
        return;
    }
    let fixture = fixture().await;
    keys(&fixture.app).await;
    let output = job(fixture.config.path(), &["erasure", "reconcile"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("no CDR is set"),
        "{output:?}"
    );
    assert_eq!(
        count(&fixture.owner, "SELECT count(*) FROM erasure_candidate").await,
        0
    );
    assert_eq!(
        count(
            &fixture.owner,
            &format!("SELECT count(*) FROM history WHERE event_kind = '{UNWRAP_EVENT}'")
        )
        .await,
        0
    );
}

#[tokio::test]
async fn each_decision_is_journalled_recorded_and_made_once() {
    if !e2e_enabled() {
        eprintln!(
            "skipped each_decision_is_journalled_recorded_and_made_once: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers"
        );
        return;
    }
    let fixture = fixture().await;
    let keys = keys(&fixture.app).await;
    let pool = fixture.privacy.pool();
    let dismissed = reconcile::record(pool, keys[0], &Status::Unknown)
        .await
        .unwrap()
        .unwrap();
    let reference = "0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f";
    let confirmed = reconcile::record(
        pool,
        keys[1],
        &Status::Deleted {
            deleted_at: None,
            audit_reference: Some(reference.to_owned()),
        },
    )
    .await
    .unwrap()
    .unwrap();
    let before = published(&fixture.journal).len();

    assert!(decide(
        &fixture,
        "dismiss",
        dismissed,
        "--reason",
        "the CDR was being migrated"
    ));
    assert_eq!(
        count(&fixture.owner, "SELECT count(*) FROM erasure_request").await,
        0,
        "a dismissal erases nothing"
    );
    assert!(decide(
        &fixture,
        "confirm",
        confirmed,
        "--cdr-reference",
        reference
    ));
    assert_eq!(
        count(
            &fixture.owner,
            &format!(
                "SELECT count(*) FROM erasure_request WHERE key_id = '{}' AND origin = 'confirmed_candidate'",
                keys[1]
            ),
        )
        .await,
        1,
        "a confirm queues the erasure"
    );
    let after = published(&fixture.journal);
    assert_eq!(before + 2, after.len(), "both decisions reached the sink");
    assert_eq!(
        2,
        fixture.spool.waiting(),
        "each decision wrote its access record"
    );
    assert!(
        after
            .iter()
            .all(|line| !line.contains(EHR) && !line.contains(OTHER_EHR))
    );
    for (key_id, event) in [(keys[0], DISMISSED_EVENT), (keys[1], CONFIRMED_EVENT)] {
        assert_eq!(
            count(
                &fixture.owner,
                &format!(
                    "SELECT count(*) FROM history WHERE instance_id = '{key_id}' AND event_kind = '{event}'"
                ),
            )
            .await,
            1
        );
    }
    assert!(
        !decide(&fixture, "dismiss", dismissed, "--reason", "twice"),
        "a candidate is decided once"
    );
}
