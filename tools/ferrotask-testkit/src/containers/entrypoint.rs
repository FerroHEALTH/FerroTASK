// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The shell line and the request that start a TLS-only PostgreSQL in a
//! container.

use testcontainers::core::IntoContainerPort;
use testcontainers::{ContainerRequest, GenericImage, ImageExt};

use crate::containers::{EHRBASE_POSTGRES, POSTGRES_PORT, PinnedImage, postgres_health_check};
use crate::tls::TlsMaterial;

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
pub(crate) const STATEMENT_COUNTS: &str = " -c shared_preload_libraries=pg_stat_statements";

/// Returns the shell line `image` starts with as a TLS-only PostgreSQL.
pub(crate) fn tls_entrypoint(image: PinnedImage) -> String {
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
