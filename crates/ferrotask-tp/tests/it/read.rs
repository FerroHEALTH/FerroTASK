// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reader: canonical JSON onto the generated model (PROC 2.0.0 draft,
//! "Serialisation").

use ferrotask_tp::depth::MAX_DEPTH;
use ferrotask_tp::read::{ReadErrorKind, read};
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use crate::support::{EXAMPLE, at, example};

#[test]
fn the_worked_example_reads_onto_the_generated_model() {
    let definition = read(EXAMPLE).expect("the worked example reads");
    let ProcDefinition::WorkPlan(plan) = definition else {
        panic!("the example is a WORK_PLAN");
    };
    assert_eq!(plan.plans.len(), 1, "one task plan");
    assert_eq!(plan.plans[0].id, "screening", "the task plan's id");
}

#[test]
fn a_member_the_model_does_not_define_is_refused_with_its_pointer() {
    let mut document = example();
    at(&mut document, "/plans/0/body/members/0")["deadline"] = "PT1H".into();
    let error = read(&serde_json::to_vec(&document).unwrap()).expect_err("refused");
    assert!(matches!(error.kind(), ReadErrorKind::Model(_)), "{error}");
    assert_eq!(
        error.pointer(),
        "/plans/0/body/members/0/deadline",
        "the member's place"
    );
}

#[test]
fn a_type_the_slot_does_not_admit_is_refused() {
    let mut document = example();
    at(&mut document, "/plans/0/body/members/0")["_type"] = "TASK_PLAN".into();
    let error = read(&serde_json::to_vec(&document).unwrap()).expect_err("refused");
    assert!(matches!(error.kind(), ReadErrorKind::Model(_)), "{error}");
}

#[test]
fn text_that_is_not_json_is_refused() {
    let error = read(b"{\"_type\": ").expect_err("refused");
    assert!(matches!(error.kind(), ReadErrorKind::NotJson(_)), "{error}");
}

#[test]
fn a_document_deeper_than_the_bound_is_refused_before_the_typed_read() {
    let deep = "[".repeat(MAX_DEPTH + 1) + &"]".repeat(MAX_DEPTH + 1);
    let error = read(deep.as_bytes()).expect_err("refused");
    assert!(matches!(error.kind(), ReadErrorKind::TooDeep), "{error}");
}
