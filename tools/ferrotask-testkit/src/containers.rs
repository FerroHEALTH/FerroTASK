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

use crate::tls::TlsMaterial;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use testcontainers::core::{CmdWaitFor, ExecCommand, Healthcheck, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ContainerRequest, GenericImage, ImageExt};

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
/// feed of a reader, a system client's commits and its stored queries
/// (`[authz.grants] allowed`, a comma-separated list in the environment).
const CDR_GRANTS_ALLOWED: &str = "read_change_feed,commit_composition,query_system_wide";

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

/// How often a container's own health check runs, and its per-run budget.
const HEALTH_INTERVAL: Duration = Duration::from_secs(1);

/// How many consecutive health-check failures make a container unhealthy.
const HEALTH_RETRIES: u32 = 60;

/// The file every harness in every process on the host locks while the
/// container runtime creates and starts a container.
const START_LOCK: &str = "ferrotask-testkit-container-start.lock";

/// How long a start waits for [`START_LOCK`] before it gives up.
const START_LOCK_BUDGET: Duration = Duration::from_secs(120);

/// How long a start sleeps between two attempts at [`START_LOCK`].
const START_LOCK_INTERVAL: Duration = Duration::from_millis(20);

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
    /// assert!(reference.starts_with("ghcr.io/ferrohealth/ferrotask-mirror/postgres:19."));
    /// assert!(reference.contains("@sha256:"));
    /// ```
    #[must_use]
    pub fn reference(&self) -> String {
        format!("{}:{}@{}", self.repository, self.tag, self.digest)
    }

    /// Returns the image with the digest in the tag position, which is how
    /// `testcontainers` spells a reference (`name:tag`).
    pub(crate) fn image(&self) -> GenericImage {
        GenericImage::new(
            self.repository.to_owned(),
            format!("{}@{}", self.tag, self.digest),
        )
    }
}

/// PostgreSQL 19, the execution store's default database
/// (`docs/architecture.md` section 8).
///
/// The official image, digest for digest from the GHCR mirror of
/// `docker/mirror/postgres-19`.
pub const POSTGRES: PinnedImage = PinnedImage {
    item: "PostgreSQL test image",
    repository: "ghcr.io/ferrohealth/ferrotask-mirror/postgres",
    tag: "19.0",
    digest: "sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e",
};

/// PostgreSQL 18, the oldest release the execution store runs on, which
/// [`POSTGRES_RELEASE`] set to `18` starts in place of [`POSTGRES`].
///
/// From the GHCR mirror of `docker/mirror/postgres-18`.
pub const POSTGRES_18: PinnedImage = PinnedImage {
    item: "PostgreSQL 18 test image",
    repository: "ghcr.io/ferrohealth/ferrotask-mirror/postgres",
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
    tag: "6.0.0-rc9",
    digest: "sha256:b532ef0de815c5a4b67ff0a9b37b75b9b9e0988437dbbde569569a6dd4e1c97d",
};

/// The PostgreSQL 19 image the reference CDR documents as its database,
/// carrying the role, the schemas and the extensions its migrations expect.
pub const CDR_POSTGRES: PinnedImage = PinnedImage {
    item: "Reference CDR database image",
    repository: "ghcr.io/ferrohealth/ferroehr-postgres",
    tag: "6.0.0-rc9",
    digest: "sha256:a90e3160dca8427da407f45144626314d087809a2ca6663de782beda1451101b",
};

/// EHRbase, the second CDR the ITS-REST suites run against, at its newest
/// release.
///
/// From the GHCR mirror of `docker/mirror/ehrbase`, which Dependabot moves
/// to each new EHRbase release.
pub const EHRBASE: PinnedImage = PinnedImage {
    item: "EHRbase image",
    repository: "ghcr.io/ferrohealth/ferrotask-mirror/ehrbase/ehrbase",
    tag: "2.40.0",
    digest: "sha256:d2c1452b3456a3f3c8bb99db5b6b2c203388246a9b6667376033b9ed365ca732",
};

/// The preconfigured PostgreSQL EHRbase's README names as its database,
/// carrying the roles, schemas and extension of its `createdb-docker.sql`.
///
/// From the GHCR mirror of `docker/mirror/ehrbase-postgres`.
pub const EHRBASE_POSTGRES: PinnedImage = PinnedImage {
    item: "EHRbase database image",
    repository: "ghcr.io/ferrohealth/ferrotask-mirror/ehrbase/ehrbase-v2-postgres",
    tag: "16.2",
    digest: "sha256:abe14e8f9ba33cabc9946c6c17c5aa95b64b35387f266cd20a894149203196d7",
};

