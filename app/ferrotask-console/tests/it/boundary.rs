// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console links `ferrotask-operator-api` alone among the workspace's
//! crates, so it never runs the engine, the store or the CDR adapter
//! (`docs/architecture.md` section 12).

/// The workspace crates the console may name in its manifest.
const ALLOWED: [&str; 1] = ["ferrotask-operator-api"];

#[test]
fn the_console_links_no_workspace_crate_but_the_operator_api() {
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .expect("the manifest reads");
    let named: Vec<&str> = manifest
        .lines()
        .filter_map(|line| line.split(['=', ' ', '.']).next())
        .filter(|name| name.starts_with("ferrotask-") && *name != "ferrotask-console")
        .collect();
    assert!(!named.is_empty(), "the console names the operator API");
    for name in named {
        assert!(ALLOWED.contains(&name), "the console links {name}");
    }
}
