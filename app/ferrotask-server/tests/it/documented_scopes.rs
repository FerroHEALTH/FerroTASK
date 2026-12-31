// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scopes `docs/deployment.md` names for FerroTASK's client, one row
//! per background call.
//!
//! The token endpoint of the end-to-end cases grants a request only when a
//! row of the page names exactly the scopes it asks for, so a scope taken
//! from the page, or added to a lane, alone turns a case red. No
//! specification governs the page's form: our own design.

use std::collections::BTreeSet;

use ferrotask_engine::cdr::{QUERY_NAMESPACE, QUERY_VERSION, Query};
use ferrotask_engine::change;
use ferrotask_server::commit::CommitLane;
use ferrotask_server::recovery;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/deployment.md"
));

/// The head of the page's table of background calls.
const HEAD: &str = "| The call | The scope it asks for |\n|---|---|\n";

/// The rows of the page's table: each call with the scopes it names.
fn rows() -> Vec<(&'static str, Vec<&'static str>)> {
    let (_, table) = PAGE.split_once(HEAD).unwrap();
    table
        .lines()
        .map_while(|line| line.strip_prefix("| ")?.strip_suffix(" |"))
        .map(|row| {
            let (call, scopes) = row.split_once(" | ").unwrap();
            (call, scopes.split('`').skip(1).step_by(2).collect())
        })
        .collect()
}

/// The name of a data requirement's query, invented.
pub(crate) fn requirement() -> Query {
    Query::new(
        format!("{QUERY_NAMESPACE}::{}", "07".repeat(32)),
        QUERY_VERSION,
    )
}

/// Whether `asked` is the scope the page writes as `named`: `<name>` stands
/// for one stored query in FerroTASK's namespace, however the code names it,
/// and `<template>` for one template id.
fn names(named: &str, asked: &str) -> bool {
    let Some((before, rest)) = named.split_once('<') else {
        return named == asked;
    };
    let (placeholder, after) = rest.split_once('>').unwrap();
    let id = asked
        .strip_prefix(before)
        .and_then(|asked| asked.strip_suffix(after));
    id.is_some_and(|id| match placeholder {
        "name" => id
            .strip_prefix(QUERY_NAMESPACE)
            .and_then(|id| id.strip_prefix("::"))
            .is_some_and(|name| !name.is_empty() && !name.contains('*')),
        "template" => !id.is_empty() && id != "*",
        other => panic!("the page writes a placeholder no case knows: {other}"),
    })
}

/// Returns the call whose row names exactly the scopes in `scope`, a scope
/// parameter (RFC 6749 §3.3): each one asked is named, and each one named
/// is asked.
pub(crate) fn call(scope: &str) -> Option<&'static str> {
    let asked: Vec<&str> = scope.split(' ').collect();
    rows()
        .into_iter()
        .find(|(_, named)| {
            asked
                .iter()
                .all(|asked| named.iter().any(|named| names(named, asked)))
                && named
                    .iter()
                    .all(|named| asked.iter().any(|asked| names(named, asked)))
        })
        .map(|(call, _)| call)
}

#[test]
fn the_page_names_the_scopes_of_each_background_call_and_no_other() {
    let templates: BTreeSet<String> = ["a.v1", "b.v1"].map(str::to_owned).into();
    let requirement = requirement();
    let read = "system/composition-a.v1.r system/composition-b.v1.r";
    let asked = [
        "__ferroehr.outbox".to_owned(),
        requirement.system_scope("cr"),
        format!("{} {read}", requirement.system_scope("s")),
        read.to_owned(),
        "system/template-a.v1.r".to_owned(),
        "system/composition-*.r".to_owned(),
        CommitLane::scopes(&templates),
        change::poll::scopes(&templates),
    ];
    let named: Vec<Option<&str>> = asked.iter().map(|scope| call(scope)).collect();
    let page: Vec<Option<&str>> = rows().into_iter().map(|(call, _)| Some(call)).collect();
    assert_eq!(page, named, "the rows in order, each asked by one call");
    assert_eq!(
        page.last().copied().flatten(),
        call(&recovery::scopes(&templates)),
        "the read after a restore shares the poll's row"
    );
}

#[test]
fn a_scope_the_page_names_for_no_call_matches_none() {
    let requirement = requirement();
    for scope in [
        "",
        "system/*.crs",
        "system/composition-*.crud",
        "system/composition-*.c",
        "system/template-*.r",
        "system/aql-eu.ferrotask::*.cr",
        "system/aql-org.example::other.cr",
        &format!("{} system/composition-*.r", requirement.system_scope("s")),
        &format!("{} __ferroehr.outbox", requirement.system_scope("cr")),
    ] {
        assert_eq!(None, call(scope), "{scope}");
    }
}
