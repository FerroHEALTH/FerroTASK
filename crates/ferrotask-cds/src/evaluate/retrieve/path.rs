// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An RM path read over a composition's canonical JSON: its segments, the
//! nodes it reaches and the element at its end.

use super::ENTRY_CLASSES;
use crate::evaluate::value::{State, rm_object};
use openehr_lang::v1_1::el::value::ElValue;
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
use serde_json::Value;

/// Collects the entries under a composition's `content` and the sections'
/// `items`, in depth-first order.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(super) fn collect_entries(mut node: Value, out: &mut Vec<Value>) {
    for member in ["content", "items"] {
        let Some(Value::Array(children)) = node.get_mut(member).map(Value::take) else {
            continue;
        };
        for child in children {
            let class = child
                .get("_type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if ENTRY_CLASSES.contains(&class) {
                out.push(child);
            } else {
                collect_entries(child, out);
            }
        }
    }
}

/// One segment of an archetype path: an attribute and the node id of its
/// predicate.
struct Segment<'p> {
    attribute: &'p str,
    node: Option<&'p str>,
}

/// Reads an archetype path into segments.
fn segments(path: &str) -> Vec<Segment<'_>> {
    path.split('/')
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once('[') {
            Some((attribute, predicate)) => Segment {
                attribute,
                node: predicate
                    .trim_end_matches(']')
                    .split(',')
                    .next()
                    .map(str::trim),
            },
            None => Segment {
                attribute: part,
                node: None,
            },
        })
        .collect()
}

/// Every node `path` reaches from `root`, with its position among its
/// siblings, from 1.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(super) fn reach<'j>(root: &'j Value, path: &str) -> Vec<(&'j Value, u32)> {
    let mut current = vec![(root, 0)];
    for segment in segments(path) {
        let mut next = Vec::new();
        for (node, _) in current {
            let Some(member) = node.get(segment.attribute) else {
                continue;
            };
            let candidates: Vec<(usize, &Value)> = match member.as_array() {
                Some(items) => items.iter().enumerate().collect(),
                None => vec![(0, member)],
            };
            for (index, child) in candidates {
                let matches = segment.node.is_none_or(|id| {
                    child.get("archetype_node_id").and_then(Value::as_str) == Some(id)
                });
                if matches {
                    next.push((child, u32::try_from(index + 1).unwrap_or(u32::MAX)));
                }
            }
        }
        current = next;
    }
    current
}

/// The value at an element path: present, absent, or unknown when the path
/// reaches more than one node; with the element's `null_flavour` when the
/// value is absent and the element records one.
#[expect(
    clippy::disallowed_types,
    reason = "an entry is read by archetype path from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(super) fn element(root: &Value, path: &str) -> (State, Option<ElValue>) {
    let found = reach(root, path);
    match found.as_slice() {
        [(value, _)] => (State::or_unknown(rm_object(value)), None),
        [] => {
            let flavour = path
                .rsplit_once('/')
                .map(|(element, _)| reach(root, element))
                .and_then(|elements| match elements.as_slice() {
                    [(element, _)] => element.get("null_flavour").and_then(rm_object),
                    _ => None,
                });
            (State::Absent, flavour)
        }
        _ => (State::Unknown, None),
    }
}
