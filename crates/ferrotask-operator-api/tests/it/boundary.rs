// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/// The crate's manifest.
const MANIFEST: &str = include_str!("../../Cargo.toml");

/// The only crates the documents link: their serde form.
const ALLOWED: [&str; 2] = ["serde", "serde_json"];

/// Returns the dependency names of the `[dependencies]` table of `manifest`.
fn normal_dependencies(manifest: &str) -> Vec<String> {
    let mut inside = false;
    let mut found = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[dependencies]";
        } else if inside
            && !line.starts_with('#')
            && let Some((name, _)) = line.split_once(['=', '.'])
        {
            found.push(name.trim().to_owned());
        }
    }
    found
}

// NOTE: docs/architecture.md section 15: the operator console links this crate alone, so it carries serde types and no runtime, database or HTTP crate.
#[test]
fn the_documents_link_serde_and_nothing_else() {
    let dependencies = normal_dependencies(MANIFEST);
    assert!(
        !dependencies.is_empty(),
        "the crate has dependencies to check"
    );
    for dependency in &dependencies {
        assert!(
            ALLOWED.contains(&dependency.as_str()),
            "the operator documents link {dependency}: {dependencies:?}"
        );
    }
}
