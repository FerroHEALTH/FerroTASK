// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `P_BMM` 2.4 objects both schemas are built from (LANG development,
//! `bmm_persistence`).

use crate::json::{Json, Obj};
use crate::text::type_argument;

/// Whether a `List` property's cardinality lower bound follows the row's
/// cardinality (`1..1` gives 1, otherwise 0) or is always 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListLower {
    /// The lower bound is 1 whatever the row says.
    AlwaysOne,
    /// The lower bound is 1 for `1..1` and 0 otherwise.
    FromCardinality,
}

/// The generic roots a single property may have besides `List`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Generics(pub(crate) &'static [&'static str]);

/// One property of a class from its name, type, cardinality and
/// documentation.
pub(crate) fn property(
    name: &str,
    ty: &str,
    card: &str,
    doc: String,
    lower: ListLower,
    generics: Generics,
) -> Json {
    let mandatory = card == "1..1";
    let mut o = Obj::default();
    if let Some(item) = type_argument(ty, "List") {
        let lo = match lower {
            ListLower::AlwaysOne => 1,
            ListLower::FromCardinality => u32::from(mandatory),
        };
        o = o
            .put("_type", Json::str("P_BMM_CONTAINER_PROPERTY"))
            .put("name", Json::str(name))
            .put("documentation", Json::str(doc))
            .put(
                "type_def",
                Obj::default()
                    .put("container_type", Json::str("List"))
                    .put("type", Json::str(item))
                    .done(),
            )
            .put(
                "cardinality",
                Obj::default()
                    .put("lower", Json::Int(lo))
                    .put("upper_unbounded", Json::Bool(true))
                    .done(),
            );
    } else if let Some((root, args)) = generic(ty, generics) {
        o = o
            .put("_type", Json::str("P_BMM_GENERIC_PROPERTY"))
            .put("name", Json::str(name))
            .put("documentation", Json::str(doc))
            .put(
                "type_def",
                Obj::default()
                    .put("root_type", Json::str(root))
                    .put("generic_parameters", Json::strs(&args))
                    .done(),
            );
    } else {
        o = o
            .put("_type", Json::str("P_BMM_SINGLE_PROPERTY"))
            .put("name", Json::str(name))
            .put("documentation", Json::str(doc))
            .put("type", Json::str(ty));
    }
    if mandatory {
        o = o.put("is_mandatory", Json::Bool(true));
    }
    o.done()
}

/// The root and the comma-separated arguments of `ty` when its root is one
/// of `generics`.
fn generic(ty: &str, generics: Generics) -> Option<(&str, Vec<String>)> {
    generics.0.iter().find_map(|root| {
        type_argument(ty, root).map(|args| {
            (
                *root,
                args.split(',').map(|a| a.trim().to_owned()).collect(),
            )
        })
    })
}

/// The root and the arguments of any generic type `root<args>`, its root a
/// word.
fn any_generic(ty: &str) -> Option<(&str, Vec<String>)> {
    let (root, rest) = ty.split_once('<')?;
    let args = rest.strip_suffix('>').filter(|a| !a.is_empty())?;
    let word = !root.is_empty() && root.chars().all(|c| c.is_alphanumeric() || c == '_');
    word.then(|| (root, args.split(',').map(|a| a.trim().to_owned()).collect()))
}

/// The result type of a function. With `all_generics` a generic type other
/// than `List` is written as such; without it, as a simple type.
pub(crate) fn result_type(ty: &str, all_generics: bool) -> Json {
    if let Some(item) = type_argument(ty, "List") {
        return Obj::default()
            .put("_type", Json::str("P_BMM_CONTAINER_TYPE"))
            .put("container_type", Json::str("List"))
            .put("type", Json::str(item))
            .done();
    }
    if all_generics && let Some((root, args)) = any_generic(ty) {
        return Obj::default()
            .put("_type", Json::str("P_BMM_GENERIC_TYPE"))
            .put("root_type", Json::str(root))
            .put("generic_parameters", Json::strs(&args))
            .done();
    }
    Obj::default()
        .put("_type", Json::str("P_BMM_SIMPLE_TYPE"))
        .put("type", Json::str(ty))
        .done()
}

/// A function parameter. With `all_generics` a `List` or other generic type
/// is written as such; without it, every parameter is a single one.
pub(crate) fn parameter(name: &str, ty: &str, all_generics: bool) -> Json {
    if all_generics {
        if let Some(item) = type_argument(ty, "List") {
            return Obj::default()
                .put("_type", Json::str("P_BMM_CONTAINER_FUNCTION_PARAMETER"))
                .put("name", Json::str(name))
                .put(
                    "type_def",
                    Obj::default()
                        .put("container_type", Json::str("List"))
                        .put("type", Json::str(item))
                        .done(),
                )
                .done();
        }
        if let Some((root, args)) = any_generic(ty) {
            return Obj::default()
                .put("_type", Json::str("P_BMM_GENERIC_FUNCTION_PARAMETER"))
                .put("name", Json::str(name))
                .put(
                    "type_def",
                    Obj::default()
                        .put("root_type", Json::str(root))
                        .put("generic_parameters", Json::strs(&args))
                        .done(),
                )
                .done();
        }
    }
    Obj::default()
        .put("_type", Json::str("P_BMM_SINGLE_FUNCTION_PARAMETER"))
        .put("name", Json::str(name))
        .put("type", Json::str(ty))
        .done()
}

/// A string enumeration.
pub(crate) fn enumeration(name: &str, doc: String, items: &[String]) -> Json {
    Obj::default()
        .put("_type", Json::str("P_BMM_ENUMERATION_STRING"))
        .put("name", Json::str(name))
        .put("documentation", Json::str(doc))
        .put("ancestors", Json::strs(&["String"]))
        .put("item_names", Json::strs(items))
        .done()
}

/// The parts of a class definition, in the order a schema writes them.
#[derive(Debug, Default)]
pub(crate) struct ClassParts {
    /// The class name.
    pub(crate) name: String,
    /// Its documentation.
    pub(crate) documentation: String,
    /// Its ancestors.
    pub(crate) ancestors: Vec<String>,
    /// Whether it is abstract.
    pub(crate) is_abstract: bool,
    /// Its properties, in table order.
    pub(crate) properties: Vec<(String, Json)>,
    /// Its functions, in table order.
    pub(crate) functions: Vec<(String, Json)>,
    /// Its invariants by name, in table order.
    pub(crate) invariants: Vec<(String, Json)>,
}

impl ClassParts {
    /// The class definition object.
    pub(crate) fn into_json(self) -> Json {
        let nonempty = |v: Vec<(String, Json)>| (!v.is_empty()).then_some(Json::Obj(v));
        Obj::default()
            .put("name", Json::str(self.name))
            .put("documentation", Json::str(self.documentation))
            .put_some(
                "ancestors",
                (!self.ancestors.is_empty()).then(|| Json::strs(&self.ancestors)),
            )
            .put_some("is_abstract", self.is_abstract.then_some(Json::Bool(true)))
            .put_some("properties", nonempty(self.properties))
            .put_some("functions", nonempty(self.functions))
            .put_some("invariants", nonempty(self.invariants))
            .done()
    }
}

/// Inserts `(key, value)`, replacing an earlier member of the same key in
/// its place, as a later table row with the same name replaces an earlier.
pub(crate) fn upsert(members: &mut Vec<(String, Json)>, key: &str, value: Json) {
    if let Some(slot) = members.iter_mut().find(|(k, _)| k == key) {
        slot.1 = value;
    } else {
        members.push((key.to_owned(), value));
    }
}
