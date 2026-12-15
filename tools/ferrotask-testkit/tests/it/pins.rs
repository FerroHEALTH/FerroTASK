// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use ferrotask_testkit::containers::{IMAGES, POSTGRES, POSTGRES_18, PinnedImage};
use ferrotask_testkit::pins::matrix_pin;

#[test]
fn every_image_is_pinned_in_the_matrix_by_its_digest() {
    for image in IMAGES {
        let pin = matrix_pin(image.item).unwrap();
        assert_eq!(
            image.reference(),
            pin,
            "{} drifted from docs/VERSIONS.md",
            image.item
        );
    }
}

#[test]
fn the_harness_starts_no_image_outside_the_pinned_set() {
    let sources = [
        include_str!("../../src/containers/mod.rs"),
        include_str!("../../src/containers/cdr.rs"),
        include_str!("../../src/containers/launch.rs"),
        include_str!("../../src/containers/runtime.rs"),
        include_str!("../../src/containers/tls_postgres.rs"),
    ];
    assert_eq!(
        1,
        sources
            .iter()
            .map(|source| source.matches("GenericImage::new(").count())
            .sum::<usize>(),
        "every image is built by PinnedImage::image alone"
    );
}

#[test]
fn the_store_images_are_postgresql_19_and_18() {
    assert!(
        POSTGRES.tag.starts_with("19."),
        "the default store is PostgreSQL 19, got {}",
        POSTGRES.tag
    );
    assert!(
        POSTGRES_18.tag.starts_with("18."),
        "the oldest store is PostgreSQL 18, got {}",
        POSTGRES_18.tag
    );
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
