// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The container harness behind the `FERROTASK_E2E` gate.
//!
//! A container-backed test asks [`e2e_enabled`] first and returns without
//! touching the container runtime when the gate is unset, so the ordinary
//! suite stays offline. Every image the harness starts is a [`PinnedImage`]
//! in [`IMAGES`], pinned by tag and by the digest of its image index, and
//! repeated as a row of the container image table of `docs/VERSIONS.md`.
//!
//! Every PostgreSQL the harness starts accepts TCP connections over TLS 1.3
//! alone, under a certificate authority made for the run ([`TlsMaterial`]),
//! and every client of it verifies the server (`sslmode=verify-full`): the
//! test suite reaches the store's database that way, and each CDR reaches
//! its own.
//!
//! The CDR the suites run against is the reference CDR, or EHRbase under
//! [`CDR_SELECTION`] set to `ehrbase` ([`selected_cdr`]), so the same
//! ITS-REST cases run against both.
//!
//! No specification governs the harness: our own design, after FerroPIX's
//! and FerroBRIDGE's.

mod cdr;
pub mod launch;
pub(crate) mod runtime;
pub(crate) mod tls_postgres;

use crate::tls::TlsMaterial;
use runtime::start;
use std::path::PathBuf;
use std::sync::atomic::AtomicU32;
use std::time::Duration;
use testcontainers::core::{ImageSelection, IntoContainerPort, WaitFor};
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tls_postgres::tls_postgres_request;

/// The environment variable that admits the container-backed tests.
pub const E2E_GATE: &str = "FERROTASK_E2E";

/// The value of [`E2E_GATE`] that admits them.
pub const E2E_GATE_VALUE: &str = "1";

/// The PostgreSQL port inside its container.
pub(crate) const POSTGRES_PORT: u16 = 5432;

/// The HTTP port each CDR listens on inside its container.
const CDR_PORT: u16 = 8080;

/// The superuser, its password and its database in the store's PostgreSQL.
/// It is not `ferrotask`, the role the store will run as, so a suite can
/// create that role and connect as it.
pub(crate) const POSTGRES_ROLE: &str = "task_super";

/// The database in the store's PostgreSQL.
pub(crate) const POSTGRES_DB: &str = "ferrotask";

/// The role, its password and its database the reference CDR's PostgreSQL
/// image creates for the CDR (its `PG_INIT_*` variables).
const CDR_DATABASE_ROLE: &str = "ferroehr";

/// Where the certificate authority of the CDR's database is copied in the
/// CDR container, the `sslrootcert` of its database URL.
const CDR_DATABASE_CA: &str = "/etc/ferroehr-db-ca/ca.crt";

/// The path of the openEHR REST API on the reference CDR.
const CDR_API_PATH: &str = "/ferroehr/rest/openehr/v1";

/// The path of the reference CDR's own extensions, its change feed among
/// them.
const CDR_EXTENSIONS_PATH: &str = "/ferroehr/rest/extensions/v1";

/// The operations the reference CDR's party store may grant: the change
/// feed of a reader, a system client's commits, its stored queries and the
/// people it provisions (`[authz.grants] allowed`, a comma-separated list in the environment).
const CDR_GRANTS_ALLOWED: &str =
    "read_change_feed,commit_composition,query_system_wide,scim_provision";

/// The issuer of the login identifier a provisioned `PERSON` carries, by which
/// the reference CDR binds a login of the testkit's issuer to them (FerroEHR
/// book, "Who is the committer").
pub const LOGIN_ISSUER: &str = "urn:ferrotask:e2e:login";

/// The issuer a reader's grant names; the harness runs the CDR with
/// authentication off, so no token of it is ever checked.
const CDR_READER_ISSUER: &str = "urn:ferrotask:e2e";

/// The path of the openEHR REST API on EHRbase: its servlet context path
/// `/ehrbase` and its `openehr-api.context-path` `/rest/openehr`, then the
/// API version.
const EHRBASE_API_PATH: &str = "/ehrbase/rest/openehr/v1";

