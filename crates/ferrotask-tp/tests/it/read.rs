// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's own TP cases read onto the `openehr-proc` model, and the
//! refusals of the reader, each with its JSON pointer.

use std::path::Path;

use ferrotask_tp::read::{ReadErrorKind, read_work_plan};

const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/cases");

fn case(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(CASES).join(name)).expect("the case reads")
}

#[test]
fn every_case_reads_and_writes_back_to_the_same_model() {
    let mut names: Vec<_> = std::fs::read_dir(CASES)
        .expect("the cases directory reads")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .into_string()
                .expect("a UTF-8 name")
        })
        .filter(|n| Path::new(n).extension().is_some_and(|e| e == "json"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "the suite has cases");
    for name in names {
        let plan = read_work_plan(&case(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let written = serde_json::to_vec(&plan).expect("the plan writes");
        let again = read_work_plan(&written).unwrap_or_else(|e| panic!("{name} again: {e}"));
        assert_eq!(plan, again, "{name}");
    }
}

/// The case `name` with `member` of the object at `pointer` set to the JSON
/// text `value`, or removed when `value` is `None`.
#[expect(
    clippy::disallowed_types,
    reason = "a test edits a case as the JSON document it is"
)]
fn edited(name: &str, pointer: &str, member: &str, value: Option<&str>) -> Vec<u8> {
    let mut doc: serde_json::Value = serde_json::from_slice(&case(name)).expect("the case is JSON");
    let object = doc
        .pointer_mut(pointer)
        .and_then(serde_json::Value::as_object_mut)
        .expect("an object at the pointer");
    match value {
        Some(text) => {
            object.insert(
                member.to_owned(),
                serde_json::from_str(text).expect("the value is JSON"),
            );
        }
        None => {
            object.remove(member).expect("the member is present");
        }
    }
    serde_json::to_vec(&doc).expect("the case writes")
}

/// Reads `json` and returns the refusal's pointer and message.
fn refusal(json: &[u8]) -> (String, String) {
    let e = read_work_plan(json).expect_err("the reader refuses");
    assert!(matches!(e.kind(), ReadErrorKind::Model(_)), "{e}");
    let source = std::error::Error::source(e.kind())
        .expect("the model error")
        .to_string();
    (e.pointer().to_owned(), source)
}

#[test]
fn an_unknown_member_is_refused_with_its_pointer_at_every_depth() {
    for pointer in [
        "",
        "/calendar",
        "/top_level_plans/0",
        "/top_level_plans/0/definition",
        "/top_level_plans/0/definition/members/0",
        "/top_level_plans/0/definition/members/0/action",
        "/top_level_plans/0/definition/members/1/value",
        "/top_level_plans/0/definition/members/1/members/1/value_constraint",
    ] {
        let json = edited("decision_group.json", pointer, "unknown_member", Some("1"));
        let (at, message) = refusal(&json);
        assert_eq!(at, format!("{pointer}/unknown_member"), "{message}");
        assert!(
            message.contains("unknown field `unknown_member`"),
            "{message}"
        );
    }
}

#[test]
fn an_unknown_member_before_the_discriminator_is_refused_at_its_object() {
    // NOTE: no specification governs this: our own design; `Unknown` sorts before `_type`, so the slot buffers it and the refusal names the member at its object.
    let pointer = "/top_level_plans/0/definition/members/1";
    let json = edited("decision_group.json", pointer, "Unknown", Some("1"));
    let (at, message) = refusal(&json);
    assert_eq!(at, pointer, "{message}");
    assert!(
        message.contains("unknown field `Unknown` on `DECISION_GROUP`"),
        "{message}"
    );
}

#[test]
fn a_missing_required_member_is_refused_at_its_object() {
    let json = edited(
        "decision_group.json",
        "/top_level_plans/0/definition/members/1",
        "value",
        None,
    );
    let (at, message) = refusal(&json);
    assert_eq!(at, "/top_level_plans/0/definition/members/1", "{message}");
    assert!(message.contains("missing field `value`"), "{message}");
}

#[test]
fn a_type_the_slot_does_not_admit_is_refused() {
    let json = edited(
        "decision_group.json",
        "/top_level_plans/0/definition/members/0",
        "_type",
        Some("\"TASK_PLAN\""),
    );
    let (at, _) = refusal(&json);
    assert_eq!(at, "/top_level_plans/0/definition/members/0");
}

#[test]
fn a_document_that_is_not_json_is_refused_as_such() {
    let mut trailing = case("decision_group.json");
    trailing.extend_from_slice(b" trailing");
    for bytes in [b"{".to_vec(), b"not json".to_vec(), trailing] {
        let e = read_work_plan(&bytes).expect_err("the reader refuses");
        assert!(matches!(e.kind(), ReadErrorKind::NotJson(_)), "{e}");
    }
}
