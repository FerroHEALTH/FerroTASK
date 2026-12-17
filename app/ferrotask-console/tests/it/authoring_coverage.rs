// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The authoring forms draw the whole of the drafts' definition models: a
//! walk of the PROC 2.0.0 and CDS 3.0.0 drafts' BMM schemas
//! (`docs/drafts/`), with the BASE resource classes both definition roots
//! inherit (`docs/specs/base/`), from each form's root class finds a node for every
//! concrete class it reaches and, on that node, a field or a section keyed
//! by every attribute the class declares or inherits. A section admits
//! exactly the concrete classes of its attribute's type, a choice offers
//! exactly the values of its enumeration, and a member the draft requires
//! is required in the form. A `Hash<String, V>` the drafts write as a JSON
//! object is a keyed section of entries of the hash's own type. The only
//! attributes no form draws are listed below with their ground.

#![expect(
    clippy::disallowed_types,
    reason = "the drafts' BMM schemas are read as the JSON they are published in"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ferrotask_console::authoring::Authored;
use ferrotask_console::authoring::spec::{Encoding, NodeSpec, SectionSpec, Shape, Specs};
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

/// The attributes the console writes itself, by the class that declares
/// them.
const CONSOLE_WRITTEN: &[(&str, &str)] = &[
    // NOTE: no specification governs this: our own design; the signed-in person is the original author or a contributor (`ferrotask_console::authoring::authorship::Authorship`).
    ("RESOURCE_DESCRIPTION", "original_author"),
    // NOTE: no specification governs this: our own design; a later editor is added as a contributor.
    ("RESOURCE_DESCRIPTION", "other_contributors"),
    // NOTE: PROC 2.0.0 draft, `Inv_identifier_matches_state`: the version modifier decides the state, so the console writes it.
    ("RESOURCE_DESCRIPTION", "lifecycle_state"),
    // NOTE: PROC 2.0.0 draft, "Serialisation": `parent_resource` is the back reference to the definition, never serialised.
    ("RESOURCE_DESCRIPTION", "parent_resource"),
];

/// The hashes the drafts write as JSON arrays of their values, each value
/// carrying its key in its own `language`.
const ARRAYS: &[(&str, &str)] = &[
    // NOTE: PROC 2.0.0 draft, "Serialisation"; CDS 3.0.0 draft master12, "JSON form": `details` and `translations` take the ITS-JSON array form.
    ("RESOURCE_DESCRIPTION", "details"),
    ("AUTHORED_RESOURCE", "translations"),
];

/// The attributes whose values are RM objects the tree form cannot draw
/// yet, by the class that declares them.
const AWAITING_FERROUI: &[(&str, &str)] = &[
    // TODO(#1216): FerroHEALTH/FerroUI#738 draws an RM entry against its template, and the prototype entries of an `ENTRY_ACTION` are written there.
    ("ENTRY_ACTION", "prototype"),
    // TODO(#1216): FerroHEALTH/FerroUI#738 draws an RM composition against its template, and the compositions a module's test case reads are written there.
    ("TEST_CASE", "compositions"),
];

/// The schema at `path` below the repository root.
fn schema(path: &str) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(path)).expect("the schema");
    serde_json::from_str(&text).expect("the schema is JSON")
}

/// The classes `schema` defines, by name.
fn defined(schema: &Value) -> serde_json::Map<String, Value> {
    let Some(Value::Object(defined)) = schema.get("class_definitions").cloned() else {
        panic!("the schema defines its classes");
    };
    defined
}

/// Every class of both drafts and of the BASE resource package, by name.
///
/// Both drafts' schemas include `openehr_base_1.3.0`, and its resource
/// package holds `AUTHORED_RESOURCE` and every class of its closure, which
/// the drafts take from BASE (PROC 2.0.0 draft, "Archetypes and templates
/// of definitions"; CDS 3.0.0 draft master12, "JSON form").
fn classes() -> BTreeMap<String, Value> {
    let mut classes = BTreeMap::new();
    let base = schema("docs/specs/base/computable/BMM/openehr_base_1.3.0.bmm.json");
    let resource = base
        .pointer("/packages/org.openehr.base.resource/classes")
        .and_then(Value::as_array)
        .expect("BASE has its resource package");
    let base_classes = defined(&base);
    for name in resource.iter().filter_map(Value::as_str) {
        let class = base_classes.get(name).expect("the package's class");
        classes.insert(name.to_owned(), class.clone());
    }
    for draft in [
        "docs/drafts/proc/openehr_proc_2.0.0-draft.bmm.json",
        "docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json",
    ] {
        classes.extend(defined(&schema(draft)));
    }
    classes
}

/// The type of an attribute: a class, or a `Hash<String, V>` of its value
/// type.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Typed {
    Class(String),
    Hash(Box<Typed>),
}

impl Typed {
    /// The type the `P_BMM` type definition `def` gives.
    fn of(def: &Value) -> Self {
        if def.get("root_type").and_then(Value::as_str) != Some("Hash") {
            let named = def
                .get("type")
                .and_then(Value::as_str)
                .or_else(|| def.as_str());
            return Self::Class(named.unwrap_or("Any").to_owned());
        }
        let value = def
            .pointer("/generic_parameters/1")
            .or_else(|| def.pointer("/generic_parameter_defs/V"))
            .expect("a hash names its value type");
        Self::Hash(Box::new(Self::of(value)))
    }