/// The database, the schema owner and the application role EHRbase's
/// preconfigured PostgreSQL creates (its `createdb-docker.sql`), each with
/// its name as its password.
const EHRBASE_DATABASE: &str = "ehrbase";

/// The application role of [`EHRBASE_DATABASE`].
const EHRBASE_DATABASE_ROLE: &str = "ehrbase_restricted";

/// Where the certificate authority of EHRbase's database is copied in the
/// EHRbase container, the `sslrootcert` of its JDBC URL.
const EHRBASE_DATABASE_CA: &str = "/etc/ehrbase-db-ca/ca.crt";

/// How many times a reader's feed is read while the CDR has not yet taken
/// up its grant.
const FEED_ATTEMPTS: u32 = 20;

/// How long the harness waits between two reads of a reader's feed.
const FEED_INTERVAL: Duration = Duration::from_millis(500);

/// How long the readiness poll waits before it gives up.
const READINESS_BUDGET: Duration = Duration::from_secs(180);

/// How long the readiness poll sleeps between two probes.
const READINESS_INTERVAL: Duration = Duration::from_millis(250);

/// Distinguishes the networks and container names of two harnesses in one
/// process.
static SEQUENCE: AtomicU32 = AtomicU32::new(0);

/// Returns whether the container-backed tests may run.
///
/// They run when `FERROTASK_E2E` is exactly `1`. A test that returns early
/// on a `false` here is reported by the test runner as passed, so it says on
/// standard error that it skipped; the end-to-end run is where these tests
/// do their work.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "the test harness's run switches are environment variables of the test runner, which are no server configuration"
)]
pub fn e2e_enabled() -> bool {
    std::env::var(E2E_GATE).is_ok_and(|value| value == E2E_GATE_VALUE)
}

/// One container image, pinned by tag and by digest.
///
/// The digest is what the container runtime resolves; the tag travels
/// beside it so a reader sees which release the digest is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedImage {
    /// The row of `docs/VERSIONS.md` that repeats this pin.
    pub item: &'static str,
    /// The repository, registry included: GHCR, never Docker Hub, which
    /// `scripts/checks/image-registry.sh` refuses.
    pub repository: &'static str,
    /// The tag the digest was published under.
    pub tag: &'static str,
    /// The `sha256:` digest of the image index.
    pub digest: &'static str,
}

impl PinnedImage {
    /// Returns the reference the container runtime resolves this image by.
    ///
    /// # Examples
    ///
    /// ```
    /// let reference = ferrotask_testkit::containers::POSTGRES.reference();
    /// assert!(reference.starts_with("ghcr.io/ferrohealth/mirror/postgres:19."));
    /// assert!(reference.contains("@sha256:"));
    /// ```
    #[must_use]
    pub fn reference(&self) -> String {
        format!("{}:{}@{}", self.repository, self.tag, self.digest)
    }

    /// Returns the image selected by its tag and, authoritatively, its
    /// digest.
    pub(crate) fn image(&self) -> GenericImage {
        GenericImage::new_with_selection(self.repository, self.selection())
    }

    /// Returns the tag and digest the container runtime selects the image
    /// by.
    pub(crate) fn selection(&self) -> ImageSelection {
        ImageSelection::TagAndDigest {
            tag: self.tag.to_owned(),
            digest: self.digest.to_owned(),
        }
    }
}

/// PostgreSQL 19, the execution store's default database
/// (`docs/architecture.md` section 8).
///
/// The official image, digest for digest from the family's GHCR mirror.
pub const POSTGRES: PinnedImage = PinnedImage {
    item: "PostgreSQL test image",
    repository: "ghcr.io/ferrohealth/mirror/postgres",
    tag: "19.0",
    digest: "sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e",
};