/// The Versity S3 gateway, an S3 API with object lock over a POSIX
/// directory: the object store the published-head sink's suite writes to
/// (`docs/architecture.md` section 8.5).
///
/// From the GHCR mirror of `docker/mirror/versitygw`.
pub const OBJECT_STORE: PinnedImage = PinnedImage {
    item: "Object store test image",
    repository: "ghcr.io/ferrohealth/ferrotask-mirror/versity/versitygw",
    tag: "v1.11.0",
    digest: "sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5",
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
        .with_cmd([
            "-c".to_owned(),
            tls_entrypoint_with(image, TLS_HBA, "", STATEMENT_COUNTS),
        ])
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

/// Where the configuration file of an authenticated restart is copied in the
/// CDR container.
const CDR_AUTH_CONFIG: &str = "/etc/ferroehr-e2e/ferroehr.toml";

/// Where the listener's certificate, key and client authority of a mutual
/// TLS restart are copied in the CDR container.
const CDR_TLS_CERTIFICATE: &str = "/etc/ferroehr-e2e/tls/server.pem";
const CDR_TLS_KEY: &str = "/etc/ferroehr-e2e/tls/server.key";
const CDR_TLS_CLIENT_CA: &str = "/etc/ferroehr-e2e/tls/client-ca.pem";

impl Cdr {
    /// Returns which CDR was started.
    #[must_use]
    pub fn kind(&self) -> CdrKind {
        self.kind
    }

    /// Replaces the server with one that runs with authentication on,
    /// against the same database, and returns once it is ready.
    ///
    /// It trusts `issuer` alone, with the rest of its `ferroehr.toml`
    /// (`FERROEHR_CONFIG`) in `extra`, such as `[authz.rbac]
    /// ehr_access_default = "restricted"`, which FerroEHR refuses while
    /// authentication is off. What the first server stored, the seed, the
    /// restrictions and the grants, stays; the base URL moves to the new
    /// server.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotOffered`] on EHRbase,
    /// [`HarnessError::Container`] when the old server cannot be stopped or
    /// the new one started, and [`HarnessError::CdrNotReady`],
    /// with the tail of its log, when it does not become ready.
    pub async fn restart_authenticated(
        &mut self,
        issuer: &crate::issuer::TestIssuer,
        extra: &str,
    ) -> Result<(), HarnessError> {
        self.restart(issuer, extra, None).await
    }

    /// Replaces the server as [`Cdr::restart_authenticated`] does, with its
    /// listener serving TLS 1.3 and requiring a client certificate
    /// (FerroEHR's `[server.tls] client_auth = "required"`), and returns the
    /// material a client trusts it by and presents: the authority that
    /// signed both certificates, and the client certificate and key. The
    /// base URL moves to `https`.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Tls`] when the material cannot be made, and
    /// otherwise as [`Cdr::restart_authenticated`].
    pub async fn restart_authenticated_mutual_tls(
        &mut self,
        issuer: &crate::issuer::TestIssuer,
        extra: &str,
    ) -> Result<TlsMaterial, HarnessError> {
        let listener =
            TlsMaterial::generate(&["localhost", "127.0.0.1"]).map_err(HarnessError::Tls)?;
        self.restart(issuer, extra, Some(&listener)).await?;
        Ok(listener)
    }

    /// Replaces the server with one that runs with authentication on, its
    /// listener serving mutual TLS under `listener` when given.
    async fn restart(
        &mut self,
        issuer: &crate::issuer::TestIssuer,
        extra: &str,
        listener: Option<&TlsMaterial>,
    ) -> Result<(), HarnessError> {
        self.reference("an authenticated restart")?;
        self.server
            .stop()
            .await
            .map_err(|source| container_error(CDR, source))?;
        let extra = if listener.is_some() {
            format!(
                "{extra}\n[server.tls]\ncertificate_file = \"{CDR_TLS_CERTIFICATE}\"\n\
                 key_file = \"{CDR_TLS_KEY}\"\nclient_auth = \"required\"\n\
                 client_ca_file = \"{CDR_TLS_CLIENT_CA}\"\n"
            )
        } else {
            extra.to_owned()
        };
        let mut request = cdr_request(
            &self.database_name,
            &self.network,
            &self.material,
            self.options,
        )
        .with_env_var("FERROEHR__AUTH__ENABLED", "true")
        .with_env_var("FERROEHR_CONFIG", CDR_AUTH_CONFIG)
        .with_copy_to(
            CDR_AUTH_CONFIG,
            crate::issuer::TestIssuer::config(&extra).into_bytes(),
        );
        for (path, bytes) in issuer.files() {
            request = request.with_copy_to(path, bytes);
        }
        let mut probe = reqwest::Client::builder();
        if let Some(listener) = listener {
            request = request
                .with_copy_to(
                    CDR_TLS_CERTIFICATE,
                    listener.server_certificate().as_bytes().to_vec(),
                )
                .with_copy_to(CDR_TLS_KEY, listener.server_key().as_bytes().to_vec())
                .with_copy_to(CDR_TLS_CLIENT_CA, listener.ca().as_bytes().to_vec());
            probe = mutual_tls_client(listener)?;
        }
        let server = start(CDR, request, Vec::new()).await?;
        let origin = origin(&server, listener.is_some()).await?;
        if await_readiness_over(&format!("{origin}/health/readiness"), probe)
            .await
            .is_err()
        {
            let mut log = server.stdout_to_vec().await.unwrap_or_default();
            log.extend(server.stderr_to_vec().await.unwrap_or_default());
            let text = String::from_utf8_lossy(&log);
            let tail: String = text
                .chars()
                .rev()
                .take(4000)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(HarnessError::CdrNotReady { log: tail });
        }
        self.server = server;
        self.base_url = format!("{origin}{CDR_API_PATH}");
        self.extensions_url = format!("{origin}{CDR_EXTENSIONS_PATH}");
        Ok(())
    }

    /// Returns the openEHR REST API root of the started CDR.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the root of the reference CDR's own extensions, the path its
    /// change feed (`/admin/outbox/{reader}`) lives under; on EHRbase, the
    /// same path below its REST root, where nothing is served.
    #[must_use]
    pub fn extensions_url(&self) -> &str {
        &self.extensions_url
    }

    /// Returns the CDR container.
    #[must_use]
    pub fn container(&self) -> &ContainerAsync<GenericImage> {
        &self.server
    }

    /// Deletes the EHR `ehr_id` through the ITS-REST admin group, which a
    /// CDR started with [`CdrOptions::admin`] serves; the CDR writes the
    /// EHR's `erase` tombstone in the deleting transaction.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotOffered`] on EHRbase,
    /// [`HarnessError::Probe`] when the request cannot be sent and
    /// [`HarnessError::DeleteRefused`] for any answer but `204`.
    pub async fn delete_ehr(&self, ehr_id: &str) -> Result<(), HarnessError> {
        self.reference("the deletion that writes an erase tombstone")?;
        let url = format!("{}/admin/ehr/{ehr_id}", self.base_url);
        let probe = |source| HarnessError::Probe {
            url: url.clone(),
            source,
        };
        let response = reqwest::Client::builder()
            .build()
            .map_err(probe)?
            .delete(&url)
            .send()
            .await
            .map_err(probe)?;
        let status = response.status();
        if status == reqwest::StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(HarnessError::DeleteRefused { status })
        }
    }

    /// Grants `reader` the CDR's change feed and returns once the CDR
    /// serves it, so every later commit writes its outbox row for `reader`.
    ///
    /// The grant is committed in the CDR's party store on the operator's
    /// authority, as its documentation states for a deployment's first
    /// grant (`ferroehr party-binding grant`), and the CDR takes it up on a
    /// later request: until then it answers the feed `404`.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotOffered`] on EHRbase,
    /// [`HarnessError::Container`] when the command cannot be run,
    /// [`HarnessError::GrantRefused`] when it fails, [`HarnessError::Probe`]
    /// when a feed read cannot be sent, and [`HarnessError::FeedRefused`]
    /// when the CDR does not serve the feed within twenty reads.
    pub async fn grant_change_feed(&self, reader: &str) -> Result<(), HarnessError> {
        self.grant_change_feed_to(CDR_READER_ISSUER, reader, reader)
            .await
    }

    /// Grants `reader` the CDR's change feed for the OAuth 2.0 client
    /// `client_id` of `issuer`, which binds that client to an `AGENT` of the
    /// CDR's party store, and returns once the CDR serves the feed, so
    /// every later commit writes its outbox row for `reader`. It is run
    /// while authentication is off, before a restart with it on.
    ///
    /// # Errors
    ///
    /// As [`Cdr::grant_change_feed`].
    pub async fn grant_change_feed_to(
        &self,
        issuer: &str,
        client_id: &str,
        reader: &str,
    ) -> Result<(), HarnessError> {
        self.reference("the change feed")?;
        let element = format!("reader={reader}");
        self.grant(
            reader,
            &[
                "--issuer",
                issuer,
                "--client-id",
                client_id,
                "--operation",
                "read_change_feed",
                "--element",
                &element,
            ],
        )
        .await?;
        let url = format!(
            "{}/admin/outbox/{reader}?limit=1&domain=clinical",
            self.extensions_url
        );
        let http = reqwest::Client::new();
        let mut attempt = 1;
        loop {
            let response = http
                .get(&url)
                .send()
                .await
                .map_err(|source| HarnessError::Probe {
                    url: url.clone(),
                    source,
                })?;
            let status = response.status();
            if status == reqwest::StatusCode::OK {
                return Ok(());
            }
            if status != reqwest::StatusCode::NOT_FOUND || attempt >= FEED_ATTEMPTS {
                return Err(HarnessError::FeedRefused { url, status });
            }
            attempt += 1;
            tokio::time::sleep(FEED_INTERVAL).await;
        }
    }

    /// Grants the OAuth 2.0 client `client_id` of `issuer` the CDR's
    /// `commit_composition` with the origin `relay` and the one facility
    /// `facility_issuer` and `facility_id` name, and returns the id of the
    /// `AGENT` the grant binds the client to, which the CDR names as the
    /// committer of the client's commits. It is run while authentication is
    /// off, before a restart with it on.
    ///
    /// `ferroehr party-binding grant` writes a text element alone, so the
    /// facility, an identifier element, is added to the `ROLE` through the
    /// Demographic API (FerroEHR book, "Operational policy", "What a system
    /// client may do").
    ///
    /// # Errors
    ///
    /// As [`Cdr::grant_change_feed`], [`HarnessError::RoleRefused`] when the
    /// `ROLE` cannot be read or written, and [`HarnessError::NotOffered`] on
    /// a CDR other than the reference CDR.
    #[expect(
        clippy::disallowed_types,
        reason = "the grant's report and the ROLE are JSON on the wire"
    )]
    pub async fn grant_commit_composition(
        &self,
        issuer: &str,
        client_id: &str,
        facility_issuer: &str,
        facility_id: &str,
    ) -> Result<String, HarnessError> {
        self.reference("a system client's commit grant")?;
        let report = self
            .grant(
                client_id,
                &[
                    "--issuer",
                    issuer,
                    "--client-id",
                    client_id,
                    "--operation",
                    "commit_composition",
                    "--element",
                    "origin=relay",
                ],
            )
            .await?;
        let report: serde_json::Value =
            serde_json::from_slice(&report).map_err(|error| HarnessError::GrantRefused {
                what: client_id.to_owned(),
                stderr: format!("an unreadable report: {error}"),
            })?;
        let named = |key| report.get(key).and_then(serde_json::Value::as_str);
        let (Some(agent), Some(role)) = (named("agent"), named("role")) else {
            return Err(HarnessError::GrantRefused {
                what: client_id.to_owned(),
                stderr: format!("a report naming no AGENT and ROLE: {report}"),
            });
        };
        let refused = |what, status, body| HarnessError::RoleRefused { what, status, body };
        let url = format!("{}/demographic/role/{role}", self.base_url);
        let probe = |source| HarnessError::Probe {
            url: url.clone(),
            source,
        };
        let http = reqwest::Client::new();
        let read = http.get(&url).send().await.map_err(probe)?;
        let status = read.status();
        let version = read
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = read.text().await.map_err(probe)?;
        let (Some(version), true) = (version, status.is_success()) else {
            return Err(refused("read", status, body));
        };
        let mut role: serde_json::Value = serde_json::from_str(&body)
            .map_err(|error| refused("read", status, error.to_string()))?;
        let Some(items) = role
            .pointer_mut("/capabilities/0/credentials/items")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return Err(refused("read", status, body));
        };
        // NOTE: FerroEHR's openEHR-DEMOGRAPHIC-ROLE.grant.v1.0.0: id10 is the slot of a scope element whose value is an identifier.
        items.push(serde_json::json!({
            "_type": "ELEMENT", "archetype_node_id": "id10",
            "name": { "_type": "DV_CODED_TEXT", "value": "facility",
                "defining_code": { "_type": "CODE_PHRASE",
                    "terminology_id": { "_type": "TERMINOLOGY_ID", "value": "openehr_access" },
                    "code_string": "facility" } },
            "value": { "_type": "DV_IDENTIFIER", "issuer": facility_issuer, "id": facility_id },
        }));
        let written = http
            .put(&url)
            .header(reqwest::header::IF_MATCH, version)
            .json(&role)
            .send()
            .await
            .map_err(probe)?;
        let status = written.status();
        if !status.is_success() {
            let body = written.text().await.map_err(probe)?;
            return Err(refused("write", status, body));
        }
        Ok(agent.to_owned())
    }

    /// Grants the OAuth 2.0 client `client_id` of `issuer` the CDR's
    /// `query_system_wide`, without which its `system/aql-*` scopes count for
    /// nothing (FerroEHR book, "SMART scopes"), so it registers and runs its
    /// stored queries. It is run while authentication is off, before a
    /// restart with it on.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Container`] when the command cannot be run,
    /// [`HarnessError::GrantRefused`] when it fails, and
    /// [`HarnessError::NotOffered`] on a CDR other than the reference CDR.
    pub async fn grant_system_queries(
        &self,
        issuer: &str,
        client_id: &str,
    ) -> Result<(), HarnessError> {
        self.reference("a system client's query grant")?;
        self.grant(
            client_id,
            &[
                "--issuer",
                issuer,
                "--client-id",
                client_id,
                "--operation",
                "query_system_wide",
            ],
        )
        .await
        .map(drop)
    }

    /// Commits a grant in the CDR's party store on the operator's authority,
    /// running `ferroehr party-binding grant` with `arguments` in its
    /// container, and returns what it printed: its JSON report.
    async fn grant(&self, what: &str, arguments: &[&str]) -> Result<Vec<u8>, HarnessError> {
        let failed = |source| container_error(CDR, source);
        let mut command = vec!["/usr/local/bin/ferroehr", "party-binding", "grant"];
        command.extend_from_slice(arguments);
        let mut exec = self
            .server
            .exec(ExecCommand::new(command).with_cmd_ready_condition(CmdWaitFor::exit()))
            .await
            .map_err(failed)?;
        if exec.exit_code().await.map_err(failed)? != Some(0) {
            let stderr = exec.stderr_to_vec().await.map_err(failed)?;
            return Err(HarnessError::GrantRefused {
                what: what.to_owned(),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
            });
        }
        exec.stdout_to_vec().await.map_err(failed)
    }

    /// Returns the database container the CDR was started against.
    #[must_use]
    pub fn database(&self) -> &ContainerAsync<GenericImage> {
        &self.database
    }

    /// Refuses `what` unless this is the reference CDR, which alone offers
    /// its extensions.
    fn reference(&self, what: &'static str) -> Result<(), HarnessError> {
        match self.kind {
            CdrKind::Reference => Ok(()),
            CdrKind::Ehrbase => Err(HarnessError::NotOffered {
                cdr: CdrKind::Ehrbase.name(),
                what,
            }),
        }
    }
}

