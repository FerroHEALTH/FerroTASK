// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::path::{Path, PathBuf};

/// The workspace root, two levels above this crate's manifest.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Returns the manifest of every member under the workspace folder `folder`.
fn manifests(folder: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(Path::new(ROOT).join(folder)) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path().join("Cargo.toml"))
        .filter(|manifest| manifest.is_file())
        .collect();
    found.sort();
    found
}

/// Returns the tables of `manifest` that name `ferrotask-testkit` outside a
/// dev-dependencies table.
fn linking_tables(manifest: &str) -> Vec<String> {
    let mut table = String::new();
    let mut found = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            line.clone_into(&mut table);
        } else if line.starts_with("ferrotask-testkit") && !table.contains("dev-dependencies") {
            found.push(table.clone());
        }
    }
    found
}

#[test]
fn no_shipped_crate_links_the_testkit() {
    let mut checked = 0;
    for manifest in manifests("crates").into_iter().chain(manifests("app")) {
        let text = std::fs::read_to_string(&manifest).unwrap();
        let tables = linking_tables(&text);
        assert!(
            tables.is_empty(),
            "{} links ferrotask-testkit in {tables:?}; take it as a dev-dependency",
            manifest.display()
        );
        checked += 1;
    }
    assert!(checked > 0, "the workspace has shipped crates to check");
}

#[test]
fn the_check_finds_a_normal_dependency() {
    let manifest = "[package]\nname = \"x\"\n\n[dependencies]\nferrotask-testkit = { path = \"../../tools/ferrotask-testkit\" }\n\n[dev-dependencies]\nferrotask-testkit = { path = \"x\" }\n";
    assert_eq!(
        vec!["[dependencies]".to_owned()],
        linking_tables(manifest),
        "a normal dependency is found and a dev-dependency is not"
    );
}