/// PostgreSQL 18, the oldest release the execution store runs on, which
/// [`POSTGRES_RELEASE`] set to `18` starts in place of [`POSTGRES`].
///
/// From the family's GHCR mirror.
pub const POSTGRES_18: PinnedImage = PinnedImage {
    item: "PostgreSQL 18 test image",
    repository: "ghcr.io/ferrohealth/mirror/postgres",
    tag: "18.7",
    digest: "sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328",
};

/// The environment variable that chooses the store's PostgreSQL release:
/// unset or `19` starts [`POSTGRES`], `18` starts [`POSTGRES_18`].
pub const POSTGRES_RELEASE: &str = "FERROTASK_E2E_POSTGRES";

/// The reference openEHR CDR, which speaks ITS-REST 1.1.0
/// (`docs/architecture.md` section 9).
pub const CDR: PinnedImage = PinnedImage {
    item: "Reference CDR image",
    repository: "ghcr.io/ferrohealth/ferroehr",
    tag: "6.0.0-rc21",
    digest: "sha256:bfabe0706febdb2d69a834e24067c49a69f195b01ec5d67fe53cefa191a522c7",
};

/// The PostgreSQL 19 image the reference CDR documents as its database,
/// carrying the role, the schemas and the extensions its migrations expect.
pub const CDR_POSTGRES: PinnedImage = PinnedImage {
    item: "Reference CDR database image",
    repository: "ghcr.io/ferrohealth/ferroehr-postgres",
    tag: "6.0.0-rc21",
    digest: "sha256:0326291df8a120ca484b30ab55b32ad0bfa5f6bfa186750ec6d918cdae3f6813",
};

/// EHRbase, the second CDR the ITS-REST suites run against, at its newest
/// release.
///
/// From the family's GHCR mirror, whose Dependabot proposes each new
/// EHRbase release.
pub const EHRBASE: PinnedImage = PinnedImage {
    item: "EHRbase image",
    repository: "ghcr.io/ferrohealth/mirror/ehrbase/ehrbase",
    tag: "2.40.0",
    digest: "sha256:d2c1452b3456a3f3c8bb99db5b6b2c203388246a9b6667376033b9ed365ca732",
};

/// The preconfigured PostgreSQL EHRbase's README names as its database,
/// carrying the roles, schemas and extension of its `createdb-docker.sql`.
///
/// From the family's GHCR mirror.
pub const EHRBASE_POSTGRES: PinnedImage = PinnedImage {
    item: "EHRbase database image",
    repository: "ghcr.io/ferrohealth/mirror/ehrbase/ehrbase-v2-postgres",
    tag: "16.2",
    digest: "sha256:abe14e8f9ba33cabc9946c6c17c5aa95b64b35387f266cd20a894149203196d7",
};

/// The Versity S3 gateway, an S3 API with object lock over a POSIX
/// directory: the object store the published-head sink's suite writes to
/// (`docs/architecture.md` section 8.5).
///
/// From the family's GHCR mirror.
pub const OBJECT_STORE: PinnedImage = PinnedImage {
    item: "Object store test image",
    repository: "ghcr.io/ferrohealth/mirror/versity/versitygw",
    tag: "v1.12.0",
    digest: "sha256:6c597c8e9f7aa4ea25ebc1c414349949d1b385a08eac84705e1ec2a876bb8158",
};

/// Every image the harness starts.
pub const IMAGES: [PinnedImage; 7] = [
    POSTGRES,
    POSTGRES_18,
    CDR,
    CDR_POSTGRES,
    EHRBASE,
    EHRBASE_POSTGRES,
    OBJECT_STORE,
];

/// The environment variable that chooses the CDR the suites run against:
/// unset or `ferroehr` starts the reference CDR, `ehrbase` starts
/// [`EHRBASE`].
pub const CDR_SELECTION: &str = "FERROTASK_E2E_CDR";

/// A CDR the harness can start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdrKind {
    /// FerroEHR, the reference CDR, with its own extensions: the change
    /// feed, the EHR existence check and the declaration that it binds a
    /// system caller by every restriction.
    Reference,
    /// EHRbase, which speaks ITS-REST and serves none of those extensions.
    Ehrbase,
}