/// What a case changes in the reference CDR's configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CdrOptions {
    /// Turns the ITS-REST admin group on, whose `DELETE /admin/ehr/{ehr_id}`
    /// deletes an EHR and writes its `erase` tombstone.
    pub admin: bool,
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
/// ([`reference_cdr`]), or EHRbase ([`ehrbase`]).
///
/// # Errors
///
/// Returns [`HarnessError::CdrSelection`] when [`CDR_SELECTION`] names no
/// CDR the harness starts, [`HarnessError::NotOffered`] for an option
/// EHRbase does not offer, and otherwise as [`reference_cdr`] or
/// [`ehrbase`].
pub async fn cdr_with(options: CdrOptions) -> Result<Cdr, HarnessError> {
    match selected_cdr()? {
        CdrKind::Reference => reference_cdr(options).await,
        CdrKind::Ehrbase if options.admin => Err(HarnessError::NotOffered {
            cdr: CdrKind::Ehrbase.name(),
            what: "the admin group that writes an erase tombstone",
        }),
        CdrKind::Ehrbase => ehrbase().await,
    }
}

/// Returns a suffix no other network or container name of this harness
/// carries: the process id and a sequence number.
pub(crate) fn unique_suffix() -> String {
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{}-{sequence}", std::process::id())
}

