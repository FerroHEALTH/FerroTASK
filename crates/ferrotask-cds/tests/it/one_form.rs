// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One serialised form per value (CDS 3.0.0 draft master12, "Foundation
//! types"): a value of type `Terminology_code` is written as a `CODE_PHRASE`,
//! never with `_type` `Terminology_code`, in every input, parameter and
//! output value of the worked modules and the corpus cases.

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

/// The JSON pointers of every `NAMED_VALUE` or `OUTPUT_VALUE` whose value
/// carries `_type` `Terminology_code`, outside a test case that expects the
/// request refused, which holds a wrong form on purpose.
fn terminology_codes(value: &Value, at: &str, found: &mut Vec<String>) {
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
            if valued && value["value"]["_type"] == "Terminology_code" {
                found.push(format!("{at}/value"));
            }
            for (key, member) in members {
                terminology_codes(member, &format!("{at}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                terminology_codes(item, &format!("{at}/{index}"), found);
            }
        }
        _ => {}
    }
}

#[test]
fn no_value_of_the_examples_or_the_corpus_carries_type_terminology_code() {
    let mut paths = Vec::new();
    files(&root().join("docs/drafts/cds/examples"), &mut paths);
    files(&root().join("conformance/cds-cases/cases"), &mut paths);
    assert!(paths.len() > 10, "the examples and cases are read");
    let mut found = Vec::new();
    for path in paths {
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or(Value::Null);
        let mut here = Vec::new();
        terminology_codes(&document, "", &mut here);
        found.extend(
            here.into_iter()
                .map(|at| format!("{}#{at}", path.display())),
        );
    }
    assert_eq!(Vec::<String>::new(), found);
}
