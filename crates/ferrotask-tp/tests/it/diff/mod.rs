// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The diff test of `docs/architecture.md` section 4.1: the class tables of
//! the patched TP text (§5, §6 and §10) against the BMM `openehr-proc` is
//! generated from, and the BMM against the generated model. Every class and
//! attribute of the tables is in the BMM with its multiplicity and type, and
//! every generated type carries the BMM's attributes, but for the exceptions
//! [`EXCEPTIONS`] declares, each citing its `errata` issue. An exception that
//! matches no real difference fails too. No specification governs the test:
//! our own design.

mod bmm;
mod model;
mod tables;

use std::collections::{BTreeMap, BTreeSet};

use bmm::Bmm;
use model::Model;
use tables::{Attribute, Patched, Table};

/// A difference between the patched class tables and the BMM and model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Difference {
    /// A class the tables name `from`, which the BMM and the model name `to`.
    RenameClass {
        from: &'static str,
        to: &'static str,
    },
    /// A table attribute the BMM and the model leave out.
    DropAttribute {
        class: &'static str,
        attribute: &'static str,
    },
    /// A class of the BMM and the model that no compared table defines.
    AddClass { class: &'static str },
}

/// A declared difference and the FerroTASK `errata` issue that records it.
#[derive(Debug, Clone, Copy)]
struct Exception {
    difference: Difference,
    errata: u32,
}

/// The one exception table of the diff test.
const EXCEPTIONS: &[Exception] = &[
    Exception {
        difference: Difference::RenameClass {
            from: "EVENT",
            to: "TP_EVENT",
        },
        errata: ERRATA_MODEL,
    },
    Exception {
        difference: Difference::AddClass {
            class: "VALUE_SNAPSHOT",
        },
        errata: ERRATA_MODEL,
    },
];

/// The `errata` issue of the generated model's choices that the TP text does
/// not state.
const ERRATA_MODEL: u32 = 382;

/// A class outside TP: its name, its ancestors, and its attributes as name
/// and whether it is mandatory.
type External = (
    &'static str,
    &'static [&'static str],
    &'static [(&'static str, bool)],
);

/// What a TP class inherits from a class outside TP: RM 1.1.0 `LOCATABLE`
/// and `CONTENT_ITEM` (Common IM §3.2, EHR IM §6.2) and `AUTHORED_RESOURCE`
/// (Common IM §6.2), each with its ancestors and its attributes as name and
/// whether it is mandatory; `String` and `Integer` are an enumeration's base.
const EXTERNAL: &[External] = &[
    (
        "LOCATABLE",
        &[],
        &[
            ("name", true),
            ("archetype_node_id", true),
            ("uid", false),
            ("links", false),
            ("archetype_details", false),
            ("feeder_audit", false),
        ],
    ),
    ("CONTENT_ITEM", &["LOCATABLE"], &[]),
    (
        "AUTHORED_RESOURCE",
        &[],
        &[
            ("original_language", true),
            ("is_controlled", false),
            ("translations", false),
            ("description", false),
            ("revision_history", false),
        ],
    ),
    ("String", &[], &[]),
    ("Integer", &[], &[]),
];

/// `text` with every whole identifier `renames` names replaced.
fn rename(text: &str, renames: &BTreeMap<&str, &str>) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain(std::iter::once('\0')) {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            out.push_str(renames.get(word.as_str()).copied().unwrap_or(&word));
            word.clear();
            if c != '\0' {
                out.push(c);
            }
        }
    }
    out
}

