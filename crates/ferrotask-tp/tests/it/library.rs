// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The loaded set (PROC 2.0.0 draft, "Definition operations", rule D8), and
//! the task definitions a work plan's tasks refine (D5).

#![expect(
    clippy::disallowed_types,
    reason = "a test edits the worked example's canonical JSON member by member"
)]

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::refusal::Rule;
use ferrotask_tp::template::Templates;
use serde_json::{Value, json};

use crate::support::{EXAMPLE, Modules, TRUST, at, example, published, validate_in};

const ID: &str = "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0-rc.1";
const RELEASED: &str = "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0";
const CULTURES: &str = "/plans/0/body/members/1/branches/0/body/members/0";
const TAKE_BLOODS: &str = "org.example.hospital::openEHR-PROC-TASK_DEFINITION.take_bloods.v1.0.0";

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("writes")
}

fn refused_rule(result: Result<impl std::fmt::Debug, LoadError>) -> Rule {
    match result {
        Err(LoadError::Refused(found)) => {
            assert_eq!(found.len(), 1, "{found:#?}");
            found[0].rule()
        }
        other => panic!("expected one refusal, got {other:?}"),
    }
}

fn task_definition(kind: &str) -> Value {
    json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {"_type": "DEFINITION_ID", "value": TAKE_BLOODS},
        "name": {"_type": "DV_TEXT", "value": "Take bloods"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "task_kind": kind
    })
}