impl CdrKind {
    /// Returns the value of [`CDR_SELECTION`] that chooses this CDR.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reference => "ferroehr",
            Self::Ehrbase => "ehrbase",
        }
    }
}

/// Returns the CDR [`CDR_SELECTION`] chooses.
///
/// # Errors
///
/// Returns [`HarnessError::CdrSelection`] when the variable holds anything
/// but `ferroehr` or `ehrbase`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test harness's run switches are environment variables of the test runner, which are no server configuration"
)]
pub fn selected_cdr() -> Result<CdrKind, HarnessError> {
    match std::env::var(CDR_SELECTION) {
        Err(std::env::VarError::NotPresent) => Ok(CdrKind::Reference),
        Ok(value) => cdr_kind(&value),
        Err(std::env::VarError::NotUnicode(_)) => Err(HarnessError::CdrSelection {
            value: String::from("a value that is not UTF-8"),
        }),
    }
}

/// Returns the CDR `value` names.
fn cdr_kind(value: &str) -> Result<CdrKind, HarnessError> {
    [CdrKind::Reference, CdrKind::Ehrbase]
        .into_iter()
        .find(|kind| kind.name() == value)
        .ok_or_else(|| HarnessError::CdrSelection {
            value: value.to_owned(),
        })
}

/// Returns the store's PostgreSQL image that [`POSTGRES_RELEASE`] chooses.
///
/// # Errors
///
/// Returns [`HarnessError::PostgresRelease`] when the variable holds
/// anything but `18` or `19`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test harness's run switches are environment variables of the test runner, which are no server configuration"
)]
pub fn store_postgres() -> Result<PinnedImage, HarnessError> {
    match std::env::var(POSTGRES_RELEASE) {
        Err(std::env::VarError::NotPresent) => Ok(POSTGRES),
        Ok(value) => postgres_release(&value),
        Err(std::env::VarError::NotUnicode(_)) => Err(HarnessError::PostgresRelease {
            value: String::from("a value that is not UTF-8"),
        }),
    }
}

/// Returns the image of the PostgreSQL release `value` names.
fn postgres_release(value: &str) -> Result<PinnedImage, HarnessError> {
    match value {
        "19" => Ok(POSTGRES),
        "18" => Ok(POSTGRES_18),
        other => Err(HarnessError::PostgresRelease {
            value: other.to_owned(),
        }),
    }
}

