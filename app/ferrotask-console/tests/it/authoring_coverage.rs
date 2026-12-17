// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The authoring forms draw the whole of the drafts' definition models: a
//! walk of the PROC 2.0.0 and CDS 3.0.0 drafts' BMM schemas
//! (`docs/drafts/`) from each form's root class finds a node for every
//! concrete class it reaches and, on that node, a field or a section keyed
//! by every attribute the class declares or inherits. A section admits
//! exactly the concrete classes of its attribute's type, a choice offers
//! exactly the values of its enumeration, and a member the draft requires
//! is required in the form. The only attributes no form draws are the ones
//! the server writes, listed below with their ground.

#![expect(
    clippy::disallowed_types,
    reason = "the drafts' BMM schemas are read as the JSON they are published in"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ferrotask_console::authoring::Authored;
use ferrotask_console::authoring::spec::{Encoding, NodeSpec, Shape, Specs};
use ferrotask_console::authoring::values::VALUE_KINDS;
use serde_json::Value;

/// The attributes the server writes and no author does, by the class that
/// declares them.
const SERVER_WRITTEN: &[(&str, &str)] = &[
    // NOTE: PROC 2.0.0 draft, "Approval and publication": a definition's authentication is its signatures and approvals over its digest, written when it is published.
    ("PROC_DEFINITION", "authentication"),
    // NOTE: CDS 3.0.0 draft master03, "Approval and publication": a module's authentication is its digest, signatures and approvals, written when it is published.
    ("DECISION_MODULE", "authentication"),
];

/// The attributes whose values are RM objects the tree form cannot draw
/// yet, by the class that declares them.
const AWAITING_FERROUI: &[(&str, &str)] = &[
    // TODO(#1216): FerroHEALTH/FerroUI#738 draws an RM entry against its template, and the prototype entries of an `ENTRY_ACTION` are written there.
    ("ENTRY_ACTION", "prototype"),
    // TODO(#1216): FerroHEALTH/FerroUI#738 draws an RM composition against its template, and the compositions a module's test case reads are written there.
    ("TEST_CASE", "compositions"),
];

/// Every class of both drafts, by name.
fn classes() -> BTreeMap<String, Value> {
    let drafts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/drafts");
    let mut classes = BTreeMap::new();
    for schema in [
        "proc/openehr_proc_2.0.0-draft.bmm.json",
        "cds/openehr_cds_3.0.0-draft.bmm.json",
    ] {
        let text = std::fs::read_to_string(drafts.join(schema)).expect("the draft's schema");
        let read: Value = serde_json::from_str(&text).expect("the schema is JSON");
        let Some(Value::Object(defined)) = read.get("class_definitions").cloned() else {
            panic!("{schema} defines its classes");
        };
        classes.extend(defined);
    }
    classes
}

/// The draft schemas, read once per test.
struct Model {
    classes: BTreeMap<String, Value>,
}

/// One attribute of a class: the class that declares it, its name, its
/// type, whether it is a list and whether the draft requires it.
struct Attribute {
    declared_by: String,
    name: String,
    class: String,
    list: bool,
    mandatory: bool,
}

