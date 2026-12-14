// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use ferrotask_testkit::containers::{IMAGES, POSTGRES, POSTGRES_18};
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
