// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The vendored `P_BMM` 2.4 schema `openehr-proc` is generated from, read as
//! far as the diff test compares it.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::tables::{Attribute, Table};

/// The TP packages the diff test compares: the definition and history
/// packages (TP §5, §6 and §10).
const PACKAGES: &[&str] = &["definition", "history"];

#[derive(Deserialize)]
struct Schema {
    packages: BTreeMap<String, Package>,
    class_definitions: BTreeMap<String, Class>,
}

#[derive(Deserialize)]
struct Package {
    #[serde(default)]
    packages: BTreeMap<String, Package>,
    #[serde(default)]
    classes: Vec<String>,
}

#[derive(Deserialize)]
struct Class {
    #[serde(rename = "_type", default)]
    kind: Option<String>,
    name: String,
    #[serde(default)]
    is_abstract: bool,
    #[serde(default)]
    ancestors: Vec<String>,
    #[serde(default)]
    ancestor_defs: BTreeMap<String, GenericType>,
    #[serde(default)]
    generic_parameter_defs: BTreeMap<String, GenericParameter>,
    #[serde(default)]
    properties: BTreeMap<String, Property>,
    #[serde(default)]
    item_names: Vec<String>,
}

#[derive(Deserialize)]
struct GenericType {
    root_type: String,
    generic_parameters: Vec<String>,
}

#[derive(Deserialize)]
struct GenericParameter {
    name: String,
}

#[derive(Deserialize)]
struct ContainerType {
    container_type: String,
    #[serde(rename = "type")]
    item: String,
}

#[derive(Deserialize)]
#[serde(tag = "_type")]
enum Property {
    #[serde(rename = "P_BMM_SINGLE_PROPERTY")]
    Single {
        name: String,
        #[serde(default)]
        is_mandatory: bool,
        #[serde(rename = "type")]
        type_name: String,
    },
    #[serde(rename = "P_BMM_SINGLE_PROPERTY_OPEN")]
    SingleOpen {
        name: String,
        #[serde(default)]
        is_mandatory: bool,
        #[serde(rename = "type")]
        type_name: String,
    },
    #[serde(rename = "P_BMM_CONTAINER_PROPERTY")]
    Container {
        name: String,
        #[serde(default)]
        is_mandatory: bool,
        type_def: ContainerType,
    },
    #[serde(rename = "P_BMM_GENERIC_PROPERTY")]
    Generic {
        name: String,
        #[serde(default)]
        is_mandatory: bool,
        type_def: GenericType,
    },
}

impl Property {
    fn attribute(&self) -> Attribute {
        let (name, mandatory, type_name) = match self {
            Self::Single {
                name,
                is_mandatory,
                type_name,
            }
            | Self::SingleOpen {
                name,
                is_mandatory,
                type_name,
            } => (name, *is_mandatory, type_name.clone()),
            Self::Container {
                name,
                is_mandatory,
                type_def,
            } => (
                name,
                *is_mandatory,
                format!("{}<{}>", type_def.container_type, type_def.item),
            ),
            Self::Generic {
                name,
                is_mandatory,
                type_def,
            } => (
                name,
                *is_mandatory,
                format!(
                    "{}<{}>",
                    type_def.root_type,
                    type_def.generic_parameters.join(",")
                ),
            ),
        };
        Attribute {
            name: name.clone(),
            mandatory,
            type_name,
        }
    }
}

/// The BMM's classes of the compared packages, each as the table it should
/// match, and the ancestors of every class by name.
pub(super) struct Bmm {
    pub(super) classes: BTreeMap<String, Table>,
}

impl Bmm {
    /// Reads the vendored schema.
    pub(super) fn load() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/specs/proc-bmm/tools/openehr-codegen/authored/bmm/openehr_proc_1.7.0.bmm.json");
        let schema: Schema = serde_json::from_slice(&std::fs::read(path).expect("the BMM reads"))
            .expect("the BMM is a P_BMM schema");
        let tp = schema
            .packages
            .get("org.openehr.proc.task_planning")
            .expect("the task_planning package");
        let mut classes = BTreeMap::new();
        for package in PACKAGES {
            for name in &tp
                .packages
                .get(*package)
                .expect("a compared package")
                .classes
            {
                let class = schema
                    .class_definitions
                    .get(name)
                    .expect("a package class is defined");
                classes.insert(name.clone(), table(class));
            }
        }
        Self { classes }
    }
}

/// `class` as a class table, its ancestors by root name.
fn table(class: &Class) -> Table {
    let is_enumeration = class
        .kind
        .as_deref()
        .is_some_and(|k| k.starts_with("P_BMM_ENUMERATION"));
    let mut inherit: Vec<String> = class.ancestors.clone();
    inherit.extend(class.ancestor_defs.values().map(|g| {
        assert!(
            !g.generic_parameters.is_empty(),
            "{}: a generic ancestor has parameters",
            class.name
        );
        g.root_type.clone()
    }));
    Table {
        name: class.name.clone(),
        generics: class
            .generic_parameter_defs
            .values()
            .map(|g| g.name.clone())
            .collect(),
        is_enumeration,
        is_abstract: class.is_abstract,
        inherit: if is_enumeration { Vec::new() } else { inherit },
        attributes: class.properties.values().map(Property::attribute).collect(),
        literals: class.item_names.clone(),
    }
}
