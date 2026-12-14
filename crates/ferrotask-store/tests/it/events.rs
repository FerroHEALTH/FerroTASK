// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Synthetic PROC 2.0.0 history events for the store's suite, written as
//! canonical JSON and read through the generated classes. Every id is
//! synthetic and no event holds a clinical value.

use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::json;
use uuid::Uuid;

/// The instant every synthetic event takes effect at.
pub(crate) const TIME: &str = "2026-12-11T09:30:00Z";

/// The canonical JSON of a `HIER_OBJECT_ID`.
#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
pub(crate) fn id(value: Uuid) -> serde_json::Value {
    json!({"_type": "HIER_OBJECT_ID", "value": value.to_string()})
}

/// An event of `class` at `sequence`, from the engine's own rule, with
/// `fields` beside the header.
#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
pub(crate) fn event(class: &str, sequence: i64, fields: &serde_json::Value) -> ExecutionEvent {
    let mut body = json!({
        "_type": class,
        "sequence": sequence,
        "time": {"_type": "Iso8601_date_time", "value": TIME},
        "source": "system"
    });
    for (key, value) in fields.as_object().unwrap() {
        body[key] = value.clone();
    }
    serde_json::from_value(body).unwrap()
}

/// A task execution's move by `verb` into `to`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn moved(sequence: i64, item: Uuid, verb: &str, to: &str) -> ExecutionEvent {
    event(
        "TASK_TRANSITION_EVENT",
        sequence,
        &json!({
            "target": id(item), "transition": verb,
            "change": {"_type": "TASK_EXECUTION", "state": to}
        }),
    )
}

/// A status change of the execution `target` into `to`, naming the
/// execution that replaces it when given.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn status(
    sequence: i64,
    target: Uuid,
    to: &str,
    related: Option<Uuid>,
) -> ExecutionEvent {
    let mut change = json!({"_type": "WORK_PLAN_EXECUTION", "status": to});
    if let Some(related) = related {
        change["replaced_by"] = id(related);
    }
    event(
        "RECORD_EVENT",
        sequence,
        &json!({"target": id(target), "change": change}),
    )
}

/// The creation of the work plan execution `target` for the EHR `ehr`,
/// in place of `replaces` when given; it names the subject.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn created(
    sequence: i64,
    target: Uuid,
    ehr: &str,
    replaces: Option<Uuid>,
) -> ExecutionEvent {
    let mut change = json!({
        "_type": "WORK_PLAN_EXECUTION",
        "uid": id(target),
        "status": "planned",
        "definition": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"},
        "subject_kind": "individual",
        "subject": {"_type": "PARTY_SELF"},
        "ehr_id": {"_type": "HIER_OBJECT_ID", "value": ehr},
        "time_zone": "Europe/Amsterdam"
    });
    if let Some(replaces) = replaces {
        change["replaces"] = id(replaces);
    }
    event(
        "RECORD_EVENT",
        sequence,
        &json!({"target": id(target), "change": change}),
    )
}

/// A set of the context value of `variable`, read from no entry, never
/// holding the value.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn context(sequence: i64, variable: &str) -> ExecutionEvent {
    event(
        "RECORD_EVENT",
        sequence,
        &json!({
            "target": {"_type": "HIER_OBJECT_ID",
                "value": format!("6f1c2d3e-0000-4000-8000-000000000001::{variable}")},
            "change": {"_type": "CONTEXT_VALUE", "variable": variable, "state": "present"},
            "cleared": ["source"]
        }),
    )
}