/// A container could not be started, or did not become usable.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HarnessError {
    /// The run's TLS material could not be generated.
    #[error("the TLS material could not be generated")]
    Tls(#[source] rcgen::Error),
    /// The container runtime refused to start or to inspect a container.
    #[error("the {image} container could not be started")]
    Container {
        /// The image that was being started.
        image: &'static str,
        /// What the container runtime reported.
        #[source]
        source: testcontainers::TestcontainersError,
    },
    /// The start lock could not be opened or locked.
    #[error("the start lock {} could not be taken", path.display())]
    StartLock {
        /// The lock file.
        path: PathBuf,
        /// What the file system reported.
        #[source]
        source: std::io::Error,
    },
    /// Another start held the start lock for the whole budget.
    #[error("the start lock {} stayed held for {}s", path.display(), budget.as_secs())]
    StartLockBusy {
        /// The lock file.
        path: PathBuf,
        /// How long the start waited.
        budget: Duration,
    },
    /// The client TLS of a mutual-TLS probe could not be read.
    #[error("the client TLS of the mutual-TLS probe could not be read")]
    ClientTls(#[source] reqwest::Error),
    /// The readiness probe could not be built.
    #[error("the readiness probe of {url} could not be built")]
    Probe {
        /// The endpoint that was probed.
        url: String,
        /// What the HTTP stack reported.
        #[source]
        source: reqwest::Error,
    },
    /// [`CDR_SELECTION`] names a CDR the harness does not start.
    #[error("{CDR_SELECTION} must be ferroehr or ehrbase, got {value}")]
    CdrSelection {
        /// What the variable held.
        value: String,
    },
    /// The started CDR does not offer what the case asked of it.
    #[error("the {cdr} CDR does not offer {what}")]
    NotOffered {
        /// The CDR that was started.
        cdr: &'static str,
        /// What was asked of it.
        what: &'static str,
    },
    /// The one address of a standby pair could not listen.
    #[error("the address in front of the {image} pair could not listen")]
    Forwarder {
        /// The image behind the address.
        image: &'static str,
        /// What the operating system reported.
        #[source]
        source: std::io::Error,
    },
    /// `pg_promote()` did not report that the standby was promoted.
    #[error("the standby was not promoted: pg_promote() answered {answered:?}")]
    Promotion {
        /// What `pg_promote()` answered.
        answered: String,
    },
    /// [`POSTGRES_RELEASE`] names a release the harness does not pin.
    #[error("{POSTGRES_RELEASE} must be 18 or 19, got {value}")]
    PostgresRelease {
        /// What the variable held.
        value: String,
    },
    /// The reference CDR refused a grant the harness commits.
    #[error("the reference CDR refused the grant of {what}: {stderr}")]
    GrantRefused {
        /// What the grant was for.
        what: String,
        /// What `ferroehr party-binding grant` printed on stderr.
        stderr: String,
    },
    /// The reference CDR refused, or answered unreadably, a read or a write
    /// of a grant's `ROLE` through its Demographic API.
    #[error("the reference CDR answered {status} to the {what} of the grant's ROLE: {body}")]
    RoleRefused {
        /// The read or the write.
        what: &'static str,
        /// The status it answered.
        status: reqwest::StatusCode,
        /// What it answered, or why the answer could not be read.
        body: String,
    },
    /// The reference CDR did not serve a granted reader's change feed.
    #[error("the reference CDR answered {status} to the change feed {url}")]
    FeedRefused {
        /// The feed URL.
        url: String,
        /// The status it answered.
        status: reqwest::StatusCode,
    },
    /// The reference CDR did not delete an EHR.
    #[error("the reference CDR answered {status} to the EHR delete")]
    DeleteRefused {
        /// The status it answered.
        status: reqwest::StatusCode,
    },
    /// The service did not answer its readiness probe inside the budget.
    #[error("{url} did not become ready within {}s", budget.as_secs())]
    NotReady {
        /// The endpoint that was probed.
        url: String,
        /// How long the probe waited.
        budget: Duration,
    },
    /// The reference CDR did not become ready; its log says why, with no
    /// patient data, since the harness seeds synthetic data alone.
    #[error("the reference CDR did not become ready: {log}")]
    CdrNotReady {
        /// The tail of what the server wrote.
        log: String,
    },
}

/// A started PostgreSQL that accepts TCP connections over TLS 1.3 alone,
/// torn down when it is dropped.
#[derive(Debug)]
pub struct Postgres {
    /// The container, owned so that its lifetime is this value's.
    container: ContainerAsync<GenericImage>,
    /// The host port the server's port is published on.
    port: u16,
    /// The certificates the server was started with.
    material: TlsMaterial,
}

impl Postgres {
    /// Returns the connection URL of the superuser with the server verified
    /// (`sslmode=verify-full`).
    ///
    /// The URL names no `sslrootcert`: the caller hands the client
    /// [`Postgres::ca`], the authority the server's certificate chains to.
    #[must_use]
    pub fn url(&self) -> String {
        self.url_with_mode("verify-full")
    }

    /// Returns the connection URL of the superuser with the `sslmode`
    /// `mode`, for a test of what the server refuses.
    #[must_use]
    pub fn url_with_mode(&self, mode: &str) -> String {
        // NOTE: no specification governs this: our own design. The
        // certificate names `localhost`, so the URL does too.
        format!(
            "postgres://{POSTGRES_ROLE}:{POSTGRES_ROLE}@localhost:{}/{POSTGRES_DB}?sslmode={mode}",
            self.port
        )
    }

    /// Returns the PEM certificate of the authority the server's certificate
    /// chains to.
    #[must_use]
    pub fn ca(&self) -> &str {
        self.material.ca()
    }

    /// Returns the host port the server's port is published on, for a client
    /// that speaks the wire protocol itself.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns the PEM certificate of an authority that signed nothing the
    /// server presents.
    #[must_use]
    pub fn stranger_ca(&self) -> &str {
        self.material.stranger_ca()
    }

    /// Returns the container, for a caller that needs to inspect it.
    #[must_use]
    pub fn container(&self) -> &ContainerAsync<GenericImage> {
        &self.container
    }
}

/// Starts the PostgreSQL [`store_postgres`] chooses for the execution store
/// and returns it once it accepts connections.
///
/// The superuser and its password are `task_super` and the database is
/// `ferrotask`. The server certificate names `localhost` and `127.0.0.1`.
///
/// # Errors
///
/// Returns [`HarnessError::PostgresRelease`] when [`POSTGRES_RELEASE`]
/// names no pinned release, [`HarnessError::Tls`] when the certificates
/// cannot be made and [`HarnessError::Container`] when the container runtime
/// refuses the container or the published port cannot be read.
pub async fn postgres() -> Result<Postgres, HarnessError> {
    let image = store_postgres()?;
    let material = TlsMaterial::generate(&["localhost", "127.0.0.1"]).map_err(HarnessError::Tls)?;
    let request = tls_postgres_request(image, &material, POSTGRES_ROLE, POSTGRES_DB)
        .with_env_var("POSTGRES_USER", POSTGRES_ROLE)
        .with_env_var("POSTGRES_PASSWORD", POSTGRES_ROLE)
        .with_env_var("POSTGRES_DB", POSTGRES_DB);
    let container = start(image, request, vec![WaitFor::healthcheck()]).await?;
    let port = container
        .get_host_port_ipv4(POSTGRES_PORT.tcp())
        .await
        .map_err(|source| container_error(image, source))?;
    Ok(Postgres {
        container,
        port,
        material,
    })
}

/// A started CDR with its own PostgreSQL, torn down when it is dropped.
///
/// The two containers are fields, so dropping this value stops both.
#[derive(Debug)]
pub struct Cdr {
    /// Which CDR it is.
    kind: CdrKind,
    /// The server itself.
    server: ContainerAsync<GenericImage>,
    /// The database it was started against.
    database: ContainerAsync<GenericImage>,
    /// The openEHR REST API root, the path `/ehr` and `/query` live under.
    base_url: String,
    /// The root of the CDR's own extensions.
    extensions_url: String,
    /// The container name of the database, the network both run on and the
    /// authority the database's certificate chains to, kept for a restart.
    database_name: String,
    network: String,
    material: TlsMaterial,
    /// What it was started with, which a restart keeps.
    options: CdrOptions,
}

/// What a case changes in the reference CDR's configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CdrOptions {
    /// Turns the ITS-REST admin group on, whose `DELETE /admin/ehr/{ehr_id}`
    /// deletes an EHR and writes its `erase` tombstone.
    pub admin: bool,
    /// Binds the logins of the testkit's issuer to a `PERSON` by an identifier
    /// of [`LOGIN_ISSUER`], so a client provisions people over SCIM.
    pub people: bool,
}