#[test]
fn the_worked_example_loads_keyed_by_its_content_hash() {
    let mut library = Library::default();
    let modules = Modules::example();
    let hash = library
        .load(
            EXAMPLE,
            &modules,
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("loads")
        .hash();
    assert!(
        hash.to_string().starts_with("sha-256:"),
        "the hash names its algorithm"
    );
    let again = library
        .load(
            &bytes(&example()),
            &modules,
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("the same content loads again")
        .hash();
    assert_eq!(hash, again, "the same content has the same hash");
    assert_eq!(library.ids().collect::<Vec<_>>(), vec![ID], "one version");
}

#[test]
fn d8_other_content_under_a_loaded_identifier_is_refused() {
    let mut library = Library::default();
    let modules = Modules::example();
    library
        .load(
            EXAMPLE,
            &modules,
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("loads");
    let mut changed = example();
    changed["name"]["value"] = "Sepsis screening, edited".into();
    assert_eq!(
        refused_rule(library.load(
            &bytes(&changed),
            &modules,
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )),
        Rule::D8
    );
    assert_eq!(
        library.get(ID).expect("still loaded").definition(),
        &ferrotask_tp::read::read(EXAMPLE).expect("reads"),
        "the loaded version is unchanged"
    );
}

#[test]
fn d8_published_moves_to_deprecated() {
    let mut library = Library::default();
    library
        .load(
            &bytes(&published()),
            &Modules::example(),
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("loads");
    library
        .set_lifecycle_state(RELEASED, "deprecated")
        .expect("allowed");
    assert_eq!(
        library.get(RELEASED).unwrap().lifecycle_state(),
        Some("deprecated")
    );
}

#[test]
fn d8_a_move_that_changes_the_required_modifier_is_refused() {
    let mut library = Library::default();
    let candidate = example();
    assert_eq!(
        Some("release_candidate"),
        candidate["description"]["lifecycle_state"].as_str()
    );
    library
        .load(
            &bytes(&candidate),
            &Modules::example(),
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("loads");
    assert_eq!(
        refused_rule(library.set_lifecycle_state(ID, "published")),
        Rule::D8
    );
    assert_eq!(
        library.get(ID).unwrap().lifecycle_state(),
        Some("release_candidate")
    );
}

#[test]
fn a_task_refines_a_loaded_task_definition_of_its_class() {
    let mut library = Library::default();
    let modules = Modules::example();
    library
        .load(
            &bytes(&task_definition("PERFORMABLE_TASK")),
            &modules,
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("the task definition loads");
    let mut plan = example();
    at(&mut plan, CULTURES)["definition_ref"] =
        json!({"_type": "DEFINITION_ID", "value": TAKE_BLOODS});
    validate_in(&library, &TRUST, &modules, &plan).expect("the refining task checks");
}

#[test]
fn d5_a_task_of_another_class_than_its_definition_is_refused() {
    let mut library = Library::default();
    let modules = Modules::example();
    library
        .load(
            &bytes(&task_definition("SYSTEM_REQUEST_TASK")),
            &modules,
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("the task definition loads");
    let mut plan = example();
    at(&mut plan, CULTURES)["definition_ref"] =
        json!({"_type": "DEFINITION_ID", "value": TAKE_BLOODS});
    assert_eq!(
        refused_rule(validate_in(&library, &TRUST, &modules, &plan)),
        Rule::D5
    );
}

#[test]
fn d5_a_task_definition_that_is_not_loaded_is_refused() {
    let mut plan = example();
    at(&mut plan, CULTURES)["definition_ref"] =
        json!({"_type": "DEFINITION_ID", "value": TAKE_BLOODS});
    assert_eq!(
        refused_rule(validate_in(
            &Library::default(),
            &TRUST,
            &Modules::example(),
            &plan
        )),
        Rule::D5
    );
}

#[test]
fn d1_a_task_definition_for_a_hand_off_is_refused() {
    let library = Library::default();
    let result = library.validate(
        &bytes(&task_definition("HAND_OFF_TASK")),
        &Modules::default(),
        &ProcExpressions,
        &Templates::default(),
        &*TRUST,
    );
    assert_eq!(refused_rule(result), Rule::D1);
}

#[test]
fn d8_a_move_named_outside_the_five_states_is_refused() {
    use ferrotask_tp::library::admits_move;
    assert!(admits_move("published", "deprecated"));
    assert!(admits_move("development", "rejected"));
    assert!(admits_move("release_candidate", "rejected"));
    for (from, to) in [
        ("Published", "deprecated"),
        ("published", "Deprecated"),
        ("release-candidate", "rejected"),
        ("development", "abandoned"),
        ("unmanaged", "rejected"),
        ("", "rejected"),
    ] {
        assert!(!admits_move(from, to), "{from} to {to}");
    }
}

#[test]
fn a_work_plan_depends_on_each_definition_its_tasks_name_once() {
    let mut plan = example();
    for task in [
        CULTURES,
        "/plans/0/body/members/1/branches/0/body/members/1",
    ] {
        at(&mut plan, task).as_object_mut().unwrap().insert(
            String::from("definition_ref"),
            json!({"_type": "DEFINITION_ID", "value": TAKE_BLOODS}),
        );
    }
    let read = ferrotask_tp::read::read(&bytes(&plan)).unwrap();
    assert_eq!(
        vec![TAKE_BLOODS],
        ferrotask_tp::derived::dependencies(&read)
            .into_iter()
            .collect::<Vec<_>>()
    );
    let unreferenced = ferrotask_tp::read::read(EXAMPLE).unwrap();
    assert!(ferrotask_tp::derived::dependencies(&unreferenced).is_empty());
}

#[test]
fn a_task_definition_depends_on_nothing() {
    let read = ferrotask_tp::read::read(&bytes(&task_definition("PERFORMABLE_TASK"))).unwrap();
    assert!(ferrotask_tp::derived::dependencies(&read).is_empty());
}

fn load_with_priority(expression: &str) -> Result<(), LoadError> {
    let mut definition = task_definition("PERFORMABLE_TASK");
    definition["priority"] = json!({"_type": "CONTEXT_EXPRESSION", "expression": expression});
    Library::default()
        .load(
            &bytes(&definition),
            &Modules::example(),
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .map(|_| ())
}

#[test]
fn a_task_definition_priority_in_the_task_priority_group_loads() {
    // NOTE: PROC 2.0.0 draft, "The expression profile": `[openehr::<code>]` stands for a `task priority` code.
    load_with_priority("[openehr::stat]").expect("the task definition loads");
}

#[test]
fn d4_a_task_definition_priority_of_another_type_is_refused() {
    // NOTE: PROC 2.0.0 draft, TASK_DEFINITION.priority: an expression of type `Terminology_code`, checked by D4.
    let Err(LoadError::Refused(found)) = load_with_priority("1 + 1") else {
        panic!("an Integer priority is refused");
    };
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule(), Rule::D4);
    assert_eq!(found[0].path, "/priority/expression");
}

#[test]
fn d4_a_task_definition_priority_code_outside_the_group_is_refused() {
    let Err(LoadError::Refused(found)) = load_with_priority("[openehr::elective]") else {
        panic!("a code outside the group is refused");
    };
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule(), Rule::D4);
    assert_eq!(found[0].path, "/priority/expression");
}
