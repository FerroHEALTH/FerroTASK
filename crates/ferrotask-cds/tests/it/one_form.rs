// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One serialised form per value (CDS 3.0.0 draft master12): a value of type
//! `Terminology_code` is the BASE foundation type, never the RM
//! `CODE_PHRASE`, in every input, parameter and output value of the worked
//! modules and the corpus cases.

#![expect(
    clippy::disallowed_types,
    reason = "the modules and cases are read as their JSON form"
)]

use std::path::{Path, PathBuf};

use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every JSON file under `dir`, recursively, in sorted order.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "json") {
            out.push(path);
        }
    }
}

/// The JSON pointers of every `NAMED_VALUE` or `OUTPUT_VALUE` whose value is
/// a `CODE_PHRASE`, outside a test case that expects the request refused,
/// which holds the wrong form on purpose.
fn code_phrases(value: &Value, at: &str, found: &mut Vec<String>) {
    match value {
        Value::Object(members) => {
            if members.get("_type").and_then(Value::as_str) == Some("TEST_CASE")
                && members.contains_key("expected_refusal")
            {
                return;
            }
            let valued = matches!(
                members.get("_type").and_then(Value::as_str),
                Some("NAMED_VALUE" | "OUTPUT_VALUE")
            );
            if valued && value["value"]["_type"] == "CODE_PHRASE" {
                found.push(format!("{at}/value"));
            }
            for (key, member) in members {
                code_phrases(member, &format!("{at}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                code_phrases(item, &format!("{at}/{index}"), found);
            }
        }
        _ => {}
    }
}

#[test]
fn no_value_of_the_examples_or_the_corpus_is_a_code_phrase() {
    let mut paths = Vec::new();
    files(&root().join("docs/drafts/cds/examples"), &mut paths);
    files(&root().join("conformance/cds-cases/cases"), &mut paths);
    assert!(paths.len() > 10, "the examples and cases are read");
    let mut found = Vec::new();
    for path in paths {
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or(Value::Null);
        let mut here = Vec::new();
        code_phrases(&document, "", &mut here);
        found.extend(
            here.into_iter()
                .map(|at| format!("{}#{at}", path.display())),
        );
    }
    assert_eq!(Vec::<String>::new(), found);
}
