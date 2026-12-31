// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The suite's harness: the gate, the started and migrated PostgreSQL, a
//! login role per group role, the refusal codes, and a composite
//! `OpenPGP` signature to store.

use std::fmt::Write as _;
use std::future::Future;
use std::sync::{Arc, OnceLock};

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_openpgp_pq::mode::Mode;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::journal::{JournalSigner, SigningRole};
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, Postgres, e2e_enabled, postgres};
use pgp::types::Password;
use sqlx::AssertSqlSafe;
use sqlx::postgres::PgQueryResult;

/// Returns whether the case may run, saying on standard error why not.
pub(crate) fn admitted(case: &str) -> bool {
    let admitted = e2e_enabled();
    if !admitted {
        eprintln!("skipped {case}: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers");
    }
    admitted
}

/// The options of `url`, verified under the container's authority.
pub(crate) fn options(postgres: &Postgres, url: &str) -> StoreOptions {
    StoreOptions::from_url("store.url", &SecretUrl::new(url))
        .unwrap()
        .with_root_certificate(postgres.ca().as_bytes().to_vec())
}

/// The superuser's options, the schema owner the migrations run as.
pub(crate) fn owner(postgres: &Postgres) -> StoreOptions {
    options(postgres, &postgres.url())
}

/// A started PostgreSQL with the migrations applied, and the owner's pool.
pub(crate) async fn migrated() -> (Postgres, Store) {
    let postgres = postgres().await.unwrap();
    migrate(&owner(&postgres)).await.unwrap();
    let store = Store::connect(&owner(&postgres), 2).await.unwrap();
    (postgres, store)
}

/// Creates a login role that is a member of `group`, and returns a pool
/// connected as it.
pub(crate) async fn login_as(postgres: &Postgres, owner: &Store, group: &str) -> Store {
    let login = format!("{group}_login");
    run(
        owner,
        format!("CREATE ROLE {login} LOGIN PASSWORD '{login}' IN ROLE {group}"),
    )
    .await
    .unwrap();
    let url = postgres.url();
    let (_, rest) = url.split_once('@').unwrap();
    let url = format!("postgres://{login}:{login}@{rest}");
    Store::connect(&options(postgres, &url), 2).await.unwrap()
}

/// A started PostgreSQL with the migrations applied, the owner's pool, and
/// a pool connected as a login of the application group.
pub(crate) async fn application_store() -> (Postgres, Store, Store) {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    (postgres, owner, store)
}

/// Returns a second pool, another replica, connected as the login role
/// [`login_as`] made for `group`.
pub(crate) async fn reconnect(postgres: &Postgres, group: &str) -> Store {
    let login = format!("{group}_login");
    let url = postgres.url();
    let (_, rest) = url.split_once('@').unwrap();
    let url = format!("postgres://{login}:{login}@{rest}");
    Store::connect(&options(postgres, &url), 2).await.unwrap()
}

/// Runs `statement`, a test's own SQL, as `store`.
pub(crate) async fn run(
    store: &Store,
    statement: impl Into<String>,
) -> Result<PgQueryResult, sqlx::Error> {
    sqlx::raw_sql(AssertSqlSafe(statement.into()))
        .execute(store.pool())
        .await
}

/// The SQLSTATE of a refused statement.
pub(crate) fn sqlstate(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .unwrap()
        .into_owned()
}

/// The constraint a refused statement names.
pub(crate) fn constraint(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(|error| error.constraint())
        .unwrap()
        .to_owned()
}

/// The `client_id` of the service identity the tests' engine steps act
/// under.
pub(crate) const SERVICE: &str = "ferrotask-service";

/// What the signed records' tests sign.
pub(crate) const SIGNED: &[u8] = b"an anchor over one segment";

/// An RFC 9980 ML-DSA-65+Ed25519 signature over [`SIGNED`], as the store
/// holds it.
#[derive(Debug)]
pub(crate) struct Signed {
    /// The signing key's certificate.
    pub(crate) certificate: Certificate,
    /// The key's v6 fingerprint.
    pub(crate) fingerprint: Vec<u8>,
    /// The binary signature packet.
    pub(crate) packet: Vec<u8>,
}

impl Signed {
    fn new() -> Self {
        let key = Key::generate(&["FerroTASK anchor key <anchor@ferrotask.invalid>"]).unwrap();
        let signature = key
            .unlock(&Password::empty())
            .unwrap()
            .sign(SIGNED, Mode::Binary)
            .unwrap();
        Self {
            certificate: key.certificate().clone(),
            fingerprint: key.fingerprint().as_bytes().to_vec(),
            packet: encode(&[signature], Encoding::Binary).unwrap(),
        }
    }

    /// The SQL literal of the fingerprint.
    pub(crate) fn key_id(&self) -> String {
        bytea(&self.fingerprint)
    }

    /// The SQL literal of the signature packet.
    pub(crate) fn signature(&self) -> String {
        bytea(&self.packet)
    }
}

/// The signature every case stores, made once per test binary.
pub(crate) fn signed() -> &'static Signed {
    static SIGNED_ONCE: OnceLock<Signed> = OnceLock::new();
    SIGNED_ONCE.get_or_init(Signed::new)
}