/// The network and the database container name of one started CDR, unique
/// to this harness.
fn cdr_names(kind: CdrKind) -> (String, String) {
    let suffix = unique_suffix();
    (
        format!("ferrotask-e2e-{suffix}"),
        format!("ferrotask-e2e-{}-db-{suffix}", kind.name()),
    )
}

/// Starts the reference CDR against its own PostgreSQL, configured by
/// `options`, and returns it once its readiness endpoint answers.
///
/// The CDR reaches its database by container name on a network this
/// function creates, over TLS with the server verified. It runs under the
/// `sandbox` deployment profile with authentication off and its own EHR
/// index, the development posture its image documents, so the returned base
/// URL needs no credentials, and it sends no usage report.
///
/// # Errors
///
/// Returns [`HarnessError::Tls`] when the certificates cannot be made,
/// [`HarnessError::Container`] when the container runtime refuses a
/// container, [`HarnessError::Probe`] when the readiness probe cannot be
/// built, and [`HarnessError::NotReady`] when the CDR does not answer it in
/// time.
pub async fn reference_cdr(options: CdrOptions) -> Result<Cdr, HarnessError> {
    let (network, database_name) = cdr_names(CdrKind::Reference);
    let material = TlsMaterial::generate(&[database_name.as_str()]).map_err(HarnessError::Tls)?;
    let database_request = tls_postgres_request(
        CDR_POSTGRES,
        &material,
        CDR_DATABASE_ROLE,
        CDR_DATABASE_ROLE,
    )
    .with_env_var("POSTGRES_PASSWORD", "postgres")
    .with_env_var("PG_INIT_USER", CDR_DATABASE_ROLE)
    .with_env_var("PG_INIT_PASSWORD", CDR_DATABASE_ROLE)
    .with_env_var("PG_INIT_DB", CDR_DATABASE_ROLE)
    .with_network(network.clone())
    .with_container_name(database_name.clone());
    let database = start(CDR_POSTGRES, database_request, vec![WaitFor::healthcheck()]).await?;
    let server = start(
        CDR,
        cdr_request(&database_name, &network, &material, options),
        Vec::new(),
    )
    .await?;
    let origin = origin(&server, false).await?;
    await_readiness(&format!("{origin}/health/readiness")).await?;
    Ok(Cdr {
        kind: CdrKind::Reference,
        server,
        database,
        base_url: format!("{origin}{CDR_API_PATH}"),
        extensions_url: format!("{origin}{CDR_EXTENSIONS_PATH}"),
        database_name,
        network,
        material,
        options,
    })
}