/// Starts the selected CDR with its default configuration, as [`cdr_with`]
/// does.
///
/// # Errors
///
/// As [`cdr_with`].
pub async fn cdr() -> Result<Cdr, HarnessError> {
    cdr_with(CdrOptions::default()).await
}

/// Starts the CDR [`selected_cdr`] chooses against its own PostgreSQL and
/// returns it once it answers: the reference CDR configured by `options`
/// ([`launch::reference_cdr`]), or EHRbase ([`launch::ehrbase`]).
///
/// # Errors
///
/// Returns [`HarnessError::CdrSelection`] when [`CDR_SELECTION`] names no
/// CDR the harness starts, [`HarnessError::NotOffered`] for an option
/// EHRbase does not offer, and otherwise as [`launch::reference_cdr`] or
/// [`launch::ehrbase`].
pub async fn cdr_with(options: CdrOptions) -> Result<Cdr, HarnessError> {
    match selected_cdr()? {
        CdrKind::Reference => launch::reference_cdr(options).await,
        CdrKind::Ehrbase if options.admin => Err(HarnessError::NotOffered {
            cdr: CdrKind::Ehrbase.name(),
            what: "the admin group that writes an erase tombstone",
        }),
        CdrKind::Ehrbase => launch::ehrbase().await,
    }
}

