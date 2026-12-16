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

/// Crates of signature verification, which only the loaders run.
const SIGNATURE_CRATES: [&str; 5] = [
    "ferrohealth-openpgp-pq",
    "pgp",
    "rsa",
    "aws-lc-rs",
    "aws-lc-sys",
];

/// Returns every package name in the engine's normal dependency tree, on
/// every target and under every feature, as `cargo tree` resolves it.
fn normal_tree() -> Vec<String> {
    let workspace = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let output = std::process::Command::new(env!("CARGO"))
        .args([
            "tree",
            "--locked",
            "--offline",
            "--manifest-path",
            workspace,
            "-p",
            "ferrotask-engine",
            "-e",
            "normal",
            "--target",
            "all",
            "--all-features",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .output()
        .expect("cargo tree runs");
    assert!(
        output.status.success(),
        "cargo tree fails: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("cargo tree writes UTF-8")
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

// NOTE: no specification governs this: our own design; the engine executes admitted definitions and verifies no signature, so its published tree carries no OpenPGP or ML-DSA stack.
#[test]
fn the_core_reaches_no_signature_crate() {
    let tree = normal_tree();
    assert!(
        tree.iter().any(|name| name == "ferrotask-tp"),
        "the tree names the engine's loader dependency: {tree:?}"
    );
    for banned in SIGNATURE_CRATES {
        assert!(
            !tree.iter().any(|name| name == banned),
            "the engine core reaches {banned}"
        );
    }
}