/// Returns the origin the started CDR `server` answers at on the host.
async fn origin(server: &ContainerAsync<GenericImage>, tls: bool) -> Result<String, HarnessError> {
    let host = server
        .get_host()
        .await
        .map_err(|source| container_error(CDR, source))?;
    let port = server
        .get_host_port_ipv4(CDR_PORT.tcp())
        .await
        .map_err(|source| container_error(CDR, source))?;
    let scheme = if tls { "https" } else { "http" };
    Ok(format!("{scheme}://{host}:{port}"))
}

/// Starts EHRbase against its preconfigured PostgreSQL and returns it once
/// its template list answers.
///
/// EHRbase reaches its database by container name on a network this
/// function creates, over TLS with the server verified (its JDBC URL's
/// `sslmode=verify-full`). It runs under its image's `docker` profile with
/// authentication off (`SECURITY_AUTHTYPE=NONE`), as its documentation's
/// quick start does, so the returned base URL needs no credentials.
///
/// # Errors
///
/// As [`reference_cdr`].
pub async fn ehrbase() -> Result<Cdr, HarnessError> {
    let (network, database_name) = cdr_names(CdrKind::Ehrbase);
    let material = TlsMaterial::generate(&[database_name.as_str()]).map_err(HarnessError::Tls)?;
    let database_request = tls_postgres_request(
        EHRBASE_POSTGRES,
        &material,
        EHRBASE_DATABASE,
        EHRBASE_DATABASE,
    )
    .with_env_var("POSTGRES_PASSWORD", "postgres")
    .with_network(network.clone())
    .with_container_name(database_name.clone());
    let database = start(
        EHRBASE_POSTGRES,
        database_request,
        vec![WaitFor::healthcheck()],
    )
    .await?;
    let server = start(
        EHRBASE,
        ehrbase_request(&database_name, &network, &material),
        Vec::new(),
    )
    .await?;
    let host = server
        .get_host()
        .await
        .map_err(|source| container_error(EHRBASE, source))?;
    let port = server
        .get_host_port_ipv4(CDR_PORT.tcp())
        .await
        .map_err(|source| container_error(EHRBASE, source))?;
    let origin = format!("http://{host}:{port}");
    let base_url = format!("{origin}{EHRBASE_API_PATH}");
    await_readiness(&format!("{base_url}/definition/template/adl1.4")).await?;
    let extensions = base_url.trim_end_matches("/openehr/v1");
    Ok(Cdr {
        kind: CdrKind::Ehrbase,
        server,
        database,
        extensions_url: format!("{extensions}/extensions/v1"),
        base_url,
        database_name,
        network,
        material,
        options: CdrOptions::default(),
    })
}