/// A second key's signature, whose fingerprint is not the first's.
pub(crate) fn signed_by_another_key() -> &'static Signed {
    static SIGNED_ONCE: OnceLock<Signed> = OnceLock::new();
    SIGNED_ONCE.get_or_init(Signed::new)
}

/// The SQL literal of `bytes`.
pub(crate) fn bytea(bytes: &[u8]) -> String {
    let mut literal = String::from("decode('");
    for byte in bytes {
        write!(literal, "{byte:02x}").unwrap();
    }
    literal.push_str("', 'hex')");
    literal
}

/// The application journal key every case signs with.
pub(crate) struct Signer {
    key: Key,
    /// The key's certificate, which verifies its signatures.
    pub(crate) certificate: Certificate,
}

impl JournalSigner for Signer {
    fn role(&self) -> SigningRole {
        SigningRole::Application
    }

    fn fingerprint(&self) -> [u8; 32] {
        self.key.fingerprint().as_bytes().try_into().unwrap()
    }

    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        let signature = self
            .key
            .unlock(&Password::empty())?
            .sign(entry, Mode::Binary)?;
        Ok(encode(&[signature], Encoding::Binary)?)
    }
}

/// Returns the application journal key, made once per run.
pub(crate) fn signer() -> Arc<Signer> {
    static SIGNER: OnceLock<Arc<Signer>> = OnceLock::new();
    Arc::clone(SIGNER.get_or_init(|| {
        let key =
            Key::generate(&["FerroTASK application journal <journal@ferrotask.invalid>"]).unwrap();
        let certificate = key.certificate().clone();
        Arc::new(Signer { key, certificate })
    }))
}

/// Commits `value` as the approved setting of `group`, with its journal
/// entry, as `owner`.
pub(crate) async fn approve_setting(owner: &Store, group: &str, value: &str) {
    let value = serde_json::value::RawValue::from_string(value.to_owned()).unwrap();
    let entry = serde_json::value::RawValue::from_string(format!(
        r#"{{"type":"setting","step":"approved","group":"{group}"}}"#
    ))
    .unwrap();
    let mut tx = owner.pool().begin().await.unwrap();
    ferrotask_store::settings::insert(
        &mut tx,
        ferrotask_store::settings::NewRow {
            group,
            schema_version: 1,
            value: &value,
            state: ferrotask_store::settings::State::Approved,
            replaces: None,
            proposal: None,
            proposer: "administrator",
            approver: Some("privacy-officer"),
            refuser: None,
        },
        &entry,
        signer().as_ref(),
        ferrotask_store::journal::SinkView {
            highest: None,
            writable: true,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The templates a fake CDR serves, by template id.
#[derive(Debug, Default)]
pub(crate) struct Served(pub(crate) std::collections::BTreeMap<String, Vec<u8>>);

impl ferrotask_store::upload::ServedTemplates for Served {
    fn served(
        &self,
        template_id: &str,
        _format: ferrotask_store::upload::TemplateFormat,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, Box<dyn std::error::Error + Send + Sync>>> + Send
    {
        std::future::ready(Ok(self.0.get(template_id).cloned()))
    }
}

/// The content hash an artefact whose canonical bytes are `{}` is stored
/// under: their SHA-256, as an upload computes it.
pub(crate) const EMPTY_OBJECT: [u8; 32] = [
    0x44, 0x13, 0x6f, 0xa3, 0x55, 0xb3, 0x67, 0x8a, 0x11, 0x46, 0xad, 0x16, 0xf7, 0xe8, 0x64, 0x9e,
    0x94, 0xfb, 0x4f, 0xc2, 0x1f, 0xe7, 0x7e, 0x83, 0x10, 0xc0, 0x60, 0xf6, 0x1c, 0xaa, 0xff, 0x8a,
];

/// The content hash of the canonical bytes `{~}`, which a replacement test
/// stores as another concept's newer version and the operator reads store
/// as a plan.
pub(crate) const FLUID_BALANCE: [u8; 32] = [
    0xc9, 0xa3, 0x00, 0x0d, 0x75, 0xcb, 0xfd, 0x25, 0x80, 0x6e, 0xf2, 0xfa, 0xaf, 0x22, 0xc9, 0xe8,
    0x74, 0xe2, 0xe3, 0x62, 0x5c, 0x67, 0xd4, 0xb4, 0x24, 0xe3, 0xb3, 0xa9, 0x61, 0x6d, 0x7b, 0xf6,
];

/// The key of an EHR invented for the call, held in `store`.
pub(crate) async fn subject_key(store: &Store) -> ferrotask_store::seal::SubjectKey {
    key_of(store, &uuid::Uuid::now_v7().to_string()).await
}

/// The key of the EHR `ehr`, made in `store` on first use as the application
/// makes it, under the suite's key-encryption key.
pub(crate) async fn key_of(store: &Store, ehr: &str) -> ferrotask_store::seal::SubjectKey {
    use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
    let lookup =
        LookupKeys::new(vec![LookupKey::new("lookup-suite", &[0x6c; 32]).unwrap()]).unwrap();
    ferrotask_store::subject::key_for(
        store.pool(),
        ehr,
        &lookup,
        &Kek::new("kek-suite", &[0x4b; 32]).unwrap(),
    )
    .await
    .unwrap()
}