    /// The BMM name of the type, the kind of a hash's entries.
    fn name(&self) -> String {
        match self {
            Self::Class(name) => name.clone(),
            Self::Hash(value) => format!("Hash<String,{}>", value.name()),
        }
    }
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
    /// The value type of a `Hash<String, V>`, `None` for any other type.
    hash: Option<Typed>,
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
            let hash = property
                .get("type_def")
                .map(Typed::of)
                .and_then(|typed| match typed {
                    Typed::Hash(value) => Some(*value),
                    Typed::Class(_) => None,
                });
            all.push(Attribute {
                declared_by: class.to_owned(),
                name: name.clone(),
                hash,
                class: typed.unwrap_or("Any").to_owned(),
                list: property.get("_type").and_then(Value::as_str)
                    == Some("P_BMM_CONTAINER_PROPERTY"),
                mandatory: property.get("is_mandatory").and_then(Value::as_bool) == Some(true),
            });
        }
        all
    }

    /// Whether `attribute` is a hash the drafts write as a JSON array.
    fn array(attribute: &Attribute) -> bool {
        ARRAYS
            .iter()
            .any(|(class, name)| *class == attribute.declared_by && *name == attribute.name)
    }

    /// Whether no form draws `attribute`, by the lists above.
    fn excluded(attribute: &Attribute) -> bool {
        SERVER_WRITTEN
            .iter()
            .chain(CONSOLE_WRITTEN)
            .chain(AWAITING_FERROUI)
            .any(|(class, name)| *class == attribute.declared_by && *name == attribute.name)
    }
}

/// What the form gets wrong about `attribute` of the class `node` draws,
/// if anything.
fn mismatch(model: &Model, specs: Specs, node: &NodeSpec, attribute: &Attribute) -> Option<String> {
    let at = format!("{}.{}", node.class, attribute.name);
    if let Some(value) = &attribute.hash {
        let Some(section) = node.section(&attribute.name) else {
            return Some(format!("{at} has no section"));
        };
        if (section.min > 0) != attribute.mandatory {
            return Some(format!(
                "{at} is required in only one of the form and the draft"
            ));
        }
        return if Model::array(attribute) {
            let Typed::Class(class) = value else {
                return Some(format!("{at} holds no class"));
            };
            let admitted: BTreeSet<String> = section
                .admits
                .iter()
                .map(|&class| class.to_owned())
                .collect();
            (section.keyed || !section.list || admitted != model.concrete(class))
                .then(|| format!("{at} is no list of {class}"))
        } else {
            hash_mismatch(specs, &at, section, value)
        };
    }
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

/// What the form gets wrong about the keyed section `section` at `at`, a
/// `Hash<String, V>` of `value`, and the entries below it, if anything.
fn hash_mismatch(specs: Specs, at: &str, section: &SectionSpec, value: &Typed) -> Option<String> {
    let entry = Typed::Hash(Box::new(value.clone())).name();
    if !section.keyed || !section.list || section.admits != [entry.as_str()] {
        return Some(format!("{at} is no keyed section of {entry}"));
    }
    let Some(node) = specs.node(&entry) else {
        return Some(format!("{entry} has no node"));
    };
    if node.field("key").is_none_or(|key| !key.required) {
        return Some(format!("{entry} has no required key"));
    }
    match value {
        Typed::Class(class) if class == "String" => node
            .field("value")
            .is_none_or(|field| !field.required || !matches!(field.encoding, Encoding::Text))
            .then(|| format!("{entry} has no required text value")),
        Typed::Class(class) => Some(format!("{entry} holds {class}, which no entry draws")),
        Typed::Hash(inner) => match node.section("value") {
            Some(held) if held.min == 0 => {
                hash_mismatch(specs, &format!("{entry}.value"), held, inner)
            }
            _ => Some(format!("{entry} has no optional value section")),
        },
    }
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
            if let (Some(Typed::Class(value)), true) = (&attribute.hash, Model::array(&attribute)) {
                todo.extend(model.concrete(value));
            }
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
        "RESOURCE_DESCRIPTION",
        "RESOURCE_DESCRIPTION_ITEM",
        "TRANSLATION_DETAILS",
        "RESOURCE_ANNOTATIONS",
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

#[test]
fn the_walk_finds_a_hash_drawn_in_no_section_or_as_another_hash() {
    let model = Model { classes: classes() };
    let specs = Authored::WorkPlan.specs();
    let attribute = |class: &str, name: &str| {
        model
            .attributes(class)
            .into_iter()
            .find(|attribute| attribute.name == name)
            .expect("the BASE attribute")
    };
    let references = attribute("RESOURCE_DESCRIPTION", "references");
    assert_eq!(
        Some(Typed::Class(String::from("String"))),
        references.hash,
        "a Hash<String,String>"
    );
    let translation = specs.node("TRANSLATION_DETAILS").expect("the node");
    assert_eq!(
        Some(String::from(
            "TRANSLATION_DETAILS.references has no section"
        )),
        mismatch(&model, specs, translation, &references)
    );
    let documentation = attribute("RESOURCE_ANNOTATIONS", "documentation");
    let other_details = translation.section("other_details").expect("the section");
    assert_eq!(
        Some(String::from(
            "at is no keyed section of Hash<String,Hash<String,Hash<String,String>>>"
        )),
        hash_mismatch(
            specs,
            "at",
            other_details,
            documentation.hash.as_ref().expect("a hash")
        )
    );
    let item = specs.node("RESOURCE_DESCRIPTION_ITEM").expect("the node");
    let details = attribute("RESOURCE_DESCRIPTION", "details");
    assert_eq!(
        Some(String::from(
            "RESOURCE_DESCRIPTION_ITEM.details has no section"
        )),
        mismatch(&model, specs, item, &details)
    );
}
