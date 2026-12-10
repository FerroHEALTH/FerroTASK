// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reader over the vendored corpora as published, before FerroTASK's
//! corpus patches: every guideline reads, written back reads again to the
//! same model, and every expression printed reads to the same tree, except
//! the refusals listed here, each pinned with its pointer and the `errata`
//! issue that records its defect.

use std::path::{Path, PathBuf};

use ferrotask_gdl2::expression::print::{print_assignment, print_expression, print_statement};
use ferrotask_gdl2::expression::{
    parse_action, parse_assignment, parse_condition, parse_predicate,
};
use ferrotask_gdl2::read::error::{ReadError, ReadErrorKind};
use ferrotask_gdl2::read::read_guideline;
use ferrotask_gdl2::write::write_guideline;
use openehr_cds::v2_0::guideline::guideline::Guideline;

const SPECS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/specs");

/// The corpus files the reader refuses as published: file, JSON pointer and
/// refusal, grouped by the `errata` issue that records the defect.
const REFUSED: &[(&str, &str, &str)] = &[
    // #327: a term without text.
    (
        "ABG.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0005/text",
        "MissingMember",
    ),
    (
        "ASSIGN.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0003/text",
        "MissingMember",
    ),
    (
        "Anion_gap.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0013/text",
        "MissingMember",
    ),
    (
        "BSA_Mosteller.v1.gdl2.json",
        "/ontology/term_definitions/da/terms/gt0020/text",
        "MissingMember",
    ),
    (
        "BSA_Mosteller_calculation.v0.0.1.gdl2.json",
        "/ontology/term_definitions/da/terms/gt0020/text",
        "MissingMember",
    ),
    (
        "Bicarbonate_Deficit.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0006/text",
        "MissingMember",
    ),
    (
        "EHMRG.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0012/text",
        "MissingMember",
    ),
    (
        "EORTC_QLQ_C30_Version3.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0095/text",
        "MissingMember",
    ),
    (
        "Hemorrhage_After_Thrombolysis.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0016/text",
        "MissingMember",
    ),
    (
        "IBW.v1.gdl2.json",
        "/ontology/term_definitions/sv/terms/gt0020/text",
        "MissingMember",
    ),
    (
        "MNA.v1.gdl2.json",
        "/ontology/term_definitions/sv/terms/gt0061/text",
        "MissingMember",
    ),
    (
        "NEWS.v0.0.1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "NEWS.v0.0.2.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "NEWS.v0.0.3.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "NEWS.v0.0.4.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "NEWS.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0021/text",
        "MissingMember",
    ),
    (
        "Pediatric_Trauma_BIG_Score.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "Pediatrics_Sirs2.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0140/text",
        "MissingMember",
    ),
    (
        "ROAG.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0024/text",
        "MissingMember",
    ),
    (
        "Rome_IV_Diagnostic_Criteria_For_Child_Aerophagia.v0.0.1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "Rome_IV_Diagnostic_Criteria_For_Cyclic_Vomiting_Syndrome.v0.0.1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "Rome_IV_Diagnostic_Criteria_For_Functional_Dysphagia.v0.0.1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "Rome_IV_Diagnostic_Criteria_for_Functional_Pancreatic_Sphincter_of_Oddi_Disorder.v0.0.1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "Rome_IV_Diagnostic_Criteria_for_Proctalgia_Fugax.v0.0.1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "SSIGN_ccRCC.v1.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0016/text",
        "MissingMember",
    ),
    (
        "rome_iv_child_cyclic_vomiting_syndrome.v0.0.2.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    (
        "rome_iv_child_cyclic_vomiting_syndrome.v0.0.3.gdl2.json",
        "/ontology/term_definitions/en/terms/gt0001/text",
        "MissingMember",
    ),
    // #328: a data binding without type.
    (
        "BSA_Calculation_fired_rule.v1.gdl2.json",
        "/definition/data_bindings/gt0016/type",
        "MissingMember",
    ),
    (
        "BSA_Calculation_without_when_test.v1.gdl2.json",
        "/definition/data_bindings/gt0016/type",
        "MissingMember",
    ),
    (
        "CHA2DS2VASc_diagnosis_review.v1.0.1.gdl2.json",
        "/definition/data_bindings/gt0157/type",
        "MissingMember",
    ),
    (
        "Set_dv_quantity_value_test.v1.gdl2.json",
        "/definition/data_bindings/gt0016/type",
        "MissingMember",
    ),
    (
        "Stroke_prevention_dashboard_case.v1.gdl2.json",
        "/definition/data_bindings/gt0059/type",
        "MissingMember",
    ),
    (
        "math_functions_test.gdl2.json",
        "/definition/data_bindings/gt0002/type",
        "MissingMember",
    ),
    // #329: a description nested in language.
    (
        "use_template_fhir_appointment_set_datetime_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_fhir_appointment_set_with_calculated_datetime.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_fhir_appointment_set_with_current_datetime.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_with_fhir_resources_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_with_ordinal_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_with_quantity_set_calculated_value_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_with_quantity_set_value_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_with_quantity_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    (
        "use_template_with_quantity_twice_set_value_test.v0.1.gdl2.json",
        "/language/description",
        "UnknownMember",
    ),
    // #330: an id unequal to its key.
    (
        "CLIF_C_ACLF_guideline.v1.gdl2.json",
        "/definition/data_bindings/gt00021/id",
        "IdUnequalToKey",
    ),
    (
        "BSA_Calculation.v1.gdl2.json",
        "/definition/data_bindings/gt0017/elements/gt0006/id",
        "IdUnequalToKey",
    ),
    // #331: termId and terminology.
    (
        "ISWT.v16.1.gdl2.json",
        "/ontology/term_bindings/SNOMED CT/bindings/gt0003/termId",
        "UnknownMember",
    ),
    (
        "MELD_3_0.v3.1.gdl2.json",
        "/ontology/term_bindings/LOINC/bindings/gt0005/termId",
        "UnknownMember",
    ),
    (
        "sofa_score_assessment_guideline.v0.9.0.gdl2.json",
        "/ontology/term_bindings/ATC/bindings/gt0064/termId",
        "UnknownMember",
    ),
    // the decision on #52: the engine fixture member test_cases.
    (
        "DAS28-ESR_Calculation.v1.gdl2.json",
        "/test_cases",
        "UnknownMember",
    ),
    // #340: malformed expressions.
    (
        "Diagnostic_criteria_for_preeclampsia.v2.3.gdl2.json",
        "/definition/rules/gt0054/when/1",
        "Expression(TrailingText)",
    ),
    (
        "Henderson_Hasselbalch_equation.v0.0.11.gdl2.json",
        "/definition/rules/gt0013/then/0",
        "Expression(UnexpectedEnd)",
    ),
    (
        "Henderson_Hasselbalch_equation.v0.0.3.gdl2.json",
        "/definition/rules/gt0009/then/0",
        "Expression(TrailingText)",
    ),
    (
        "Henderson_Hasselbalch_equation.v0.0.7.gdl2.json",
        "/definition/rules/gt0013/then/0",
        "Expression(TrailingText)",
    ),
    (
        "Henderson_Hasselbalch_equation.v0.0.8.gdl2.json",
        "/definition/rules/gt0013/then/0",
        "Expression(TrailingText)",
    ),
    (
        "Henderson_Hasselbalch_equation.v0.0.9.gdl2.json",
        "/definition/rules/gt0013/then/0",
        "Expression(TrailingText)",
    ),
    (
        "Left_ventricle_Mass_Index_LVMI_score.v0.0.1.gdl2.json",
        "/definition/rules/gt0020/then/0",
        "Expression(UnexpectedCharacter('0'))",
    ),
    (
        "Left_ventricle_Mass_Index_LVMI_score.v0.0.2.gdl2.json",
        "/definition/rules/gt0020/then/0",
        "Expression(UnexpectedCharacter('0'))",
    ),
    (
        "MSKCC_Motzer.v0.0.5.gdl2.json",
        "/definition/rules/gt0014/then/0",
        "Expression(UnexpectedEnd)",
    ),
    (
        "NEWS2_score.v0.0.1.gdl2.json",
        "/definition/rules/gt0014/then/1",
        "Expression(UnexpectedToken)",
    ),
    (
        "Rome_IV_criteria_for_belching_disorders.v0.0.5.gdl2.json",
        "/definition/rules/gt0009/then/1",
        "Expression(InvalidAssignmentTarget)",
    ),
    (
        "aha_ap_dental_procedures.v0.gdl2.json",
        "/definition/rules/gt0132/then/1",
        "Expression(UnexpectedCharacter('\\''))",
    ),
    // #341: GDL1 proportion literals.
    (
        "Newsom_score_non-traumatic_chest_pain.v1.gdl2.json",
        "/definition/rules/gt0023/when/0",
        "Expression(UnexpectedToken)",
    ),
    (
        "PEWS2_for0to3months.v1.gdl2.json",
        "/definition/rules/gt0035/when/0",
        "Expression(TrailingText)",
    ),
    // #321: the bjornna create(...) form, no GDL2 statement.
    (
        "BSA_Calculation_using_create2_test.v1.gdl2.json",
        "/definition/rules/gt0009/then/0",
        "Expression(UnexpectedToken)",
    ),
    (
        "BSA_Calculation_using_create_test.v1.gdl2.json",
        "/definition/rules/gt0009/then/0",
        "Expression(UnexpectedToken)",
    ),
    // The specification's own examples, which FerroTASK #323 patches.
    (
        "Coeliac_disease_alert.v2.gdl2.json",
        "/description/references",
        "UnknownMember",
    ),
    (
        "QRISK2-2015_risk_calculation.v2.gdl2.json",
        "/description/references",
        "UnknownMember",
    ),
];

