// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::launch::{cdr_request, ehrbase_request};
use super::{
    CDR, CDR_POSTGRES, CdrKind, CdrOptions, EHRBASE, EHRBASE_POSTGRES, HarnessError, IMAGES,
    POSTGRES, POSTGRES_18, POSTGRES_DB, POSTGRES_ROLE, PinnedImage, TLS_HBA, cdr_kind,
    postgres_release, take_start_lock, tls_entrypoint_with, tls_postgres_request,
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