/// Returns a client builder that trusts the authority of `listener` alone
/// and presents its client certificate.
fn mutual_tls_client(listener: &TlsMaterial) -> Result<reqwest::ClientBuilder, HarnessError> {
    let authority = reqwest::Certificate::from_pem(listener.ca().as_bytes())
        .map_err(HarnessError::ClientTls)?;
    let identity = reqwest::Identity::from_pem(
        format!("{}{}", listener.client_certificate(), listener.client_key()).as_bytes(),
    )
    .map_err(HarnessError::ClientTls)?;
    Ok(reqwest::Client::builder()
        .tls_certs_only([authority])
        .identity(identity))
}

/// Polls `url` with a client built from `builder`, a plain one when none,
/// until it answers `200`, or the budget runs out.
async fn await_readiness(
    url: &str,
    builder: Option<reqwest::ClientBuilder>,
) -> Result<(), HarnessError> {
    let client = builder
        .unwrap_or_else(reqwest::Client::builder)
        .timeout(READINESS_INTERVAL.saturating_mul(8))
        .build()
        .map_err(|source| HarnessError::Probe {
            url: url.to_owned(),
            source,
        })?;
    let deadline = std::time::Instant::now().checked_add(READINESS_BUDGET);
    loop {
        // NOTE: no specification governs this: our own design. A refused
        // probe is the expected answer while the container starts.
        if let Ok(response) = client.get(url).send().await
            && response.status() == reqwest::StatusCode::OK
        {
            return Ok(());
        }
        if deadline.is_none_or(|deadline| std::time::Instant::now() >= deadline) {
            return Err(HarnessError::NotReady {
                url: url.to_owned(),
                budget: READINESS_BUDGET,
            });
        }
        tokio::time::sleep(READINESS_INTERVAL).await;
    }
}

/// Wraps a `testcontainers` failure with the image it concerns.
pub(crate) fn container_error(
    image: PinnedImage,
    source: testcontainers::TestcontainersError,
) -> HarnessError {
    HarnessError::Container {
        image: image.repository,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{CdrKind, HarnessError, POSTGRES, POSTGRES_18, cdr_kind, postgres_release};

    #[test]
    fn the_store_release_is_18_or_19_and_nothing_else() {
        assert_eq!(POSTGRES, postgres_release("19").unwrap());
        assert_eq!(POSTGRES_18, postgres_release("18").unwrap());
        for refused in ["", "17", "19.0", " 18"] {
            assert!(
                matches!(
                    postgres_release(refused),
                    Err(HarnessError::PostgresRelease { .. })
                ),
                "{refused:?} is refused"
            );
        }
    }

    #[test]
    fn the_cdr_selection_is_ferroehr_or_ehrbase_and_nothing_else() {
        assert_eq!(CdrKind::Reference, cdr_kind("ferroehr").unwrap());
        assert_eq!(CdrKind::Ehrbase, cdr_kind("ehrbase").unwrap());
        for refused in ["", "EHRbase", "reference", " ehrbase"] {
            assert!(
                matches!(cdr_kind(refused), Err(HarnessError::CdrSelection { .. })),
                "{refused:?} is refused"
            );
        }
    }
}