/// Every difference between the tables and the BMM, and between the BMM and
/// the model, that `exceptions` does not declare, and every exception that
/// matches nothing.
fn check(tables: &[Table], bmm: &Bmm, model: &Model, exceptions: &[Exception]) -> Vec<String> {
    let mut diffs = Vec::new();
    let mut used = BTreeSet::new();
    let renames: BTreeMap<&str, &str> = exceptions
        .iter()
        .filter_map(|e| match e.difference {
            Difference::RenameClass { from, to } => Some((from, to)),
            _ => None,
        })
        .collect();
    let mut named = BTreeSet::new();
    for table in tables {
        let mut want = table.clone();
        want.name = rename(&table.name, &renames);
        want.inherit = table.inherit.iter().map(|a| rename(a, &renames)).collect();
        for a in &mut want.attributes {
            a.type_name = rename(&a.type_name, &renames);
        }
        for (i, e) in exceptions.iter().enumerate() {
            match e.difference {
                Difference::RenameClass { from, .. } if table.name == from => {
                    used.insert(i);
                }
                Difference::DropAttribute { class, attribute } if table.name == class => {
                    let before = want.attributes.len();
                    want.attributes.retain(|a| a.name != attribute);
                    if want.attributes.len() < before {
                        used.insert(i);
                    }
                }
                _ => {}
            }
        }
        named.insert(want.name.clone());
        match bmm.classes.get(&want.name) {
            Some(got) => diffs.extend(compare(&want, got)),
            None => diffs.push(format!("{}: in the tables, not in the BMM", want.name)),
        }
    }
    for (i, e) in exceptions.iter().enumerate() {
        if let Difference::AddClass { class } = e.difference
            && bmm.classes.contains_key(class)
            && !named.contains(class)
        {
            named.insert(class.to_owned());
            used.insert(i);
        }
    }
    for name in bmm.classes.keys() {
        if !named.contains(name) {
            diffs.push(format!("{name}: in the BMM, not in the tables"));
        }
    }
    diffs.extend(compare_model(bmm, model));
    for (i, e) in exceptions.iter().enumerate() {
        if !used.contains(&i) {
            diffs.push(format!(
                "{:?} (#{}) matches no difference",
                e.difference, e.errata
            ));
        }
    }
    diffs
}

/// The differences between one table and its BMM class.
fn compare(want: &Table, got: &Table) -> Vec<String> {
    let mut diffs = Vec::new();
    let n = &want.name;
    if want.is_enumeration != got.is_enumeration {
        diffs.push(format!(
            "{n}: enumeration {}, table {}",
            got.is_enumeration, want.is_enumeration
        ));
    }
    if want.is_enumeration {
        if want.literals != got.literals {
            diffs.push(format!(
                "{n}: literals {:?}, table {:?}",
                got.literals, want.literals
            ));
        }
        return diffs;
    }
    if want.is_abstract != got.is_abstract {
        diffs.push(format!(
            "{n}: abstract {}, table {}",
            got.is_abstract, want.is_abstract
        ));
    }
    if want.generics != got.generics {
        diffs.push(format!(
            "{n}: generics {:?}, table {:?}",
            got.generics, want.generics
        ));
    }
    let sorted = |v: &[String]| v.iter().cloned().collect::<BTreeSet<_>>();
    if sorted(&want.inherit) != sorted(&got.inherit) {
        diffs.push(format!(
            "{n}: ancestors {:?}, table {:?}",
            got.inherit, want.inherit
        ));
    }
    let attributes = |v: &[Attribute]| v.iter().cloned().collect::<BTreeSet<_>>();
    let (w, g) = (attributes(&want.attributes), attributes(&got.attributes));
    for a in w.difference(&g) {
        diffs.push(format!(
            "{n}.{}: the table's {a:?} is not in the BMM",
            a.name
        ));
    }
    for a in g.difference(&w) {
        diffs.push(format!(
            "{n}.{}: the BMM's {a:?} is not in the table",
            a.name
        ));
    }
    diffs
}

/// Every attribute of `class`, inherited ones included, as name and whether
/// it is mandatory.
fn flatten(class: &str, bmm: &Bmm) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    if let Some(table) = bmm.classes.get(class) {
        for ancestor in &table.inherit {
            out.extend(flatten(ancestor, bmm));
        }
        out.extend(
            table
                .attributes
                .iter()
                .map(|a| (a.name.clone(), a.mandatory)),
        );
    } else {
        let (_, ancestors, attributes) = EXTERNAL
            .iter()
            .find(|(name, ..)| *name == class)
            .unwrap_or_else(|| {
                panic!("{class}: an ancestor outside TP that EXTERNAL does not list")
            });
        for ancestor in *ancestors {
            out.extend(flatten(ancestor, bmm));
        }
        out.extend(attributes.iter().map(|(a, m)| ((*a).to_owned(), *m)));
    }
    out
}

/// The differences between the BMM's classes and the generated types.
fn compare_model(bmm: &Bmm, model: &Model) -> Vec<String> {
    let mut diffs = Vec::new();
    for (name, class) in &bmm.classes {
        if class.is_enumeration || class.is_abstract {
            if !model.enums.contains(name) {
                diffs.push(format!("{name}: no generated enum"));
            }
            if model.structs.contains_key(name) {
                diffs.push(format!(
                    "{name}: a generated struct for an abstract class or enumeration"
                ));
            }
            continue;
        }
        let Some(fields) = model.structs.get(name) else {
            diffs.push(format!("{name}: no generated struct"));
            continue;
        };
        let want: BTreeMap<String, bool> = flatten(name, bmm)
            .into_iter()
            .map(|(a, mandatory)| (a, !mandatory))
            .collect();
        if *fields != want {
            diffs.push(format!(
                "{name}: generated fields (name, optional) {fields:?}, BMM {want:?}"
            ));
        }
    }
    for name in model.structs.keys().chain(&model.enums) {
        if !bmm.classes.contains_key(name) {
            diffs.push(format!("{name}: generated, not in the BMM"));
        }
    }
    diffs
}

