// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The start of a CDR container, the reference CDR or EHRbase, with its
//! database beside it.

use super::runtime::start;
use super::tls_postgres::tls_postgres_request;
use super::{
    CDR, CDR_API_PATH, CDR_DATABASE_CA, CDR_DATABASE_ROLE, CDR_EXTENSIONS_PATH, CDR_GRANTS_ALLOWED,
    CDR_PORT, CDR_POSTGRES, Cdr, CdrKind, CdrOptions, EHRBASE, EHRBASE_API_PATH, EHRBASE_DATABASE,
    EHRBASE_DATABASE_CA, EHRBASE_DATABASE_ROLE, EHRBASE_POSTGRES, HarnessError, LOGIN_ISSUER,
    POSTGRES_PORT, SEQUENCE, await_readiness, container_error,
};
use crate::issuer::{AUDIENCE, ISSUER};
use crate::tls::TlsMaterial;
use std::sync::atomic::Ordering;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::{ContainerAsync, ContainerRequest, GenericImage, ImageExt};

/// Returns a suffix no other network or container name of this harness
/// carries: the process id and a sequence number.
pub(crate) fn unique_suffix() -> String {
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{}-{sequence}", std::process::id())
}

/// The network and the database container name of one started CDR, unique
/// to this harness.
pub(super) fn cdr_names(kind: CdrKind) -> (String, String) {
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
    await_readiness(&format!("{origin}/health/readiness"), None).await?;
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
pub(super) async fn origin(
    server: &ContainerAsync<GenericImage>,
    tls: bool,
) -> Result<String, HarnessError> {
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
    await_readiness(&format!("{base_url}/definition/template/adl1.4"), None).await?;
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
pub(super) fn ehrbase_request(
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
pub(super) fn cdr_database_url(database_name: &str) -> String {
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
pub(super) fn cdr_request(
    database_name: &str,
    network: &str,
    material: &TlsMaterial,
    options: CdrOptions,
) -> ContainerRequest<GenericImage> {
    let request = CDR
        .image()
        .with_exposed_port(CDR_PORT.tcp())
        .with_network(network.to_owned())
        .with_copy_to(CDR_DATABASE_CA, material.ca().as_bytes().to_vec())
        .with_env_var("FERROEHR__DATABASE__URL", cdr_database_url(database_name))
        .with_env_var("FERROEHR__DEPLOYMENT__PROFILE", "sandbox")
        .with_env_var("FERROEHR__AUTH__ENABLED", "false")
        .with_env_var("FERROEHR__RECORD__SUBJECT_INDEX", "local")
        .with_env_var("FERROEHR__USAGE_REPORT__ENABLED", "false")
        .with_env_var("FERROEHR__AUTHZ__GRANTS__ALLOWED", CDR_GRANTS_ALLOWED)
        .with_env_var("FERROEHR__API__ADMIN", options.admin.to_string());
    if !options.people {
        return request;
    }
    // The CDR fills its party index under the login issuers it lists and
    // refuses a start under others, so they stand from the first start on.
    request
        .with_env_var("FERROEHR__AUTH__ISSUER__E2E__ISSUER", ISSUER)
        .with_env_var("FERROEHR__AUTH__ISSUER__E2E__AUDIENCE", AUDIENCE)
        .with_env_var("FERROEHR__AUTH__ISSUER__E2E__ALGORITHMS", "ML-DSA-65")
        .with_env_var(
            "FERROEHR__AUTH__ISSUER__E2E__PARTY__IDENTIFIER_ISSUER",
            LOGIN_ISSUER,
        )
        .with_env_var(
            "FERROEHR__AUTH__ISSUER__E2E__PARTY__IDENTIFIER_TYPE",
            "login",
        )
}

#[cfg(test)]
mod tests {
    use super::{cdr_request, ehrbase_request};
    use crate::containers::{CDR, CdrOptions, EHRBASE};
    use crate::tls::TlsMaterial;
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
    fn the_cdr_verifies_its_database_and_sends_no_usage_report() {
        let material = TlsMaterial::generate(&["db"]).unwrap();
        let request = cdr_request("db", "net", &material, CdrOptions::default());
        assert_eq!(
            CDR.selection(),
            request.image().image_selection(),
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
        let admin = cdr_request(
            "db",
            "net",
            &material,
            CdrOptions {
                admin: true,
                ..CdrOptions::default()
            },
        );
        assert_eq!(Some("true".to_owned()), env(&admin, "FERROEHR__API__ADMIN"));
    }

    #[test]
    fn ehrbase_verifies_its_database_and_runs_without_authentication() {
        let material = TlsMaterial::generate(&["db"]).unwrap();
        let request = ehrbase_request("db", "net", &material);
        assert_eq!(
            EHRBASE.selection(),
            request.image().image_selection(),
            "the request must resolve the image by digest"
        );
        let url = env(&request, "DB_URL").unwrap();
        assert!(
            url.starts_with("jdbc:postgresql://db:5432/ehrbase?sslmode=verify-full&sslrootcert="),
            "EHRbase verifies its database, got {url}"
        );
        assert_eq!(Some("NONE".to_owned()), env(&request, "SECURITY_AUTHTYPE"));
    }
}
