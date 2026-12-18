// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EL check of the CDS 3.0.0 and PROC 2.0.0 drafts: one case per
//! refusal kind, each against CDS master04, master05 or master13.

use ferrotask_engine::expression::scope::{Scope, is_context_feature};
use ferrotask_engine::expression::types::parse_type;
use ferrotask_engine::expression::{ExpressionErrorKind, check};
use openehr_lang::v1_1::el::types::ElType;

fn scope() -> Scope {
    let mut scope = Scope::default();
    scope
        .variable("sepsis_likely", ElType::Boolean)
        .variable("lactate", ElType::Model("DV_QUANTITY".into()))
        .variable("dose", ElType::Model("DV_QUANTITY".into()))
        .variable("onset", ElType::DateTime)
        .variable("birth", ElType::Date)
        .variable("score", ElType::Integer)
        .variable("scores", ElType::List(Box::new(ElType::Integer)))
        .function("bmi", vec![ElType::Real, ElType::Real], ElType::Real);
    let mut imported = Scope::default();
    imported.variable("risk", ElType::Integer);
    scope.qualifier("lib", imported);
    scope
}

fn kind(source: &str) -> ExpressionErrorKind {
    check(source, &scope(), &ElType::Boolean, &[])
        .expect_err(&format!("{source:?} should be refused"))
        .kind
}

#[test]
fn a_boolean_variable_checks_and_reports_what_it_reads() {
    let checked = check("sepsis_likely", &scope(), &ElType::Boolean, &[]).expect("checks");
    assert_eq!(checked.ty(), &ElType::Boolean, "the type");
    assert!(
        checked.features().contains("sepsis_likely"),
        "the feature read"
    );
}

#[test]
fn a_qualified_read_through_an_alias_is_reported_as_a_pair() {
    let checked = check("lib.risk > 2", &scope(), &ElType::Boolean, &[]).expect("checks");
    assert!(
        checked.qualified().contains(&("lib".into(), "risk".into())),
        "the qualified read"
    );
}

#[test]
fn a_caller_function_is_typed_by_its_signature() {
    let checked = check("bmi(70.0, 1.8)", &scope(), &ElType::Real, &[]).expect("checks");
    assert_eq!(checked.ty(), &ElType::Real, "the result type");
}

#[test]
fn a_context_feature_without_parameters_types_from_the_class_table() {
    assert!(
        is_context_feature("now"),
        "now is a DECISION_CONTEXT feature"
    );
    check("now()", &scope(), &ElType::DateTime, &[]).expect("now() is a date-time");
}

#[test]
fn text_that_does_not_parse_is_refused_as_parse() {
    assert!(matches!(kind("score >"), ExpressionErrorKind::Parse(_)));
}

#[test]
fn an_assignment_is_refused() {
    assert!(matches!(kind("score := 3"), ExpressionErrorKind::Parse(_)));
}

#[test]
fn the_attached_predicate_is_refused_by_the_profile() {
    assert!(matches!(
        kind("there_exists lactate"),
        ExpressionErrorKind::Profile { .. }
    ));
}

#[test]
fn an_unknown_variable_is_refused_as_a_name() {
    assert_eq!(
        kind("missing_value"),
        ExpressionErrorKind::Name {
            qualifier: None,
            name: "missing_value".into()
        }
    );
}

#[test]
fn an_unknown_qualified_feature_names_its_alias() {
    assert_eq!(
        kind("lib.hidden > 1"),
        ExpressionErrorKind::Name {
            qualifier: Some("lib".into()),
            name: "hidden".into()
        }
    );
}

#[test]
fn an_alias_outside_a_qualifier_is_refused_by_the_profile() {
    assert!(matches!(kind("lib"), ExpressionErrorKind::Profile { .. }));
}

#[test]
fn a_bound_variable_that_shadows_a_name_is_refused() {
    assert_eq!(
        kind("for_all score : scores ¦ score > 1"),
        ExpressionErrorKind::Shadow {
            name: "score".into()
        }
    );
}

#[test]
fn a_quantifier_over_a_fresh_name_checks() {
    check(
        "for_all s : scores ¦ s > 1",
        &scope(),
        &ElType::Boolean,
        &[],
    )
    .expect("checks");
}

#[test]
fn a_condition_of_type_integer_is_refused_against_its_declared_type() {
    assert!(matches!(
        kind("score + 1"),
        ExpressionErrorKind::Declared {
            found: ElType::Integer,
            declared: ElType::Boolean
        }
    ));
}

#[test]
fn an_ill_typed_operator_is_refused_as_type() {
    assert!(matches!(
        kind("sepsis_likely + 1 > 0"),
        ExpressionErrorKind::Type(_)
    ));
}

