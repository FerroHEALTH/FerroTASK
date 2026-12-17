// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Reading a module's JSON form onto the generated `openehr-cds` draft model
//! (CDS 3.0.0 draft, master12, JSON form), with the checks of `L-JSON-MEMBER`
//! and `L-JSON-SHAPE`.
//!
//! The generated codec reads the members of each class and refuses an
//! unknown one, a wrong `_type`, a repeated one and a value of the wrong
//! shape. master12 fixes one serialised form per value, so what the codec
//! writes back from the model must equal the input: a member the input
//! holds that the writer omits is a `null` or an empty list, and a `_type`
//! the writer adds is one the input lacked.

use ferrotask_tp::terminology_code::CLASS;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

use crate::refusal::{Findings, LoadCode, pointer};

/// A module read onto the model, with the JSON form it was read from.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam the codec reads (master12)"
)]
#[derive(Debug)]
pub(crate) struct Read {
    /// The module.
    pub(crate) module: DecisionModule,
    /// The JSON form, equal to what the codec writes from `module`.
    pub(crate) form: serde_json::Value,
}

/// Reads `text` onto the model, or records why it cannot be read.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam the codec reads (master12)"
)]
pub(crate) fn read(text: &str, findings: &mut Findings) -> Option<Read> {
    let form: serde_json::Value = match serde_json::from_str(text) {
        Ok(form) => form,
        Err(error) => {
            findings.refuse(
                LoadCode::JsonShape,
                "",
                format!("the module is no JSON document: {error}"),
            );
            return None;
        }
    };
    let deserializer = &mut serde_json::Deserializer::from_str(text);
    let module: DecisionModule = match serde_path_to_error::deserialize(deserializer) {
        Ok(module) => module,
        Err(error) => {
            let message = error.inner().to_string();
            let at = member(json_pointer(error.path()), &message);
            let code = classify(&form, &at, &message);
            findings.refuse(code, at, message);
            return None;
        }
    };
    let written = match serde_json::to_value(&module) {
        Ok(written) => written,
        Err(error) => {
            findings.refuse(
                LoadCode::JsonShape,
                "",
                format!("the module does not write back: {error}"),
            );
            return None;
        }
    };
    compare(&form, &written, "", findings);
    codes(&form, "", findings);
    findings.is_clean().then_some(Read { module, form })
}

/// Returns the pointer of the member a codec refusal at `at` concerns: for
/// a missing member, serde names the object that lacks it, so the member's
/// name is appended (master13, Load refusals: the pointer of the member).
fn member(at: String, message: &str) -> String {
    // NOTE: serde reports a missing member only in its message, in the fixed form "missing field `name`".
    match message
        .strip_prefix("missing field `")
        .and_then(|rest| rest.split_once('`'))
    {
        Some((name, _)) => pointer(&at, name),
        None => at,
    }
}

/// Chooses the code of a refusal the codec reported at `at`.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam the codec reads (master12)"
)]
fn classify(form: &serde_json::Value, at: &str, message: &str) -> LoadCode {
    // NOTE: serde reports only a message, so the codec's unknown-member and
    // wrong-`_type` refusals of master12 (Members, `_type` everywhere) are told
    // apart by its fixed wording and the value at the pointer.
    let null = form.pointer(at).is_some_and(serde_json::Value::is_null);
    let empty = form
        .pointer(at)
        .is_some_and(|value| value.as_array().is_some_and(Vec::is_empty));
    if null
        || empty
        || at.ends_with("/_type")
        || message.starts_with("unknown field")
        || message.starts_with("duplicate field")
        || message.contains("_type")
    {
        LoadCode::JsonMember
    } else {
        LoadCode::JsonShape
    }
}

/// Compares the input with what the codec writes, recording each place they
/// differ.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam the codec reads (master12)"
)]
fn compare(
    input: &serde_json::Value,
    written: &serde_json::Value,
    at: &str,
    findings: &mut Findings,
) {
    match (input, written) {
        (serde_json::Value::Object(given), serde_json::Value::Object(canonical)) => {
            for (key, value) in given {
                let here = pointer(at, key);
                match canonical.get(key) {
                    Some(other) => compare(value, other, &here, findings),
                    None if value.is_null() => {
                        findings.refuse(LoadCode::JsonMember, here, "a member is `null`");
                    }
                    None if value.as_array().is_some_and(Vec::is_empty) => {
                        findings.refuse(LoadCode::JsonMember, here, "a list member is empty");
                    }
                    None => findings.refuse(
                        LoadCode::JsonShape,
                        here,
                        "the member has no serialised form",
                    ),
                }
            }
            for key in canonical.keys().filter(|key| !given.contains_key(*key)) {
                let code = if key == "_type" {
                    LoadCode::JsonMember
                } else {
                    LoadCode::JsonShape
                };
                findings.refuse(code, pointer(at, key), "the member is missing");
            }
        }
        (serde_json::Value::Array(given), serde_json::Value::Array(canonical))
            if given.len() == canonical.len() =>
        {
            for (index, (value, other)) in given.iter().zip(canonical).enumerate() {
                compare(value, other, &pointer(at, index), findings);
            }
        }
        _ if input == written => {}
        _ => findings.refuse(
            LoadCode::JsonShape,
            at,
            "the value is not in its serialised form",
        ),
    }
}

/// Records `L-JSON-SHAPE` at each `Terminology_code` of the form that
/// breaks a rule of its one form its class does not hold: a terminology
/// name with white space or a version part, or a `uri` that is no RFC 3986
/// URI (master12, "Terminology codes" and "URIs").
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam the codec reads (master12)"
)]
fn codes(form: &serde_json::Value, at: &str, findings: &mut Findings) {
    match form {
        serde_json::Value::Object(members) => {
            if members.get("_type").and_then(serde_json::Value::as_str) == Some(CLASS)
                && let Err(fault) = ferrotask_tp::terminology_code::read(form)
            {
                findings.refuse(LoadCode::JsonShape, at, fault.to_string());
                return;
            }
            for (key, member) in members {
                codes(member, &pointer(at, key), findings);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                codes(item, &pointer(at, index), findings);
            }
        }
        _ => {}
    }
}

/// Turns a `serde_path_to_error` path into a JSON pointer.
fn json_pointer(path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;
    path.iter()
        .fold(String::new(), |at, segment| match segment {
            Segment::Seq { index } => pointer(&at, index),
            Segment::Map { key } => pointer(&at, key),
            Segment::Enum { variant } => pointer(&at, variant),
            Segment::Unknown => at,
        })
}
