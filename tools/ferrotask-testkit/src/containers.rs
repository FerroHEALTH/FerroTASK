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
//! test suite reaches the store's database that way, and the reference CDR
//! reaches its own.
//!
//! No specification governs the harness: our own design, after FerroPIX's
//! and FerroBRIDGE's.

use crate::tls::TlsMaterial;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use testcontainers::core::{ExecCommand, Healthcheck, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ContainerRequest, GenericImage, ImageExt};

/// The environment variable that admits the container-backed tests.
pub const E2E_GATE: &str = "FERROTASK_E2E";

/// The value of [`E2E_GATE`] that admits them.
pub const E2E_GATE_VALUE: &str = "1";

/// The PostgreSQL port inside its container.
const POSTGRES_PORT: u16 = 5432;

/// The HTTP port the reference CDR listens on inside its container.
const CDR_PORT: u16 = 8080;

/// The superuser, its password and its database in the store's PostgreSQL.
/// It is not `ferrotask`, the role the store will run as, so a suite can
/// create that role and connect as it.
const POSTGRES_ROLE: &str = "task_super";

/// The database in the store's PostgreSQL.
const POSTGRES_DB: &str = "ferrotask";

/// The role, its password and its database the reference CDR's PostgreSQL
/// image creates for the CDR (its `PG_INIT_*` variables).
const CDR_DATABASE_ROLE: &str = "ferroehr";

/// Where the certificate authority of the CDR's database is copied in the
/// CDR container, the `sslrootcert` of its database URL.
const CDR_DATABASE_CA: &str = "/etc/ferroehr-db-ca/ca.crt";

/// The path of the openEHR REST API on the reference CDR.
const CDR_API_PATH: &str = "/ferroehr/rest/openehr/v1";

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
    tag: "6.0.0-rc7",
    digest: "sha256:f4933808c82d76dd6a5d2d7a1c52059735a3ba4f24511704ba734175f892186f",
};