#[test]
fn a_point_plus_a_duration_is_refused_as_temporal() {
    assert!(matches!(
        check("onset + PT1H", &scope(), &ElType::DateTime, &[])
            .expect_err("refused")
            .kind,
        ExpressionErrorKind::Temporal { .. }
    ));
}

#[test]
fn the_difference_of_two_points_is_refused_as_temporal() {
    assert!(matches!(
        check("onset - onset", &scope(), &ElType::Duration, &[])
            .expect_err("refused")
            .kind,
        ExpressionErrorKind::Temporal { .. }
    ));
}

#[test]
fn a_date_compared_with_a_date_time_is_refused_as_temporal() {
    assert!(matches!(
        kind("birth < onset"),
        ExpressionErrorKind::Temporal { .. }
    ));
}

#[test]
fn the_product_of_two_quantities_is_refused_as_quantity() {
    assert_eq!(
        check("lactate * dose", &scope(), &ElType::Any, &[])
            .expect_err("refused")
            .kind,
        ExpressionErrorKind::Quantity
    );
}

#[test]
fn an_excluded_continuous_bound_given_to_a_relation_is_refused_as_interval() {
    assert!(matches!(
        kind("overlaps(|>1.0..5.0|, |2.0..3.0|)"),
        ExpressionErrorKind::Interval { .. }
    ));
}

#[test]
fn a_duration_with_a_fraction_outside_its_seconds_does_not_parse() {
    // NOTE: CDS master05, "Durations": the EL grammar's `ISO8601_DURATION`
    // admits a fraction only in its seconds, so the parser refuses the rest.
    assert!(matches!(
        check("plus(onset, PT1.5H)", &scope(), &ElType::Any, &[])
            .expect_err("refused")
            .kind,
        ExpressionErrorKind::Parse(_)
    ));
}

#[test]
fn declared_types_read_their_base_spellings() {
    assert_eq!(parse_type("Iso8601_duration"), Ok(ElType::Duration));
}

#[test]
fn a_date_moved_by_hours_is_refused_as_temporal() {
    assert!(matches!(
        check("plus(birth, PT2H)", &scope(), &ElType::Any, &[])
            .expect_err("refused")
            .kind,
        ExpressionErrorKind::Temporal { .. }
    ));
}

#[test]
fn a_record_field_types_through_its_record() {
    let mut scope = scope();
    let row = scope.record("diagnoses", vec![("severity".into(), ElType::Integer)]);
    scope.variable("diagnoses", ElType::List(Box::new(row)));
    let checked = check(
        "there_exists d : diagnoses \u{a6} d.severity > 2",
        &scope,
        &ElType::Any,
        &[],
    )
    .expect("checks");
    assert_eq!(
        checked.ty(),
        &ElType::Boolean,
        "the inferred type under Any"
    );
}

fn types_as(source: &str, scope: &Scope) -> ElType {
    check(source, scope, &ElType::Any, &[])
        .unwrap_or_else(|error| panic!("{source:?} should check: {error}"))
        .ty()
        .clone()
}

fn rm_scope() -> Scope {
    let mut scope = scope();
    scope
        .variable("visits", ElType::Model("DV_COUNT".into()))
        .variable("diagnosis", ElType::Model("DV_CODED_TEXT".into()))
        .variable("admitted", ElType::Model("DV_DATE".into()))
        .variable("discharged", ElType::Model("DV_DATE".into()))
        .variable(
            "doses",
            ElType::List(Box::new(ElType::Model("DV_QUANTITY".into()))),
        );
    scope
}

#[test]
fn quantities_compare_and_add_after_conversion() {
    let scope = rm_scope();
    assert_eq!(types_as("lactate > dose", &scope), ElType::Boolean);
    assert_eq!(
        types_as("lactate + dose", &scope),
        ElType::Model("DV_QUANTITY".into()),
        "the first operand's unit"
    );
    assert_eq!(
        types_as("lactate * 2", &scope),
        ElType::Model("DV_QUANTITY".into()),
        "scaled by a number"
    );
}

#[test]
fn rm_dates_compare_with_their_own_kind() {
    assert_eq!(
        types_as("admitted <= discharged", &rm_scope()),
        ElType::Boolean
    );
}

#[test]
fn a_count_converts_to_integer64_where_a_number_is_expected() {
    assert_eq!(types_as("visits > 2", &rm_scope()), ElType::Boolean);
    check("visits", &rm_scope(), &ElType::Integer64, &[])
        .expect("DV_COUNT where Integer64 is declared");
}