/// Returns the request that starts EHRbase against the database container
/// `database_name` on `network`, trusting the authority of `material`.
///
/// The variables are those of EHRbase's `docker-compose.yml` and its
/// `docker` profile: the JDBC URL, the schema owner Flyway migrates as and
/// the application role, each password its role's name.
fn ehrbase_request(
    database_name: &str,
    network: &str,
    material: &TlsMaterial,
) -> ContainerRequest<GenericImage> {
    EHRBASE
        .image()
        .with_exposed_port(CDR_PORT.tcp())
        .with_network(network.to_owned())
        .with_copy_to(EHRBASE_DATABASE_CA, material.ca().as_bytes().to_vec())
        .with_env_var(
            "DB_URL",
            format!(
                "jdbc:postgresql://{database_name}:{POSTGRES_PORT}/{EHRBASE_DATABASE}?sslmode=verify-full&sslrootcert={EHRBASE_DATABASE_CA}"
            ),
        )
        .with_env_var("DB_USER_ADMIN", EHRBASE_DATABASE)
        .with_env_var("DB_PASS_ADMIN", EHRBASE_DATABASE)
        .with_env_var("DB_USER", EHRBASE_DATABASE_ROLE)
        .with_env_var("DB_PASS", EHRBASE_DATABASE_ROLE)
        .with_env_var("SECURITY_AUTHTYPE", "NONE")
        .with_env_var("SERVER_NODENAME", "local.ehrbase.org")
}

/// Returns the URL the reference CDR reaches its database at, by container
/// name, with the server verified under the authority at
/// [`CDR_DATABASE_CA`].
fn cdr_database_url(database_name: &str) -> String {
    format!(
        "postgres://{CDR_DATABASE_ROLE}:{CDR_DATABASE_ROLE}@{database_name}:{POSTGRES_PORT}/{CDR_DATABASE_ROLE}?sslmode=verify-full&sslrootcert={CDR_DATABASE_CA}"
    )
}

/// Returns the request that starts the reference CDR against the database
/// container `database_name` on `network`, trusting the authority of
/// `material`.
///
/// The usage report is switched off: a container does not inherit the CI
/// runner's environment, so every run would report itself as an
/// installation.
fn cdr_request(
    database_name: &str,
    network: &str,
    material: &TlsMaterial,
    options: CdrOptions,
) -> ContainerRequest<GenericImage> {
    CDR.image()
        .with_exposed_port(CDR_PORT.tcp())
        .with_network(network.to_owned())
        .with_copy_to(CDR_DATABASE_CA, material.ca().as_bytes().to_vec())
        .with_env_var("FERROEHR__DATABASE__URL", cdr_database_url(database_name))
        .with_env_var("FERROEHR__DEPLOYMENT__PROFILE", "sandbox")
        .with_env_var("FERROEHR__AUTH__ENABLED", "false")
        .with_env_var("FERROEHR__RECORD__SUBJECT_INDEX", "local")
        .with_env_var("FERROEHR__USAGE_REPORT__ENABLED", "false")
        .with_env_var("FERROEHR__AUTHZ__GRANTS__ALLOWED", CDR_GRANTS_ALLOWED)
        .with_env_var("FERROEHR__API__ADMIN", options.admin.to_string())
}

/// The opening of the shell line a TLS-only PostgreSQL starts with.
///
/// The server key must belong to the server's own user with mode `0600`
/// (PostgreSQL 19 documentation, section 18.9), which a file copied into the
/// container does not, so the line installs the copies before it hands over
/// to the image's entrypoint ([`TLS_SERVER`]), and [`HYBRID_GROUPS`]
/// follows it where the server offers a choice of key exchange.
const TLS_FILES: &str = "set -e; \
    install -d -o postgres -g postgres -m 700 /run/ferrotask-tls; \
    install -o postgres -g postgres -m 600 /tls/server.key /run/ferrotask-tls/server.key; \
    install -o postgres -g postgres -m 644 /tls/server.crt /run/ferrotask-tls/server.crt; ";

/// The `pg_hba.conf` of a TLS-only PostgreSQL, as a `printf` format: it
/// trusts the container's own loopback, for the health check, and admits
/// every other client over TLS with a password or not at all (PostgreSQL 19
/// documentation, section 20.1).
pub(crate) const TLS_HBA: &str = "local all all trust\\nhost all all 127.0.0.1/32 trust\\nhost all all ::1/128 trust\\nhostssl all all all scram-sha-256\\nhostnossl all all all reject\\n";

/// The image's entrypoint with TLS on and nothing older than TLS 1.3.
const TLS_SERVER: &str = "exec docker-entrypoint.sh postgres -c ssl=on \
      -c ssl_min_protocol_version=TLSv1.3 \
      -c ssl_cert_file=/run/ferrotask-tls/server.crt \
      -c ssl_key_file=/run/ferrotask-tls/server.key \
      -c hba_file=/run/ferrotask-tls/pg_hba.conf";

/// The key exchange a PostgreSQL 18 or later offers: the hybrid
/// X25519MLKEM768 first (RFC 10024; `ssl_groups`, PostgreSQL 19
/// documentation section 19.9), which the image's OpenSSL 3.5 provides, and
/// X25519 and P-256 for a client without it (docs/architecture.md section
/// 26.3). EHRbase's PostgreSQL 16 has no `ssl_groups`, so it keeps its
/// OpenSSL defaults.
const HYBRID_GROUPS: &str = " -c ssl_groups=X25519MLKEM768:X25519:prime256v1";

/// The setting that loads `pg_stat_statements` into the store's
/// PostgreSQL, so a suite counts the statements an operation runs.
const STATEMENT_COUNTS: &str = " -c shared_preload_libraries=pg_stat_statements";

