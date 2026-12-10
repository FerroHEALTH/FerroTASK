// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's materialised runtime model: a materialised work plan keeps
//! its definition and copies each top-level task plan, and no type of the
//! model is named as a TP `M_*` class.

use std::path::Path;

use ferrotask_tp::materialised::MaterialisedWorkPlan;
use ferrotask_tp::read::read_work_plan;

fn plan() -> openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/decision_group.json");
    read_work_plan(&std::fs::read(path).expect("the case reads"))
        .expect("the case reads onto the model")
}

#[test]
fn materialisation_keeps_the_definition_and_copies_each_top_level_task_plan() {
    let definition = plan();
    let materialised = MaterialisedWorkPlan::new(definition.clone());
    assert_eq!(
        materialised.definition(),
        &definition,
        "the definition is kept as read"
    );
    let defined = definition.top_level_plans.as_deref().unwrap_or_default();
    assert_eq!(
        materialised.task_plans().len(),
        defined.len(),
        "one per top-level plan"
    );
    for (got, want) in materialised.task_plans().iter().zip(defined) {
        assert_eq!(
            got.plan().definition,
            want.definition,
            "the task group is copied"
        );
        assert_eq!(got.plan().uid, want.uid, "the task plan keeps its uid");
    }
}

#[test]
fn no_type_of_the_materialised_model_is_named_as_an_m_class() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/materialised.rs");
    let file = syn::parse_file(&std::fs::read_to_string(path).expect("the module reads"))
        .expect("the module parses");
    for item in file.items {
        let (name, attrs) = match &item {
            syn::Item::Struct(s) => (s.ident.to_string(), &s.attrs),
            syn::Item::Enum(e) => (e.ident.to_string(), &e.attrs),
            _ => continue,
        };
        let m_class = name
            .strip_prefix('M')
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()));
        assert!(!m_class, "{name} is named as a TP materialised class");
        assert!(
            !attrs
                .iter()
                .any(|a| a.path().is_ident("doc") && matches!(a.meta, syn::Meta::List(_))),
            "{name} carries a doc alias"
        );
    }
}
