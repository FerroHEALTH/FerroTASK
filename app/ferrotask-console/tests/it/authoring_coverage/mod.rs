// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The authoring forms draw the whole of the drafts' definition models: a
//! walk of the PROC 2.0.0 and CDS 3.0.0 drafts' BMM schemas
//! (`docs/drafts/`), with the BASE and RM schemas they include
//! (`docs/specs/base/`, `docs/specs/rm/`), from each form's root class
//! finds a node for every concrete draft class it reaches and, on that
//! node, a field or a section keyed by every attribute the class declares
//! or inherits. A section admits exactly the concrete classes of its
//! attribute's type, a choice offers exactly the values of its enumeration,
//! and a member the draft requires is required in the form. A `Hash<String,
//! V>` the drafts write as a JSON object is a keyed section of entries of
//! the hash's own type. An attribute typed by an RM or BASE class is a
//! shaped member of that type, and the walk goes on through the shape of
//! every RM and BASE class it reaches (`rm`). The only attributes no form
//! draws are listed below with their ground.

use std::collections::BTreeSet;

use ferrotask_console::authoring::Authored;
use ferrotask_console::authoring::spec::{Encoding, NodeSpec, SectionSpec, Shape, Specs};
use ferrotask_console::authoring::values::VALUE_KINDS;

use model::{Attribute, Model, Typed};

mod model;
mod rm;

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
        .any(|(class, name)| *class == attribute.declared_by && *name == attribute.name)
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
        return if array(attribute) {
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
    if let Some((section, held)) = node
        .section(&attribute.name)
        .and_then(|section| Some((section, section.rm?)))
    {
        return rm_mismatch(&at, section, held.class, attribute);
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

/// What the RM section `section` at `at`, holding objects of `class`, gets
/// wrong about `attribute`, if anything.
fn rm_mismatch(
    at: &str,
    section: &SectionSpec,
    class: &str,
    attribute: &Attribute,
) -> Option<String> {
    if class != attribute.class {
        Some(format!("{at} holds {class}, the draft {}", attribute.class))
    } else if section.list != attribute.list {
        Some(format!(
            "{at} is a list in only one of the form and the draft"
        ))
    } else if (section.min > 0) != attribute.mandatory {
        Some(format!(
            "{at} is required in only one of the form and the draft"
        ))
    } else {
        None
    }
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
    let mut held_rm = BTreeSet::new();
    while let Some(class) = todo.pop() {
        if !reached.insert(class.clone()) {
            continue;
        }
        let Some(node) = specs.node(&class) else {
            gaps.push(format!("{class} has no node"));
            continue;
        };
        for attribute in model.attributes(&class) {
            if excluded(&attribute) {
                continue;
            }
            gaps.extend(mismatch(model, specs, node, &attribute));
            if let (Some(Typed::Class(value)), true) = (&attribute.hash, array(&attribute)) {
                todo.extend(model.concrete(value));
            }
            if !model.defines(&attribute.class) {
                continue;
            }
            if let Some(section) = node.section(&attribute.name) {
                let classes = model.concrete(&attribute.class);
                if section.rm.is_some() {
                    held_rm.extend(classes);
                } else if model.drafted(&attribute.class) {
                    todo.extend(classes);
                } else {
                    gaps.push(format!(
                        "{class}.{} draws the RM class {} with the form's own nodes",
                        attribute.name, attribute.class
                    ));
                }
            } else if let Some(field) = node.field(&attribute.name) {
                let held: Vec<String> = model
                    .attributes(&attribute.class)
                    .into_iter()
                    .map(|held| held.name)
                    .collect();
                let wrapped = matches!(field.encoding, Encoding::Wrapped(wrapper) if wrapper == attribute.class);
                let one =
                    model.concrete(&attribute.class) == BTreeSet::from([attribute.class.clone()]);
                if !wrapped || !one || held != ["value"] {
                    gaps.push(format!(
                        "{class}.{} draws {} as one field",
                        attribute.name, attribute.class
                    ));
                }
            }
        }
    }
    let (rm_reached, rm_gaps) = rm::walk(model, held_rm);
    reached.extend(rm_reached);
    gaps.extend(rm_gaps);
    (reached, gaps)
}

#[test]
fn every_form_draws_the_whole_of_its_drafts_model() {
    let model = Model::read();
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
    let model = Model::read();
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
        "DV_CODED_TEXT",
        "ARCHETYPED",
        "LINK",
        "FEEDER_AUDIT",
        "FEEDER_AUDIT_DETAILS",
        "PARTY_IDENTIFIED",
        "DV_EHR_URI",
        "HIER_OBJECT_ID",
        "OBJECT_VERSION_ID",
        "ARCHETYPE_ID",
        "TEMPLATE_ID",
        "TERMINOLOGY_ID",
        "GENERIC_ID",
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
    let model = Model::read();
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

#[test]
fn the_rm_walk_finds_a_member_a_shape_leaves_out_or_draws_as_the_wrong_thing() {
    use ferrohealth_ui::view::tree_form::shape::{FieldShape, Leaf, Member};
    let model = Model::read();
    let attribute = |name: &str| {
        model
            .attributes("DV_QUANTITY")
            .into_iter()
            .find(|attribute| attribute.name == name)
            .expect("the RM attribute")
    };
    assert_eq!(
        Some(String::from("DV_QUANTITY.magnitude has no member")),
        rm::mismatch(&model, "DV_QUANTITY", None, &attribute("magnitude")).0
    );
    let flat = Member::Field(FieldShape::new("normal_range", "Range", Leaf::Text));
    assert_eq!(
        Some(String::from(
            "DV_QUANTITY.normal_range holds objects, drawn as one field"
        )),
        rm::mismatch(
            &model,
            "DV_QUANTITY",
            Some(&flat),
            &attribute("normal_range")
        )
        .0
    );
    let text = Member::Field(FieldShape::new("magnitude", "Magnitude", Leaf::Text).required());
    assert_eq!(
        Some(String::from("DV_QUANTITY.magnitude is drawn as Text")),
        rm::mismatch(&model, "DV_QUANTITY", Some(&text), &attribute("magnitude")).0
    );
}
