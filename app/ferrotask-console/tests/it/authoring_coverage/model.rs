// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The drafts' class model as their `P_BMM` schemas publish it: both drafts,
//! with the BASE and RM schemas they include.

#![expect(
    clippy::disallowed_types,
    reason = "the drafts' BMM schemas are read as the JSON they are published in"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

/// The schema at `path` below the repository root.
fn schema(path: &str) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(path)).expect("the schema");
    serde_json::from_str(&text).expect("the schema is JSON")
}

/// The definitions of `schema` under `member`, by name.
fn defined(schema: &Value, member: &str) -> serde_json::Map<String, Value> {
    let Some(Value::Object(defined)) = schema.get(member).cloned() else {
        panic!("the schema defines its {member}");
    };
    defined
}

/// The type of an attribute: a class, or a `Hash<String, V>` of its value
/// type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Typed {
    Class(String),
    Hash(Box<Typed>),
}

impl Typed {
    /// The type the `P_BMM` type definition `def` gives.
    pub(super) fn of(def: &Value) -> Self {
        if def.get("root_type").and_then(Value::as_str) != Some("Hash") {
            let named = def
                .get("type")
                .and_then(Value::as_str)
                .or_else(|| def.get("root_type").and_then(Value::as_str))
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
    pub(super) fn name(&self) -> String {
        match self {
            Self::Class(name) => name.clone(),
            Self::Hash(value) => format!("Hash<String,{}>", value.name()),
        }
    }
}

/// One attribute of a class: the class that declares it, its name, its
/// type, whether it is a list and whether the draft requires it.
pub(super) struct Attribute {
    pub(super) declared_by: String,
    pub(super) name: String,
    pub(super) class: String,
    pub(super) list: bool,
    pub(super) mandatory: bool,
    /// The fewest values of a list the schema requires.
    pub(super) lower: u64,
    /// The value type of a `Hash<String, V>`, `None` for any other type.
    pub(super) hash: Option<Typed>,
}

/// The drafts' classes with the BASE and RM classes they include, and the
/// BASE primitive types their classes inherit from.
pub(super) struct Model {
    classes: BTreeMap<String, Value>,
    primitives: BTreeMap<String, Value>,
    drafted: BTreeSet<String>,
}

impl Model {
    /// Every class of both drafts and of the BASE and RM schemas they
    /// include, by name.
    ///
    /// Both drafts' schemas include `openehr_base_1.3.0` and
    /// `openehr_rm_1.2.0`, and where both define a name the BASE class
    /// applies (PROC 2.0.0 draft, "Archetypes and templates of definitions";
    /// CDS 3.0.0 draft master12, "JSON form").
    pub(super) fn read() -> Self {
        let base = schema("docs/specs/base/computable/BMM/openehr_base_1.3.0.bmm.json");
        let rm = schema("docs/specs/rm/computable/BMM/openehr_rm_1.2.0.bmm.json");
        let mut classes = BTreeMap::new();
        let mut drafted = BTreeSet::new();
        // NOTE: PROC 2.0.0 draft, "Archetypes and templates of definitions": a definition takes `AUTHORED_RESOURCE` and its closure, BASE's resource package, into its own model.
        drafted.extend(
            base.pointer("/packages/org.openehr.base.resource/classes")
                .and_then(Value::as_array)
                .expect("BASE has its resource package")
                .iter()
                .filter_map(|name| name.as_str().map(str::to_owned)),
        );
        classes.extend(defined(&rm, "class_definitions"));
        classes.extend(defined(&base, "class_definitions"));
        for draft in [
            "docs/drafts/proc/openehr_proc_2.0.0-draft.bmm.json",
            "docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json",
        ] {
            let own = defined(&schema(draft), "class_definitions");
            drafted.extend(own.keys().cloned());
            classes.extend(own);
        }
        let primitives = defined(&base, "primitive_types").into_iter().collect();
        Self {
            classes,
            primitives,
            drafted,
        }
    }

    /// Whether a draft defines `class`, rather than BASE or RM.
    pub(super) fn drafted(&self, class: &str) -> bool {
        self.drafted.contains(class)
    }

    /// The definition of the class or primitive type `name`.
    fn definition(&self, name: &str) -> Option<&Value> {
        self.classes.get(name).or_else(|| self.primitives.get(name))
    }

    pub(super) fn ancestors(&self, class: &str) -> Vec<String> {
        self.definition(class)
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
    pub(super) fn enumeration(&self, class: &str) -> Option<BTreeSet<String>> {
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

    /// Whether the schemas define `class` as a class with attributes.
    pub(super) fn defines(&self, class: &str) -> bool {
        self.classes.contains_key(class) && self.enumeration(class).is_none()
    }

    /// The concrete classes of the type `class`: itself and every class
    /// below it that is not abstract.
    pub(super) fn concrete(&self, class: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut todo = vec![class.to_owned()];
        while let Some(next) = todo.pop() {
            if !self.is_abstract(&next) && self.classes.contains_key(&next) {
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

    /// The bound of the generic parameter `formal` of `class`, if `class`
    /// declares one with a bound.
    fn bound(&self, class: &str, formal: &str) -> Option<String> {
        self.definition(class)?
            .get("generic_parameter_defs")?
            .get(formal)?
            .get("conforms_to_type")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    /// Whether `name` is a generic parameter of `class`.
    fn formal(&self, class: &str, name: &str) -> bool {
        self.definition(class)
            .and_then(|defined| defined.get("generic_parameter_defs"))
            .is_some_and(|parameters| parameters.get(name).is_some())
    }

    /// Every attribute of `class`, its ancestors' first, each generic
    /// parameter resolved to its bound and each redefinition in place of
    /// the declaration it redefines.
    pub(super) fn attributes(&self, class: &str) -> Vec<Attribute> {
        let mut all: Vec<Attribute> = Vec::new();
        for mut attribute in self.declared(class) {
            if self.formal(&attribute.declared_by, &attribute.class) {
                attribute.class = self
                    .bound(class, &attribute.class)
                    .or_else(|| self.bound(&attribute.declared_by, &attribute.class))
                    .unwrap_or_else(|| String::from("Any"));
            }
            match all.iter_mut().find(|held| held.name == attribute.name) {
                Some(held) => *held = attribute,
                None => all.push(attribute),
            }
        }
        all
    }

    /// Every attribute `class` and its ancestors declare, as written.
    fn declared(&self, class: &str) -> Vec<Attribute> {
        let mut all = Vec::new();
        for ancestor in self.ancestors(class) {
            all.extend(self.declared(&ancestor));
        }
        let Some(Value::Object(properties)) = self
            .definition(class)
            .and_then(|defined| defined.get("properties"))
        else {
            return all;
        };
        for (name, property) in properties {
            let def = property.get("type_def");
            let typed = property
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    let def = def?;
                    let inner = def.get("type_def").unwrap_or(def);
                    match Typed::of(inner) {
                        Typed::Class(name) if name != "Any" => Some(name),
                        _ => None,
                    }
                });
            let hash = def.map(Typed::of).and_then(|typed| match typed {
                Typed::Hash(value) => Some(*value),
                Typed::Class(_) => None,
            });
            let lower = property
                .pointer("/cardinality/lower")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            all.push(Attribute {
                declared_by: class.to_owned(),
                name: name.clone(),
                hash,
                class: typed.unwrap_or_else(|| String::from("Any")),
                list: property.get("_type").and_then(Value::as_str)
                    == Some("P_BMM_CONTAINER_PROPERTY"),
                mandatory: property.get("is_mandatory").and_then(Value::as_bool) == Some(true),
                lower,
            });
        }
        all
    }
}
