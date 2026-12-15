// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The request that starts a pinned PostgreSQL as a TLS-only server, its
//! shell line and its health check.

use super::{EHRBASE_POSTGRES, POSTGRES, POSTGRES_18, POSTGRES_PORT, PinnedImage};
use crate::tls::TlsMaterial;
use std::time::Duration;
use testcontainers::core::{Healthcheck, IntoContainerPort};
use testcontainers::{ContainerRequest, GenericImage, ImageExt};

/// How often a container's own health check runs, and its per-run budget.
const HEALTH_INTERVAL: Duration = Duration::from_secs(1);

/// How many consecutive health-check failures make a container unhealthy.
const HEALTH_RETRIES: u32 = 60;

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

/// The key exchange a PostgreSQL 18 or later offers, the hybrid
/// X25519MLKEM768 first and X25519 and P-256 for a client without it (RFC
/// 10024; docs/architecture.md section 26.3), and the statement counter the
/// perf gate reads (`pg_stat_statements`). EHRbase's PostgreSQL 16 has no
/// `ssl_groups`, so it keeps its OpenSSL defaults and runs without either.
const HYBRID_GROUPS: &str = " -c ssl_groups=X25519MLKEM768:X25519:prime256v1 \
                             -c shared_preload_libraries=pg_stat_statements";

/// Loads `pg_stat_statements`, whose counts the statement gates read.
const STATEMENTS: &str = " -c shared_preload_libraries=pg_stat_statements";

/// Returns the shell line `image` starts with as a TLS-only PostgreSQL
/// under `hba`, running `prepare` before the server starts and passing it
/// the `settings` flags.
pub(crate) fn tls_entrypoint_with(
    image: PinnedImage,
    hba: &str,
    prepare: &str,
    settings: &str,
) -> String {
    let (groups, statements) = match image {
        EHRBASE_POSTGRES => ("", ""),
        POSTGRES | POSTGRES_18 => (HYBRID_GROUPS, STATEMENTS),
        _ => (HYBRID_GROUPS, ""),
    };
    format!(
        "{TLS_FILES}printf '{hba}' > /run/ferrotask-tls/pg_hba.conf; \
         chown postgres:postgres /run/ferrotask-tls/pg_hba.conf; {prepare}{TLS_SERVER}{groups}{statements}{settings}"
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
        .with_cmd(["-c".to_owned(), tls_entrypoint_with(image, TLS_HBA, "", "")])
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

#[cfg(test)]
mod tests {
    use super::{TLS_HBA, tls_entrypoint_with, tls_postgres_request};
    use crate::containers::{
        CDR_POSTGRES, EHRBASE_POSTGRES, POSTGRES, POSTGRES_18, POSTGRES_DB, POSTGRES_ROLE,
    };
    use crate::tls::TlsMaterial;
    use testcontainers::Image;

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

    #[test]
    fn only_a_postgresql_without_ssl_groups_keeps_its_default_key_exchange() {
        for image in [POSTGRES, POSTGRES_18, CDR_POSTGRES] {
            assert!(
                tls_entrypoint_with(image, TLS_HBA, "", "").contains("ssl_groups=X25519MLKEM768:"),
                "{} offers the hybrid key exchange first",
                image.reference()
            );
        }
        let ehrbase = tls_entrypoint_with(EHRBASE_POSTGRES, TLS_HBA, "", "");
        assert!(
            !ehrbase.contains("ssl_groups"),
            "PostgreSQL 16 has no ssl_groups"
        );
        assert!(ehrbase.contains("ssl_min_protocol_version=TLSv1.3"));
    }
}
