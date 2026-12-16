// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/// The crate's manifest.
const MANIFEST: &str = include_str!("../../Cargo.toml");

/// The only crates the documents link: their serde form, the path of a
/// settings field that does not read, and the JWS algorithm type.
const ALLOWED: [&str; 4] = [
    "serde",
    "serde_json",
    "serde_path_to_error",
    "ferrohealth-smart",
];

/// The one form `ferrohealth-smart` is linked in: its `jws-algorithm`
/// feature alone, over the workspace entry that turns the default features
/// off.
const SMART: &str = r#"ferrohealth-smart = { workspace = true, features = ["jws-algorithm"] }"#;

/// Returns the lines of the `[dependencies]` table of `manifest`, comments
/// left out.
fn normal_dependency_lines(manifest: &str) -> Vec<&str> {
    let mut inside = false;
    let mut found = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[dependencies]";
        } else if inside && !line.starts_with('#') && !line.is_empty() {
            found.push(line);
        }
    }
    found
}

/// Returns the dependency names of the `[dependencies]` table of `manifest`.
fn normal_dependencies(manifest: &str) -> Vec<String> {
    normal_dependency_lines(manifest)
        .into_iter()
        .filter_map(|line| line.split_once(['=', '.']))
        .map(|(name, _)| name.trim().to_owned())
        .collect()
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

// NOTE: docs/architecture.md section 15: ferrohealth-smart's jws-algorithm feature links serde alone, its resource server stays out.
#[test]
fn the_jws_algorithm_type_comes_without_the_resource_server() {
    let smart: Vec<&str> = normal_dependency_lines(MANIFEST)
        .into_iter()
        .filter(|line| line.starts_with("ferrohealth-smart"))
        .collect();
    assert_eq!(vec![SMART], smart, "ferrohealth-smart's one linked form");
    let workspace = include_str!("../../../../Cargo.toml");
    assert!(
        workspace
            .lines()
            .any(|line| line.starts_with("ferrohealth-smart = ")
                && line.contains("default-features = false")),
        "the workspace entry turns ferrohealth-smart's default features off"
    );
}