#[test]
fn a_coded_text_converts_to_a_terminology_code_where_one_is_expected() {
    assert_eq!(
        types_as("in_value_set(diagnosis, \"af\")", &rm_scope()),
        ElType::Boolean
    );
}

#[test]
fn the_quotient_of_two_integers_is_real() {
    assert_eq!(types_as("score / 2", &scope()), ElType::Real);
}

#[test]
fn the_temporal_functions_type_by_their_first_temporal_argument() {
    let scope = rm_scope();
    assert_eq!(types_as("plus(birth, P1Y)", &scope), ElType::Date);
    assert_eq!(types_as("plus(onset, PT1H)", &scope), ElType::DateTime);
    assert_eq!(
        types_as("years_between(birth, today())", &scope),
        ElType::Integer
    );
    assert_eq!(types_as("age_in_years(admitted)", &scope), ElType::Integer);
    assert!(matches!(
        check("plus(score, P1D)", &scope, &ElType::Any, &[])
            .expect_err("an integer is no temporal value")
            .kind,
        ExpressionErrorKind::Name { .. }
    ));
}

#[test]
fn the_presence_functions_type_as_boolean() {
    assert_eq!(types_as("is_present(lactate)", &scope()), ElType::Boolean);
    assert_eq!(types_as("is_known(onset)", &scope()), ElType::Boolean);
}

#[test]
fn the_aggregates_are_generic_over_the_item_type() {
    let scope = rm_scope();
    assert_eq!(types_as("count(scores)", &scope), ElType::Integer);
    assert_eq!(types_as("max(scores)", &scope), ElType::Integer);
    assert_eq!(
        types_as("sum(doses)", &scope),
        ElType::Model("DV_QUANTITY".into())
    );
}

#[test]
fn the_interval_relations_take_intervals() {
    assert_eq!(
        types_as("overlaps(|1..5|, |2..3|)", &scope()),
        ElType::Boolean
    );
}

#[test]
fn the_quantity_functions_type_from_the_class_table() {
    let scope = rm_scope();
    assert_eq!(
        types_as("convert(lactate, \"mmol/L\")", &scope),
        ElType::Model("DV_QUANTITY".into())
    );
    assert_eq!(
        types_as("magnitude_in(lactate, \"mmol/L\")", &scope),
        ElType::Real
    );
    assert_eq!(
        types_as("round(magnitude_in(lactate, \"mmol/L\"), 1)", &scope),
        ElType::Real
    );
}

#[test]
fn the_cds_example_quantifier_over_a_data_requirement_types() {
    let mut scope = scope();
    let row = scope.record(
        "diagnoses",
        vec![("diagnosis".into(), ElType::Model("DV_CODED_TEXT".into()))],
    );
    scope.variable("diagnoses", ElType::List(Box::new(row)));
    check(
        "there_exists d : diagnoses \u{a6} in_value_set(d.diagnosis, \"af\")",
        &scope,
        &ElType::Boolean,
        &[],
    )
    .expect("the CDS example's has_af definition checks");
}

/// The four `task priority` codes, as a `priority` place expects them.
const PRIORITY: [&str; 4] = ["stat", "asap", "urgent", "routine"];

fn coded(source: &str, openehr_codes: &[&str]) -> Result<ElType, ExpressionErrorKind> {
    check(source, &scope(), &ElType::TerminologyCode, openehr_codes)
        .map(|checked| checked.ty().clone())
        .map_err(|error| error.kind)
}

#[test]
fn a_priority_code_in_the_openehr_form_checks_where_the_place_expects_it() {
    // NOTE: PROC 2.0.0 draft, "The expression profile": `[openehr::<code>]` stands for a code of the group the place expects.
    for code in PRIORITY {
        let source = format!("[openehr::{code}]");
        assert_eq!(Ok(ElType::TerminologyCode), coded(&source, &PRIORITY));
    }
}

#[test]
fn a_code_in_the_openehr_form_outside_the_expected_group_is_refused() {
    // NOTE: PROC 2.0.0 draft, "The expression profile": every other code in the openEHR form stays refused.
    for source in [
        "[openehr::elective]",
        "[openehr(1.0)::stat]",
        "[snomed::stat]",
        "[openehr::stat_]",
    ] {
        assert!(
            matches!(
                coded(source, &PRIORITY),
                Err(ExpressionErrorKind::Profile { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn the_cds_profile_refuses_every_code_in_the_openehr_form() {
    // NOTE: CDS master04, "The EL profile": the openEHR form `#terminology::code` is refused.
    assert!(matches!(
        coded("[openehr::urgent]", &[]),
        Err(ExpressionErrorKind::Profile { .. })
    ));
}