#[test]
fn the_patched_tables_match_the_bmm_and_the_generated_model_but_for_the_declared_exceptions() {
    let patched = Patched::apply();
    let diffs = check(&patched.tables(), &Bmm::load(), &Model::load(), EXCEPTIONS);
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

/// The three inputs of the diff test, read once per case.
fn inputs() -> (Vec<Table>, Bmm, Model) {
    (Patched::apply().tables(), Bmm::load(), Model::load())
}

#[test]
fn the_reader_sees_the_patched_task_notification_record_table() {
    let tables = Patched::apply().tables();
    let record = tables
        .iter()
        .find(|t| t.name == "TASK_NOTIFICATION_RECORD")
        .expect("TP §10 includes the table");
    let names: Vec<&str> = record.attributes.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        ["receiver", "receiver_task_plan", "details"],
        "{record:?}"
    );
    assert_eq!(
        record.attributes[2].type_name, "Hash<String,String>",
        "{record:?}"
    );
}

#[test]
fn an_attribute_the_bmm_lacks_is_reported_on_both_sides() {
    let (tables, mut bmm, model) = inputs();
    bmm.classes
        .get_mut("DECISION_GROUP")
        .expect("DECISION_GROUP")
        .attributes
        .retain(|a| a.name != "value");
    let diffs = check(&tables, &bmm, &model, EXCEPTIONS);
    assert_eq!(diffs.len(), 2, "{diffs:#?}");
    assert!(
        diffs[0].starts_with("DECISION_GROUP.value: the table's"),
        "{diffs:#?}"
    );
    assert!(
        diffs[1].starts_with("DECISION_GROUP: generated fields"),
        "{diffs:#?}"
    );
}

#[test]
fn a_generated_field_the_bmm_lacks_is_reported() {
    let (tables, bmm, mut model) = inputs();
    let fields = model
        .structs
        .get_mut("TASK_NOTIFICATION_RECORD")
        .expect("TASK_NOTIFICATION_RECORD");
    fields.remove("receiver");
    fields.insert("reciever".to_owned(), false);
    let diffs = check(&tables, &bmm, &model, EXCEPTIONS);
    assert_eq!(diffs.len(), 1, "{diffs:#?}");
    assert!(
        diffs[0].starts_with("TASK_NOTIFICATION_RECORD: generated fields"),
        "{diffs:#?}"
    );
}

#[test]
fn a_declared_drop_covers_its_attribute_and_an_unmatched_one_fails() {
    let (tables, mut bmm, mut model) = inputs();
    bmm.classes
        .get_mut("TASK_PLAN")
        .expect("TASK_PLAN")
        .attributes
        .retain(|a| a.name != "guideline");
    model
        .structs
        .get_mut("TASK_PLAN")
        .expect("TASK_PLAN")
        .remove("guideline");
    let mut exceptions = EXCEPTIONS.to_vec();
    exceptions.push(Exception {
        difference: Difference::DropAttribute {
            class: "TASK_PLAN",
            attribute: "guideline",
        },
        errata: 1,
    });
    assert_eq!(
        check(&tables, &bmm, &model, &exceptions),
        Vec::<String>::new(),
        "the drop is declared"
    );
    exceptions.push(Exception {
        difference: Difference::DropAttribute {
            class: "TASK_PLAN",
            attribute: "no_such_attribute",
        },
        errata: 1,
    });
    let diffs = check(&tables, &bmm, &model, &exceptions);
    assert_eq!(diffs.len(), 1, "{diffs:#?}");
    assert!(diffs[0].contains("matches no difference"), "{diffs:#?}");
}

#[test]
fn a_class_the_tables_do_not_define_needs_its_exception() {
    let (tables, bmm, model) = inputs();
    let exceptions: Vec<Exception> = EXCEPTIONS
        .iter()
        .copied()
        .filter(|e| !matches!(e.difference, Difference::AddClass { .. }))
        .collect();
    let diffs = check(&tables, &bmm, &model, &exceptions);
    assert_eq!(
        diffs,
        ["VALUE_SNAPSHOT: in the BMM, not in the tables"],
        "{diffs:#?}"
    );
}
