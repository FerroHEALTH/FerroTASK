// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! ADL2 templates of PROC 2.0.0 definitions (draft, "Archetypes and
//! templates of definitions"): a `WORK_PLAN` template loads, validates
//! against the RM extended by the draft's class table and compiles to an
//! OPT2 through `openehr-adl`, and each kind of refusal names its artefact.

use ferrotask_tp::template::{PROC_RM, TemplateRefusal, Templates};
use openehr_adl::validate::catalogue::ValidationCode;
use openehr_adl::validate::rm::{ProductionRmModel, RmModel};

const ARCHETYPE: &str = include_str!(
    "../../../../conformance/tp-cases/templates/openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0.adls"
);
const TEMPLATE: &str = include_str!(
    "../../../../conformance/tp-cases/templates/openEHR-PROC-WORK_PLAN.sepsis_screening_ward.v1.0.0.adlt"
);
const ARCHETYPE_ID: &str = "openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0";
const TEMPLATE_ID: &str = "openEHR-PROC-WORK_PLAN.sepsis_screening_ward.v1.0.0";
const PATTERN: &str =
    r"org\.example\.hospital::openEHR-PROC-WORK_PLAN\.sepsis_[a-z_]+\.v1\.[0-9]+\.[0-9]+";

#[test]
fn a_work_plan_template_loads_validates_and_compiles_to_an_opt2() {
    // The template comes first: every source is parsed before any is
    // validated, so it finds its parent whatever the order.
    let templates = Templates::load([TEMPLATE, ARCHETYPE]).unwrap();
    assert_eq!(
        vec![TEMPLATE_ID],
        templates.template_ids().collect::<Vec<_>>()
    );
    let opt = templates.operational(TEMPLATE_ID).unwrap();
    assert_eq!(TEMPLATE_ID, opt.archetype_id.to_string());
    let printed = format!("{:?}", opt.definition);
    assert!(printed.contains("\"WORK_PLAN\""), "the root is a WORK_PLAN");
    for rm_type in ["TASK_PLAN", "TASK_GROUP", "HAND_OFF_TASK", "DEFINITION_ID"] {
        assert!(printed.contains(&format!("\"{rm_type}\"")), "{rm_type}");
    }
    let pattern = format!("{PATTERN:?}");
    assert!(
        printed.contains(pattern.trim_matches('"')),
        "the C_STRING pattern on target_definition reaches the OPT2"
    );
    assert_eq!(
        None,
        templates.operational(ARCHETYPE_ID),
        "an archetype compiles to no OPT2"
    );
}

#[test]
fn the_draft_classes_are_admitted_only_by_the_extended_model() {
    for rm_type in ["WORK_PLAN", "TASK_PLAN", "HAND_OFF_TASK", "DEFINITION_ID"] {
        assert!(PROC_RM.type_exists(rm_type), "{rm_type}");
        assert!(!ProductionRmModel.type_exists(rm_type), "{rm_type}");
    }
    assert_eq!(Some(true), PROC_RM.conforms("HAND_OFF_TASK", "PLAN_ITEM"));
    assert_eq!(Some(true), PROC_RM.conforms("WORK_PLAN", "PROC_DEFINITION"));
    assert_eq!(Some(true), PROC_RM.conforms("TASK_PLAN", "LOCATABLE"));
}

#[test]
fn an_attribute_the_draft_does_not_define_is_refused_with_its_path() {
    let wrong = ARCHETYPE.replace("target_definition matches", "target matches");
    let Err(TemplateRefusal::Invalid {
        archetype_id,
        issues,
    }) = Templates::load([wrong.as_str(), TEMPLATE])
    else {
        panic!("an undefined attribute is refused");
    };
    assert_eq!(ARCHETYPE_ID, archetype_id);
    let [issue] = issues.as_slice() else {
        panic!("one error: {issues:?}");
    };
    assert_eq!(ValidationCode::Vcarm, issue.code);
    assert!(
        issue
            .path
            .as_deref()
            .is_some_and(|path| path.contains("id9")),
        "the path names the hand-off: {issue:?}"
    );
}

#[test]
fn a_class_the_draft_does_not_define_is_refused() {
    let wrong = ARCHETYPE.replace("HAND_OFF_TASK[id9]", "HAND_OVER_TASK[id9]");
    let Err(TemplateRefusal::Invalid { issues, .. }) = Templates::load([wrong.as_str()]) else {
        panic!("an undefined class is refused");
    };
    assert!(
        issues
            .iter()
            .any(|issue| issue.code == ValidationCode::Vcorm),
        "{issues:?}"
    );
}

#[test]
fn a_source_that_is_no_adl2_is_refused_by_its_position() {
    let Err(TemplateRefusal::Syntax { index, errors }) =
        Templates::load([ARCHETYPE, "template (adl_version=2.0.6"])
    else {
        panic!("a syntax error is refused");
    };
    assert_eq!(1, index);
    assert_ne!(0, errors.len(), "the syntax errors are named");
}

#[test]
fn a_template_whose_parent_is_missing_does_not_load() {
    let Err(TemplateRefusal::Invalid {
        archetype_id,
        issues,
    }) = Templates::load([TEMPLATE])
    else {
        panic!("a template with no parent is refused");
    };
    assert_eq!(TEMPLATE_ID, archetype_id);
    assert_eq!(
        vec![ValidationCode::Vasid],
        issues.iter().map(|issue| issue.code).collect::<Vec<_>>(),
        "the stated parent is not in the set"
    );
}
