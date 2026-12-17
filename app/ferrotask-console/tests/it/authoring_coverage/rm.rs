// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The walk of the RM and BASE classes a definition holds through the
//! shapes the forms draw them with.

use std::collections::BTreeSet;

use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::view::tree_form::shape::{Leaf, Member, Occurrence, Shape};
use ferrotask_console::authoring::rm::{class_shape, message};
use serde_json::json;

use super::model::{Attribute, Model};

/// The kinds of the alternatives `alternatives`.
fn kinds(alternatives: &[Shape]) -> BTreeSet<String> {
    alternatives
        .iter()
        .map(|shape| shape.kind.as_str().to_owned())
        .collect()
}

/// What the member `member` of the shape of `class` gets wrong about
/// `attribute`, if anything, with the classes its alternatives reach.
pub(super) fn mismatch(
    model: &Model,
    class: &str,
    member: Option<&Member>,
    attribute: &Attribute,
) -> (Option<String>, BTreeSet<String>) {
    let at = format!("{class}.{}", attribute.name);
    let octets = attribute.list && attribute.class == "Octet";
    match member {
        None => (Some(format!("{at} has no member")), BTreeSet::new()),
        Some(Member::Field(field)) => {
            if model.defines(&attribute.class) || (attribute.list && !octets) {
                return (
                    Some(format!("{at} holds objects, drawn as one field")),
                    BTreeSet::new(),
                );
            }
            let leaf_fits = match attribute.class.as_str() {
                "Boolean" => matches!(field.leaf, Leaf::Boolean),
                "Integer" | "Integer64" => matches!(field.leaf, Leaf::Integer),
                "Real" | "Double" => matches!(field.leaf, Leaf::Number),
                _ => matches!(
                    field.leaf,
                    Leaf::Text | Leaf::Identifier | Leaf::Prose | Leaf::Code
                ),
            };
            let wrong = if !leaf_fits {
                Some(format!("{at} is drawn as {:?}", field.leaf))
            } else if field.required != attribute.mandatory {
                Some(format!(
                    "{at} is required in only one of the form and the RM"
                ))
            } else {
                None
            };
            (wrong, BTreeSet::new())
        }
        Some(Member::Child(child)) => {
            let expected = model.concrete(&attribute.class);
            let wrong = if !model.defines(&attribute.class) || octets {
                Some(format!("{at} holds {}, drawn as objects", attribute.class))
            } else if kinds(&child.alternatives) != expected {
                Some(format!(
                    "{at} admits {:?}, the RM {expected:?}",
                    kinds(&child.alternatives)
                ))
            } else {
                match (child.occurrence, attribute.list) {
                    (Occurrence::One { required }, false) if required == attribute.mandatory => {
                        None
                    }
                    (Occurrence::Many { min, .. }, true) => {
                        let lower = if attribute.mandatory {
                            attribute.lower
                        } else {
                            0
                        };
                        (u64::try_from(min).ok() != Some(lower))
                            .then(|| format!("{at} keeps {min}, the RM {lower}"))
                    }
                    _ => Some(format!("{at} differs from the RM in list or requirement")),
                }
            };
            (wrong, expected)
        }
    }
}

/// Every RM and BASE class a walk from `start` reaches through the shapes
/// the forms draw, and every place a shape does not draw the RM.
pub(super) fn walk(model: &Model, start: BTreeSet<String>) -> (BTreeSet<String>, Vec<String>) {
    let locale = Locale::default();
    let mut reached = BTreeSet::new();
    let mut gaps = Vec::new();
    let mut todo: Vec<String> = start.into_iter().collect();
    while let Some(class) = todo.pop() {
        if !reached.insert(class.clone()) {
            continue;
        }
        let Some(shape) = class_shape(&locale, &class) else {
            gaps.push(format!("{class} has no shape"));
            continue;
        };
        if shape.fixed != [(String::from("_type"), json!(class))] {
            gaps.push(format!("{class} fixes {:?}", shape.fixed));
        }
        if message("authoring-rm-kind-", &class).is_none() {
            gaps.push(format!("{class} has no words in the catalog"));
        }
        let attributes = model.attributes(&class);
        for attribute in &attributes {
            let member = shape
                .members
                .iter()
                .find(|member| member.key() == attribute.name);
            let (wrong, next) = mismatch(model, &class, member, attribute);
            gaps.extend(wrong);
            todo.extend(next);
        }
        for member in &shape.members {
            if message("authoring-rm-member-", member.key()).is_none() {
                gaps.push(format!(
                    "{class}.{} has no words in the catalog",
                    member.key()
                ));
            }
            if !attributes
                .iter()
                .any(|attribute| attribute.name == member.key())
            {
                gaps.push(format!(
                    "{class}.{} is no attribute of the RM",
                    member.key()
                ));
            }
        }
    }
    (reached, gaps)
}