/// Returns the shell line `image` starts with as a TLS-only PostgreSQL.
fn tls_entrypoint(image: PinnedImage) -> String {
    tls_entrypoint_with(image, TLS_HBA, "", "")
}

/// Returns the shell line `image` starts with as a TLS-only PostgreSQL
/// under `hba`, running `prepare` before the server starts and passing it
/// the `settings` flags.
pub(crate) fn tls_entrypoint_with(
    image: PinnedImage,
    hba: &str,
    prepare: &str,
    settings: &str,
) -> String {
    let groups = if image == EHRBASE_POSTGRES {
        ""
    } else {
        HYBRID_GROUPS
    };
    format!(
        "{TLS_FILES}printf '{hba}' > /run/ferrotask-tls/pg_hba.conf; \
         chown postgres:postgres /run/ferrotask-tls/pg_hba.conf; {prepare}{TLS_SERVER}{groups}{settings}"
    )
}

/// Returns the request that starts `image` as a TLS-only PostgreSQL with
/// the server certificate of `material`, healthy once `role` can reach
/// `database` over TCP.
pub(crate) fn tls_postgres_request(
    image: PinnedImage,
    material: &TlsMaterial,
    role: &str,
    database: &str,
) -> ContainerRequest<GenericImage> {
    image
        .image()
        .with_exposed_port(POSTGRES_PORT.tcp())
        .with_entrypoint("/bin/sh")
        .with_health_check(postgres_health_check(role, database))
        .with_copy_to("/tls/server.key", material.server_key().as_bytes().to_vec())
        .with_copy_to(
            "/tls/server.crt",
            material.server_certificate().as_bytes().to_vec(),
        )
        .with_cmd(["-c".to_owned(), tls_entrypoint(image)])
}

/// Starts `request` and returns the container once it meets `ready`.
///
/// The container runtime is asked to create and start the container while
/// this process holds [`START_LOCK`], and the lock is released before the
/// wait for `ready`, so starts on the host are serialised and readiness
/// waits run side by side.
///
/// # Errors
///
/// Returns [`HarnessError::StartLock`] or [`HarnessError::StartLockBusy`]
/// when the lock cannot be taken, [`HarnessError::Container`] when the
/// container runtime refuses the container or it turns unhealthy, and
/// [`HarnessError::NotReady`] when it does not meet `ready` in time.
pub(crate) async fn start(
    image: PinnedImage,
    request: ContainerRequest<GenericImage>,
    ready: Vec<WaitFor>,
) -> Result<ContainerAsync<GenericImage>, HarnessError> {
    // NOTE: no specification governs this: our own design. Podman picks a
    // published port at create and binds it at start, so two creates in
    // flight across test processes can be handed the same port.
    let lock = take_start_lock(&std::env::temp_dir().join(START_LOCK), START_LOCK_BUDGET).await?;
    let started = request.with_ready_conditions(Vec::new()).start().await;
    drop(lock);
    let container = started.map_err(|source| container_error(image, source))?;
    if !ready.is_empty() {
        let wait =
            container.exec(ExecCommand::new(["true"]).with_container_ready_conditions(ready));
        tokio::time::timeout(READINESS_BUDGET, wait)
            .await
            .map_err(|_elapsed| HarnessError::NotReady {
                url: image.reference(),
                budget: READINESS_BUDGET,
            })?
            .map_err(|source| container_error(image, source))?;
    }
    Ok(container)
}

/// Takes an exclusive lock on the file at `path`, released when the
/// returned file is dropped or the process exits.
async fn take_start_lock(path: &Path, budget: Duration) -> Result<File, HarnessError> {
    let file = File::create(path).map_err(|source| HarnessError::StartLock {
        path: path.to_owned(),
        source,
    })?;
    let deadline = std::time::Instant::now().checked_add(budget);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(source)) => {
                return Err(HarnessError::StartLock {
                    path: path.to_owned(),
                    source,
                });
            }
        }
        if deadline.is_none_or(|deadline| std::time::Instant::now() >= deadline) {
            return Err(HarnessError::StartLockBusy {
                path: path.to_owned(),
                budget,
            });
        }
        tokio::time::sleep(START_LOCK_INTERVAL).await;
    }
}