#[expect(
    clippy::expect_used,
    reason = "a test helper: a corpus that cannot be listed fails the test"
)]
fn guidelines() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in [
        "gdl-guideline-models/guidelines",
        "gdl2-test-resources/src/test/resources",
        "cds/docs/GDL2/examples",
    ] {
        let entries =
            std::fs::read_dir(Path::new(SPECS).join(dir)).expect("the corpus should be vendored");
        for entry in entries {
            let path = entry.expect("a directory entry").path();
            if path.to_string_lossy().ends_with(".gdl2.json") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn kind(e: &ReadError) -> String {
    match e.kind() {
        ReadErrorKind::Expression(x) => format!("Expression({:?})", x.kind()),
        other => format!("{other:?}"),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Every expression of a guideline, printed and read again to the same tree.
fn expressions_round_trip(name: &str, g: &Guideline) {
    let d = &g.definition;
    for a in d.pre_conditions.iter().flatten() {
        let printed = print_expression(&a.expression);
        assert_eq!(
            parse_condition(&printed).as_ref(),
            Ok(a),
            "{name}: {printed}"
        );
    }
    for (code, b) in d.data_bindings.iter().flatten() {
        for a in b.predicates.iter().flatten() {
            let printed = print_expression(&a.expression);
            assert_eq!(
                parse_predicate(&printed, code).as_ref(),
                Ok(a),
                "{name}: {printed}"
            );
        }
    }
    for a in d.default_actions.iter().flatten() {
        let printed = print_assignment(a);
        assert_eq!(
            parse_assignment(&printed).as_ref(),
            Ok(a),
            "{name}: {printed}"
        );
    }
    for r in d.rules.iter().flatten().map(|(_, r)| r) {
        for a in r.when.iter().flatten() {
            let printed = print_expression(&a.expression);
            assert_eq!(
                parse_condition(&printed).as_ref(),
                Ok(a),
                "{name}: {printed}"
            );
        }
        for s in r.then.iter().flatten() {
            let printed = print_statement(s);
            assert_eq!(parse_action(&printed).as_ref(), Ok(s), "{name}: {printed}");
        }
    }
}

#[test]
fn every_published_guideline_reads_or_is_refused_as_listed() {
    let mut refused = Vec::new();
    let mut read = 0;
    for path in guidelines() {
        let name = file_name(&path);
        let text = std::fs::read_to_string(&path).expect("a corpus file should read");
        match read_guideline(&text) {
            Ok(g) => {
                read += 1;
                expressions_round_trip(&name, &g);
                let written = write_guideline(&g).expect("a read guideline should write");
                let again = read_guideline(&written).expect("a written guideline should read");
                assert_eq!(again.definition.rules, g.definition.rules, "{name}");
                assert_eq!(
                    again.definition.data_bindings, g.definition.data_bindings,
                    "{name}"
                );
                assert_eq!(again.ontology, g.ontology, "{name}");
                assert_eq!(again.description, g.description, "{name}");
                assert_eq!(again.language, g.language, "{name}");
            }
            Err(e) => refused.push((name, e.pointer().to_owned(), kind(&e))),
        }
    }
    let expected: Vec<(String, String, String)> = REFUSED
        .iter()
        .map(|(f, p, k)| ((*f).to_owned(), (*p).to_owned(), (*k).to_owned()))
        .collect();
    let mut expected_sorted = expected.clone();
    expected_sorted.sort();
    refused.sort();
    assert_eq!(
        refused, expected_sorted,
        "the refusals should be exactly the listed ones"
    );
    assert_eq!(read, 1108, "the guidelines that read");
}
