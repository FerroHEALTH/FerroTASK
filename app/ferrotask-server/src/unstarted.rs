// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The parts of a work plan this server does not carry out yet.
//!
//! The PROC 2.0.0 draft has the engine start a `DECISION_TASK`, a
//! `SUB_PLAN_TASK` and a `HAND_OFF_TASK` itself and fill a variable by a
//! `DECISION_CALL`. The server does none of these, so such a task stays
//! `available` and such a variable keeps no value. `ferrotask artefact
//! check` and a deployment name each one, so that nobody learns it from a
//! plan that waits.

use std::fmt;

/// The task classes no lane starts.
const TASKS: [&str; 3] = ["DECISION_TASK", "SUB_PLAN_TASK", "HAND_OFF_TASK"];

/// One part of a work plan the server does not carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unstarted {
    /// Its JSON pointer in the definition.
    pub path: String,
    /// Its class: a task's, or `EXTERNAL_VARIABLE`.
    pub class: String,
}

impl fmt::Display for Unstarted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if TASKS.contains(&self.class.as_str()) {
            write!(
                f,
                "the {} at {} is not started by this version and stays available until a person acts on it",
                self.class, self.path
            )
        } else {
            write!(
                f,
                "the {} at {} is filled by a DECISION_CALL, which this version does not make: it keeps no value",
                self.class, self.path
            )
        }
    }
}

/// Returns the parts of the definition `document` the server does not carry
/// out, in document order.
///
/// # Errors
///
/// Returns the failure of a document that is no JSON.
// TODO(#1492): a class leaves this list when its lane starts it.
#[expect(
    clippy::disallowed_types,
    reason = "the definition's canonical JSON, the wire seam the tasks are read from"
)]
pub fn unstarted(document: &[u8]) -> Result<Vec<Unstarted>, serde_json::Error> {
    fn walk(value: &serde_json::Value, path: &str, found: &mut Vec<Unstarted>) {
        match value {
            serde_json::Value::Object(fields) => {
                let class = |pointer: &str| {
                    value
                        .pointer(pointer)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                };
                let own = class("/_type");
                if TASKS.contains(&own)
                    || (own == "EXTERNAL_VARIABLE"
                        && class("/populating_call/_type") == "DECISION_CALL")
                {
                    found.push(Unstarted {
                        path: path.to_owned(),
                        class: own.to_owned(),
                    });
                }
                for (name, member) in fields {
                    walk(member, &format!("{path}/{name}"), found);
                }
            }
            serde_json::Value::Array(values) => {
                for (index, member) in values.iter().enumerate() {
                    walk(member, &format!("{path}/{index}"), found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(&serde_json::from_slice(document)?, "", &mut found);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::unstarted;

    #[test]
    fn each_part_no_lane_carries_out_is_named_with_its_place() {
        let plan = br#"{"_type":"WORK_PLAN",
            "context":[
                {"_type":"EXTERNAL_VARIABLE","populating_call":{"_type":"DECISION_CALL"}},
                {"_type":"EXTERNAL_VARIABLE","populating_call":{"_type":"QUERY_CALL"}}],
            "items":[
                {"_type":"PERFORMABLE_TASK"},
                {"_type":"TASK_GROUP","members":[{"_type":"DECISION_TASK"},{"_type":"SUB_PLAN_TASK"}]},
                {"_type":"HAND_OFF_TASK"}]}"#;
        let found: Vec<(String, String)> = unstarted(plan)
            .unwrap()
            .into_iter()
            .map(|part| (part.path, part.class))
            .collect();
        let expected = [
            ("/context/0", "EXTERNAL_VARIABLE"),
            ("/items/1/members/0", "DECISION_TASK"),
            ("/items/1/members/1", "SUB_PLAN_TASK"),
            ("/items/2", "HAND_OFF_TASK"),
        ]
        .map(|(path, class)| (path.to_owned(), class.to_owned()));
        assert_eq!(expected.to_vec(), found);
    }

    #[test]
    fn a_plan_of_a_person_s_tasks_names_nothing() {
        let plan = br#"{"_type":"WORK_PLAN","items":[{"_type":"PERFORMABLE_TASK"}]}"#;
        assert!(unstarted(plan).unwrap().is_empty());
    }
}
