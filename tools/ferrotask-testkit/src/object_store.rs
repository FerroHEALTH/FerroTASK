// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An S3 object store with object lock, behind the `FERROTASK_E2E` gate.
//!
//! The harness starts the pinned Versity S3 gateway over a POSIX directory,
//! serving TLS alone under a certificate authority made for the run, and
//! creates one bucket with object lock enabled, as the published-head sink
//! of `docs/architecture.md` section 8.5 asks of its bucket. No
//! specification governs the harness: our own design.

use std::time::Duration;

use reqsign_aws_v4::{RequestSigner, StaticCredentialProvider};
use reqsign_core::{Context, Signer};
use reqsign_crypto_rustcrypto::RustCryptoProvider;
use testcontainers::core::IntoContainerPort as _;
use testcontainers::runners::AsyncRunner as _;
use testcontainers::{ContainerAsync, GenericImage, ImageExt as _};

use crate::containers::{HarnessError, OBJECT_STORE, container_error};
use crate::tls::TlsMaterial;

/// The S3 port inside the container.
const PORT: u16 = 7070;

/// The root account's access key id and secret.
const ACCESS_KEY_ID: &str = "ferrotask-sink";
const SECRET_ACCESS_KEY: &str = "ferrotask-sink-secret";

/// The bucket the harness creates.
const BUCKET: &str = "ferrotask-sink";

/// The signing region.
const REGION: &str = "us-east-1";

/// How long the readiness poll waits, and sleeps between probes.
const READINESS_BUDGET: Duration = Duration::from_secs(120);
const READINESS_INTERVAL: Duration = Duration::from_millis(250);

/// The empty body's SHA-256, the payload hash of a request without one.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The gateway's start: TLS under the run's certificate, a health path, the
/// root account, and the POSIX backend with versioning, which object lock
/// needs.
const START: &str = "set -e; mkdir -p /data/versions /data/objects; \
    exec versitygw --port :7070 --cert /tls/server.crt --key /tls/server.key \
    --health /health --access ferrotask-sink --secret ferrotask-sink-secret \
    posix --versioning-dir /data/versions /data/objects";

/// A started object store with one object-lock bucket, torn down when it is
/// dropped.
#[derive(Debug)]
pub struct ObjectStore {
    container: ContainerAsync<GenericImage>,
    endpoint: String,
    material: TlsMaterial,
    bucket: &'static str,
    region: &'static str,
    access_key_id: &'static str,
    secret_access_key: &'static str,
}

impl ObjectStore {
    /// Returns the `https` endpoint of the S3 API, with a trailing `/`.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns the bucket, created with object lock enabled.
    #[must_use]
    pub fn bucket(&self) -> &str {
        self.bucket
    }

    /// Returns the signing region.
    #[must_use]
    pub fn region(&self) -> &str {
        self.region
    }

    /// Returns the access key id.
    #[must_use]
    pub fn access_key_id(&self) -> &str {
        self.access_key_id
    }

    /// Returns the secret access key.
    #[must_use]
    pub fn secret_access_key(&self) -> &str {
        self.secret_access_key
    }

    /// Returns the PEM certificate of the authority the server's
    /// certificate chains to.
    #[must_use]
    pub fn ca(&self) -> &str {
        self.material.ca()
    }

    /// Returns the container.
    #[must_use]
    pub fn container(&self) -> &ContainerAsync<GenericImage> {
        &self.container
    }
}

/// Starts the object store and creates its object-lock bucket.
///
/// # Errors
///
/// Returns [`HarnessError::Tls`] when the certificates cannot be made,
/// [`HarnessError::Container`] when the container runtime refuses the
/// container, [`HarnessError::Probe`] when the client cannot be built, and
/// [`HarnessError::NotReady`] when the gateway does not answer in time or
/// refuses the bucket.
pub async fn object_store() -> Result<ObjectStore, HarnessError> {
    let material = TlsMaterial::generate(&["localhost", "127.0.0.1"]).map_err(HarnessError::Tls)?;
    let container = OBJECT_STORE
        .image()
        .with_exposed_port(PORT.tcp())
        .with_entrypoint("/bin/sh")
        .with_copy_to("/tls/server.key", material.server_key().as_bytes().to_vec())
        .with_copy_to(
            "/tls/server.crt",
            material.server_certificate().as_bytes().to_vec(),
        )
        .with_cmd(["-c", START])
        .start()
        .await
        .map_err(|source| container_error(OBJECT_STORE, source))?;
    let port = container
        .get_host_port_ipv4(PORT.tcp())
        .await
        .map_err(|source| container_error(OBJECT_STORE, source))?;
    let endpoint = format!("https://localhost:{port}/");
    let client = client(&material, &endpoint)?;
    ready(&client, &format!("{endpoint}health")).await?;
    create_bucket(&client, &endpoint).await?;
    Ok(ObjectStore {
        container,
        endpoint,
        material,
        bucket: BUCKET,
        region: REGION,
        access_key_id: ACCESS_KEY_ID,
        secret_access_key: SECRET_ACCESS_KEY,
    })
}

/// A client that trusts the run's authority alone, over TLS 1.3.
fn client(material: &TlsMaterial, endpoint: &str) -> Result<reqwest::Client, HarnessError> {
    let probe = |source| HarnessError::Probe {
        url: endpoint.to_owned(),
        source,
    };
    let certificate = reqwest::Certificate::from_pem(material.ca().as_bytes()).map_err(probe)?;
    reqwest::Client::builder()
        .tls_certs_only([certificate])
        .tls_version_min(reqwest::tls::Version::TLS_1_3)
        .timeout(READINESS_INTERVAL.saturating_mul(8))
        .build()
        .map_err(probe)
}

/// Polls `url` until it answers with success, or the budget runs out.
async fn ready(client: &reqwest::Client, url: &str) -> Result<(), HarnessError> {
    let deadline = std::time::Instant::now().checked_add(READINESS_BUDGET);
    loop {
        // NOTE: no specification governs this: our own design; a refused probe is the expected answer while the gateway starts.
        if let Ok(response) = client.get(url).send().await
            && response.status().is_success()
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

/// Creates [`BUCKET`] with object lock enabled (S3 `CreateBucket`,
/// `x-amz-bucket-object-lock-enabled`).
async fn create_bucket(client: &reqwest::Client, endpoint: &str) -> Result<(), HarnessError> {
    let url = format!("{endpoint}{BUCKET}");
    let refused = || HarnessError::NotReady {
        url: url.clone(),
        budget: READINESS_BUDGET,
    };
    let (mut parts, ()) = http::Request::builder()
        .method(http::Method::PUT)
        .uri(&url)
        .header("x-amz-content-sha256", EMPTY_SHA256)
        .header("x-amz-bucket-object-lock-enabled", "true")
        .body(())
        .map_err(|_unbuildable| refused())?
        .into_parts();
    Signer::new(
        Context::new().with_crypto(RustCryptoProvider::new()),
        StaticCredentialProvider::new(ACCESS_KEY_ID, SECRET_ACCESS_KEY),
        RequestSigner::new("s3", REGION),
    )
    .sign(&mut parts, None)
    .await
    .map_err(|_unsigned| refused())?;
    let request = reqwest::Request::try_from(http::Request::from_parts(parts, Vec::<u8>::new()))
        .map_err(|source| HarnessError::Probe {
            url: url.clone(),
            source,
        })?;
    let response = client
        .execute(request)
        .await
        .map_err(|source| HarnessError::Probe {
            url: url.clone(),
            source,
        })?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(refused())
    }
}
