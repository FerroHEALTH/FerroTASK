// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's crate boundary, read from the graph Cargo resolves: the
//! console links no workspace crate beside `ferrotask-operator-api`, so it
//! never runs the engine, the store or the CDR adapter itself.
//!
//! The walk follows normal and build edges through the whole resolved
//! graph, so a workspace crate reached through a third-party crate counts
//! as well; dev-dependencies link into no shipped artifact and are not
//! followed.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use serde::Deserialize;

/// The console's package name.
const CONSOLE: &str = "ferrotask-console";

/// The workspace crates the console may link.
const ALLOWED: [&str; 1] = ["ferrotask-operator-api"];

/// The part of `cargo metadata` the walk reads.
#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
    resolve: Resolve,
}

/// A package of the graph.
#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
}

/// The resolved graph.
#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

/// A node of the resolved graph.
#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dep>,
}

/// An edge of the resolved graph.
#[derive(Deserialize)]
struct Dep {
    pkg: String,
    dep_kinds: Vec<DepKind>,
}

/// The kind of an edge: `None` for a normal one.
#[derive(Deserialize)]
struct DepKind {
    kind: Option<String>,
}

/// The resolved graph `cargo metadata` answers for the workspace.
#[expect(
    clippy::disallowed_methods,
    reason = "the test runner names the cargo it runs under, which is no configuration"
)]
fn metadata() -> Metadata {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
            manifest,
        ])
        .output()
        .expect("the test step succeeds");
    assert!(output.status.success(), "cargo metadata runs");
    serde_json::from_slice(&output.stdout).expect("cargo metadata reads")
}

/// The workspace crates `root` links through normal and build edges.
fn linked_workspace_crates(metadata: &Metadata, root: &str) -> BTreeSet<String> {
    let names: BTreeMap<&str, &str> = metadata
        .packages
        .iter()
        .map(|package| (package.id.as_str(), package.name.as_str()))
        .collect();
    let edges: BTreeMap<&str, Vec<&str>> = metadata
        .resolve
        .nodes
        .iter()
        .map(|node| {
            let shipped = node
                .deps
                .iter()
                .filter(|dep| {
                    dep.dep_kinds
                        .iter()
                        .any(|kind| kind.kind.as_deref() != Some("dev"))
                })
                .map(|dep| dep.pkg.as_str())
                .collect();
            (node.id.as_str(), shipped)
        })
        .collect();
    let members: BTreeSet<&str> = metadata
        .workspace_members
        .iter()
        .map(String::as_str)
        .collect();
    let mut seen = BTreeSet::new();
    let mut found = BTreeSet::new();
    let mut open: Vec<&str> = metadata
        .packages
        .iter()
        .filter(|package| package.name == root)
        .map(|package| package.id.as_str())
        .collect();
    let start: BTreeSet<&str> = open.iter().copied().collect();
    while let Some(id) = open.pop() {
        if !seen.insert(id) {
            continue;
        }
        if members.contains(id) && !start.contains(id) {
            found.insert(names.get(id).copied().unwrap_or(id).to_owned());
        }
        open.extend(edges.get(id).into_iter().flatten().copied());
    }
    found
}

#[test]
fn the_console_links_the_operator_documents_alone() {
    let metadata = metadata();
    let linked = linked_workspace_crates(&metadata, CONSOLE);
    let allowed: BTreeSet<String> = ALLOWED.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(
        allowed, linked,
        "the console links exactly the operator documents among workspace crates"
    );
}

#[test]
fn the_walk_finds_a_workspace_crate_reached_through_another() {
    let metadata = metadata();
    let linked = linked_workspace_crates(&metadata, "ferrotask-server");
    assert!(
        linked.contains("ferrotask-engine") && linked.contains("ferrotask-store"),
        "the walk sees the server's workspace crates: {linked:?}"
    );
}
