// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The walk over the canonical JSON of a definition, for a reader that looks
//! for objects of a class wherever the definition holds them.

/// Hands each object of `value` to `visit`, with its JSON Pointer below
/// `path`, an object before the objects in it.
#[expect(
    clippy::disallowed_types,
    reason = "the definition's canonical JSON, the wire seam its parts are read from"
)]
pub fn each_object<F>(value: &serde_json::Value, path: &str, visit: &mut F)
where
    F: FnMut(&str, &serde_json::Value),
{
    match value {
        serde_json::Value::Object(fields) => {
            visit(path, value);
            for (name, member) in fields {
                each_object(member, &format!("{path}/{name}"), visit);
            }
        }
        serde_json::Value::Array(values) => {
            for (index, member) in values.iter().enumerate() {
                each_object(member, &format!("{path}/{index}"), visit);
            }
        }
        _ => {}
    }
}
