// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/// The engine's manifest.
const MANIFEST: &str = include_str!("../../Cargo.toml");

/// Crates that would give the core an async runtime, a database client or an
/// HTTP stack.
const BANNED: [&str; 8] = [
    "tokio",
    "reqwest",
    "hyper",
    "axum",
    "sqlx",
    "http",
    "ferrobridge-term",
    "wiremock",
];

/// Returns the dependency names of the `[dependencies]` table of `manifest`.
fn normal_dependencies(manifest: &str) -> Vec<String> {
    let mut inside = false;
    let mut found = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[dependencies]";
        } else if inside && let Some((name, _)) = line.split_once(['=', '.']) {
            found.push(name.trim().to_owned());
        }
    }
    found
}

// NOTE: docs/architecture.md section 15 holds the engine core to no I/O, which this
// manifest check keeps.
#[test]
fn the_core_links_no_runtime_database_or_http_crate() {
    let dependencies = normal_dependencies(MANIFEST);
    assert!(
        !dependencies.is_empty(),
        "the engine has dependencies to check"
    );
    for banned in BANNED {
        assert!(
            !dependencies.iter().any(|name| name == banned),
            "the engine core links {banned}: {dependencies:?}"
        );
    }
}