/// Returns the health check that answers when PostgreSQL accepts TCP
/// connections.
///
/// `pg_isready` is PostgreSQL's own readiness utility (PostgreSQL 19
/// documentation, `pg_isready`), and the host is named because the
/// entrypoint's initialisation server listens on the Unix socket alone; a
/// socket probe would answer before the port does.
pub(crate) fn postgres_health_check(role: &str, database: &str) -> Healthcheck {
    Healthcheck::cmd(["pg_isready", "-h", "127.0.0.1", "-U", role, "-d", database])
        .with_interval(HEALTH_INTERVAL)
        .with_timeout(HEALTH_INTERVAL)
        .with_retries(HEALTH_RETRIES)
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

/// Polls `url` until it answers `200`, or the budget runs out.
async fn await_readiness(url: &str) -> Result<(), HarnessError> {
    await_readiness_over(url, reqwest::Client::builder()).await
}

/// Polls `url` with a client built from `builder` until it answers `200`,
/// or the budget runs out.
async fn await_readiness_over(
    url: &str,
    builder: reqwest::ClientBuilder,
) -> Result<(), HarnessError> {
    let client = builder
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
    use super::{
        CDR, CDR_POSTGRES, CdrKind, CdrOptions, EHRBASE, EHRBASE_POSTGRES, HarnessError, IMAGES,
        POSTGRES, POSTGRES_18, POSTGRES_DB, POSTGRES_ROLE, PinnedImage, cdr_kind, cdr_request,
        ehrbase_request, postgres_release, take_start_lock, tls_entrypoint, tls_postgres_request,
    };
    use crate::tls::TlsMaterial;
    use std::time::Duration;
    use testcontainers::Image;

    fn env(
        request: &testcontainers::ContainerRequest<testcontainers::GenericImage>,
        name: &str,
    ) -> Option<String> {
        request
            .env_vars()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    #[test]
    fn every_image_names_a_tag_and_a_sha256_digest() {
        for image in IMAGES {
            assert!(!image.tag.is_empty(), "{} has no tag", image.repository);
            let hex = image.digest.strip_prefix("sha256:").unwrap_or_default();
            assert!(
                hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                "{} is not pinned by a sha256 digest",
                image.repository
            );
        }
    }

    #[test]
    fn every_image_is_pulled_from_ghcr() {
        for image in IMAGES {
            assert!(
                image.repository.starts_with("ghcr.io/ferrohealth/"),
                "{} is not pulled from GHCR",
                image.repository
            );
        }
    }

    #[test]
    fn a_reference_is_the_repository_tag_and_digest() {
        let image = PinnedImage {
            item: "x",
            repository: "ghcr.io/example/postgres",
            tag: "19.0",
            digest: "sha256:0000",
        };
        assert_eq!(
            "ghcr.io/example/postgres:19.0@sha256:0000",
            image.reference(),
            "the reference joins the three parts"
        );
    }

    #[test]
    fn the_postgres_request_resolves_the_pinned_digest() {
        let material = TlsMaterial::generate(&["localhost"]).unwrap();
        let request = tls_postgres_request(POSTGRES, &material, POSTGRES_ROLE, POSTGRES_DB);
        assert_eq!(
            format!("{}@{}", POSTGRES.tag, POSTGRES.digest),
            request.image().tag(),
            "the request must resolve the image by digest"
        );
    }

    #[tokio::test]
    async fn a_start_lock_is_held_against_every_other_taker_until_it_is_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("start.lock");
        let held = take_start_lock(&path, Duration::ZERO).await.unwrap();
        assert!(
            matches!(
                take_start_lock(&path, Duration::from_millis(100)).await,
                Err(HarnessError::StartLockBusy { .. })
            ),
            "a second taker waits for the holder"
        );
        drop(held);
        assert!(
            take_start_lock(&path, Duration::ZERO).await.is_ok(),
            "the lock is free once its holder drops it"
        );
    }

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
    fn the_cdr_verifies_its_database_and_sends_no_usage_report() {
        let material = TlsMaterial::generate(&["db"]).unwrap();
        let request = cdr_request("db", "net", &material, CdrOptions::default());
        assert_eq!(
            format!("{}@{}", CDR.tag, CDR.digest),
            request.image().tag(),
            "the request must resolve the image by digest"
        );
        let url = env(&request, "FERROEHR__DATABASE__URL").unwrap();
        assert!(
            url.contains("sslmode=verify-full&sslrootcert="),
            "the CDR verifies its database, got {url}"
        );
        assert_eq!(
            Some("false".to_owned()),
            env(&request, "FERROEHR__USAGE_REPORT__ENABLED"),
            "a test CDR must not send a usage report"
        );
        assert_eq!(
            Some("read_change_feed,commit_composition,query_system_wide".to_owned()),
            env(&request, "FERROEHR__AUTHZ__GRANTS__ALLOWED"),
            "the party store may grant a reader the change feed, and a system client its \
             commits and its stored queries"
        );
        assert_eq!(
            Some("false".to_owned()),
            env(&request, "FERROEHR__API__ADMIN"),
            "the admin group is off unless a case asks for it"
        );
        let admin = cdr_request("db", "net", &material, CdrOptions { admin: true });
        assert_eq!(Some("true".to_owned()), env(&admin, "FERROEHR__API__ADMIN"));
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

    #[test]
    fn ehrbase_verifies_its_database_and_runs_without_authentication() {
        let material = TlsMaterial::generate(&["db"]).unwrap();
        let request = ehrbase_request("db", "net", &material);
        assert_eq!(
            format!("{}@{}", EHRBASE.tag, EHRBASE.digest),
            request.image().tag(),
            "the request must resolve the image by digest"
        );
        let url = env(&request, "DB_URL").unwrap();
        assert!(
            url.starts_with("jdbc:postgresql://db:5432/ehrbase?sslmode=verify-full&sslrootcert="),
            "EHRbase verifies its database, got {url}"
        );
        assert_eq!(Some("NONE".to_owned()), env(&request, "SECURITY_AUTHTYPE"));
    }

    #[test]
    fn only_a_postgresql_without_ssl_groups_keeps_its_default_key_exchange() {
        for image in [POSTGRES, POSTGRES_18, CDR_POSTGRES] {
            assert!(
                tls_entrypoint(image).contains("ssl_groups=X25519MLKEM768:"),
                "{} offers the hybrid key exchange first",
                image.reference()
            );
        }
        let ehrbase = tls_entrypoint(EHRBASE_POSTGRES);
        assert!(
            !ehrbase.contains("ssl_groups"),
            "PostgreSQL 16 has no ssl_groups"
        );
        assert!(ehrbase.contains("ssl_min_protocol_version=TLSv1.3"));
    }
}