impl Model {
    fn ancestors(&self, class: &str) -> Vec<String> {
        self.classes
            .get(class)
            .and_then(|defined| defined.get("ancestors"))
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |ancestors| {
                ancestors
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
    }

    /// The values of the enumeration `class`, `None` for a class that is
    /// none.
    fn enumeration(&self, class: &str) -> Option<BTreeSet<String>> {
        if !self.ancestors(class).iter().any(|name| name == "String") {
            return None;
        }
        let names = self.classes.get(class)?.get("item_names")?.as_array()?;
        Some(
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect(),
        )
    }

    fn is_abstract(&self, class: &str) -> bool {
        self.classes
            .get(class)
            .and_then(|defined| defined.get("is_abstract"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether the drafts define `class` as a class with attributes.
    fn defines(&self, class: &str) -> bool {
        self.classes.contains_key(class) && self.enumeration(class).is_none()
    }

    /// The concrete classes of the type `class`: itself and every class
    /// below it that is not abstract.
    fn concrete(&self, class: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut todo = vec![class.to_owned()];
        while let Some(next) = todo.pop() {
            if !self.is_abstract(&next) {
                found.insert(next.clone());
            }
            todo.extend(
                self.classes
                    .keys()
                    .filter(|named| self.ancestors(named).contains(&next))
                    .cloned(),
            );
        }
        found
    }

    /// Every attribute of `class`, its ancestors' first.
    fn attributes(&self, class: &str) -> Vec<Attribute> {
        let mut all = Vec::new();
        for ancestor in self.ancestors(class) {
            all.extend(self.attributes(&ancestor));
        }
        let Some(Value::Object(properties)) = self
            .classes
            .get(class)
            .and_then(|defined| defined.get("properties"))
        else {
            return all;
        };
        for (name, property) in properties {
            let typed = property.get("type").and_then(Value::as_str).or_else(|| {
                property
                    .get("type_def")
                    .and_then(|def| def.get("type"))
                    .and_then(Value::as_str)
            });
            all.push(Attribute {
                declared_by: class.to_owned(),
                name: name.clone(),
                class: typed.unwrap_or("Any").to_owned(),
                list: property.get("_type").and_then(Value::as_str)
                    == Some("P_BMM_CONTAINER_PROPERTY"),
                mandatory: property.get("is_mandatory").and_then(Value::as_bool) == Some(true),
            });
        }
        all
    }

    /// Whether no form draws `attribute`, by the lists above.
    fn excluded(attribute: &Attribute) -> bool {
        SERVER_WRITTEN
            .iter()
            .chain(AWAITING_FERROUI)
            .any(|(class, name)| *class == attribute.declared_by && *name == attribute.name)
    }
}

/// What the form gets wrong about `attribute` of the class `node` draws,
/// if anything.
fn mismatch(model: &Model, specs: Specs, node: &NodeSpec, attribute: &Attribute) -> Option<String> {
    let at = format!("{}.{}", node.class, attribute.name);
    if let Some(section) = node.section(&attribute.name) {
        let expected = if attribute.class == "Any" {
            VALUE_KINDS.iter().map(|&kind| kind.to_owned()).collect()
        } else if model.defines(&attribute.class) {
            model.concrete(&attribute.class)
        } else {
            BTreeSet::from([attribute.class.clone()])
        };
        let admitted: BTreeSet<String> = section
            .admits
            .iter()
            .map(|&class| class.to_owned())
            .collect();
        if admitted != expected {
            return Some(format!("{at} admits {admitted:?}, the draft {expected:?}"));
        }
        if let Some(missing) = section
            .admits
            .iter()
            .find(|class| specs.node(class).is_none())
        {
            return Some(format!("{at} admits {missing}, which no node draws"));
        }
        if section.list != attribute.list {
            return Some(format!(
                "{at} is a list in only one of the form and the draft"
            ));
        }
        if (section.min > 0) != attribute.mandatory {
            return Some(format!(
                "{at} is required in only one of the form and the draft"
            ));
        }
        return None;
    }
    let Some(field) = node.field(&attribute.name) else {
        return Some(format!("{at} has no field or section"));
    };
    if field.required != attribute.mandatory {
        return Some(format!(
            "{at} is required in only one of the form and the draft"
        ));
    }
    let listed = matches!(field.encoding, Encoding::Words | Encoding::Lines);
    if listed != attribute.list {
        return Some(format!(
            "{at} is a list in only one of the form and the draft"
        ));
    }
    if let (Some(values), false) = (model.enumeration(&attribute.class), attribute.list) {
        let Shape::Choice(options) = field.shape else {
            return Some(format!("{at} is no choice of {}", attribute.class));
        };
        let offered: BTreeSet<String> = options
            .iter()
            .map(|(value, _)| (*value).to_owned())
            .collect();
        if offered != values {
            return Some(format!("{at} offers {offered:?}, the draft {values:?}"));
        }
    }
    None
}

/// Every concrete class a walk from the root of `form` reaches through the
/// sections it draws, and every place the form does not draw the draft's
/// model.
fn walk(model: &Model, form: Authored) -> (BTreeSet<String>, Vec<String>) {
    let specs = form.specs();
    let mut reached = BTreeSet::new();
    let mut gaps = Vec::new();
    let mut todo = vec![form.class().to_owned()];
    while let Some(class) = todo.pop() {
        if !reached.insert(class.clone()) {
            continue;
        }
        let Some(node) = specs.node(&class) else {
            gaps.push(format!("{class} has no node"));
            continue;
        };
        for attribute in model.attributes(&class) {
            if Model::excluded(&attribute) {
                continue;
            }
            gaps.extend(mismatch(model, specs, node, &attribute));
            if !model.defines(&attribute.class) {
                continue;
            }
            if node.section(&attribute.name).is_some() {
                todo.extend(model.concrete(&attribute.class));
            } else if let Some(field) = node.field(&attribute.name) {
                let held: Vec<String> = model
                    .attributes(&attribute.class)
                    .into_iter()
                    .map(|held| held.name)
                    .collect();
                let wrapped = matches!(field.encoding, Encoding::Wrapped(wrapper) if wrapper == attribute.class);
                if !wrapped || held != ["value"] {
                    gaps.push(format!(
                        "{class}.{} draws {} as one field",
                        attribute.name, attribute.class
                    ));
                }
            }
        }
    }
    (reached, gaps)
}

#[test]
fn every_form_draws_the_whole_of_its_drafts_model() {
    let model = Model { classes: classes() };
    for form in [
        Authored::WorkPlan,
        Authored::TaskDefinition,
        Authored::DecisionModule,
    ] {
        assert_eq!(Vec::<String>::new(), walk(&model, form).1, "{form:?}");
    }
}

#[test]
fn the_walk_reaches_the_drafts_classes_and_finds_a_missing_attribute() {
    let model = Model { classes: classes() };
    let (reached, _) = walk(&model, Authored::WorkPlan);
    for class in [
        "TASK_GROUP",
        "CHOICE_BRANCH",
        "CLOCK_EVENT",
        "EXTERNAL_VARIABLE",
        "TIME_WINDOW",
    ] {
        assert!(reached.contains(class), "{class}");
    }
    assert!(
        !reached.contains("ARTEFACT_SIGNATURE"),
        "the server writes the authentication"
    );
    assert!(
        !reached.contains("PLAN_ITEM"),
        "an abstract class has no node"
    );
    let group = model
        .attributes("TASK_GROUP")
        .into_iter()
        .find(|attribute| attribute.name == "discretionary_items")
        .expect("the draft's attribute");
    let decision_task = Authored::WorkPlan
        .specs()
        .node("DECISION_TASK")
        .expect("the node");
    assert_eq!(
        Some(String::from(
            "DECISION_TASK.discretionary_items has no field or section"
        )),
        mismatch(&model, Authored::WorkPlan.specs(), decision_task, &group)
    );
}