/// The PostgreSQL 19 image the reference CDR documents as its database,
/// carrying the role, the schemas and the extensions its migrations expect.
pub const CDR_POSTGRES: PinnedImage = PinnedImage {
    item: "Reference CDR database image",
    repository: "ghcr.io/ferrohealth/ferroehr-postgres",
    tag: "6.0.0-rc7",
    digest: "sha256:a95646fdb4f9f39e12617918793be71fb98dfe43ae1105402a99e6700c6458cd",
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
pub const IMAGES: [PinnedImage; 5] = [POSTGRES, POSTGRES_18, CDR, CDR_POSTGRES, OBJECT_STORE];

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
    /// The readiness probe could not be built.
    #[error("the readiness probe of {url} could not be built")]
    Probe {
        /// The endpoint that was probed.
        url: String,
        /// What the HTTP stack reported.
        #[source]
        source: reqwest::Error,
    },
    /// [`POSTGRES_RELEASE`] names a release the harness does not pin.
    #[error("{POSTGRES_RELEASE} must be 18 or 19, got {value}")]
    PostgresRelease {
        /// What the variable held.
        value: String,
    },
    /// The service did not answer its readiness probe inside the budget.
    #[error("{url} did not become ready within {}s", budget.as_secs())]
    NotReady {
        /// The endpoint that was probed.
        url: String,
        /// How long the probe waited.
        budget: Duration,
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

/// A started reference CDR with its own PostgreSQL, torn down when it is
/// dropped.
///
/// The two containers are fields, so dropping this value stops both.
#[derive(Debug)]
pub struct Cdr {
    /// The server itself.
    server: ContainerAsync<GenericImage>,
    /// The database it was started against.
    database: ContainerAsync<GenericImage>,
    /// The openEHR REST API root, the path `/ehr` and `/query` live under.
    base_url: String,
}

impl Cdr {
    /// Returns the openEHR REST API root of the started CDR.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the CDR container.
    #[must_use]
    pub fn container(&self) -> &ContainerAsync<GenericImage> {
        &self.server
    }

    /// Returns the database container the CDR was started against.
    #[must_use]
    pub fn database(&self) -> &ContainerAsync<GenericImage> {
        &self.database
    }
}

/// Starts the reference CDR against its own PostgreSQL and returns it once
/// its readiness endpoint answers.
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
pub async fn cdr() -> Result<Cdr, HarnessError> {
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    let network = format!("ferrotask-e2e-{process}-{sequence}");
    let database_name = format!("ferrotask-e2e-cdr-db-{process}-{sequence}");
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
        cdr_request(&database_name, &network, &material),
        Vec::new(),
    )
    .await?;
    let host = server
        .get_host()
        .await
        .map_err(|source| container_error(CDR, source))?;
    let port = server
        .get_host_port_ipv4(CDR_PORT.tcp())
        .await
        .map_err(|source| container_error(CDR, source))?;
    let origin = format!("http://{host}:{port}");
    await_readiness(&format!("{origin}/health/readiness")).await?;
    Ok(Cdr {
        server,
        database,
        base_url: format!("{origin}{CDR_API_PATH}"),
    })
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
}

/// The shell line a TLS-only PostgreSQL starts with.
///
/// The server key must belong to the server's own user with mode `0600`
/// (PostgreSQL 19 documentation, section 18.9), which a file copied into the
/// container does not, so the line installs the copies before it hands over
/// to the image's entrypoint. Its `pg_hba.conf` trusts the container's own
/// loopback, for the health check, and admits every other client over TLS
/// with a password or not at all (section 20.1). Its key exchange offers the
/// hybrid X25519MLKEM768 first (RFC 10024; `ssl_groups`, section 19.9),
/// which the image's OpenSSL 3.5 provides, and X25519 and P-256 for a client
/// without it (docs/architecture.md section 26.3).
const TLS_ENTRYPOINT: &str = "set -e; \
    install -d -o postgres -g postgres -m 700 /run/ferrotask-tls; \
    install -o postgres -g postgres -m 600 /tls/server.key /run/ferrotask-tls/server.key; \
    install -o postgres -g postgres -m 644 /tls/server.crt /run/ferrotask-tls/server.crt; \
    printf 'local all all trust\\nhost all all 127.0.0.1/32 trust\\nhost all all ::1/128 trust\\nhostssl all all all scram-sha-256\\nhostnossl all all all reject\\n' \
      > /run/ferrotask-tls/pg_hba.conf; \
    chown postgres:postgres /run/ferrotask-tls/pg_hba.conf; \
    exec docker-entrypoint.sh postgres -c ssl=on \
      -c ssl_min_protocol_version=TLSv1.3 \
      -c ssl_groups=X25519MLKEM768:X25519:prime256v1 \
      -c ssl_cert_file=/run/ferrotask-tls/server.crt \
      -c ssl_key_file=/run/ferrotask-tls/server.key \
      -c hba_file=/run/ferrotask-tls/pg_hba.conf";

/// Returns the request that starts `image` as a TLS-only PostgreSQL with
/// the server certificate of `material`, healthy once `role` can reach
/// `database` over TCP.
fn tls_postgres_request(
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
        .with_cmd(["-c", TLS_ENTRYPOINT])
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
fn postgres_health_check(role: &str, database: &str) -> Healthcheck {
    Healthcheck::cmd(["pg_isready", "-h", "127.0.0.1", "-U", role, "-d", database])
        .with_interval(HEALTH_INTERVAL)
        .with_timeout(HEALTH_INTERVAL)
        .with_retries(HEALTH_RETRIES)
}

/// Polls `url` until it answers `200`, or the budget runs out.
async fn await_readiness(url: &str) -> Result<(), HarnessError> {
    let client = reqwest::Client::builder()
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
        CDR, HarnessError, IMAGES, POSTGRES, POSTGRES_18, POSTGRES_DB, POSTGRES_ROLE, PinnedImage,
        cdr_request, postgres_release, take_start_lock, tls_postgres_request,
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
        let request = cdr_request("db", "net", &material);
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
    }
}
