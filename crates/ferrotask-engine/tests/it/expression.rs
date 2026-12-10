// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EL check of the CDS 3.0.0 and PROC 2.0.0 drafts: one case per
//! refusal kind, each against CDS master04, master05 or master13.

use ferrotask_engine::expression::scope::{Scope, is_context_feature};
use ferrotask_engine::expression::types::parse_type;
use ferrotask_engine::expression::{ExpressionErrorKind, check, check_boolean};
use openehr_lang::v1_1::el::types::ElType;

fn scope() -> Scope {
    let mut scope = Scope::new();
    scope
        .variable("sepsis_likely", ElType::Boolean)
        .variable("lactate", ElType::Model("DV_QUANTITY".into()))
        .variable("dose", ElType::Model("DV_QUANTITY".into()))
        .variable("onset", ElType::DateTime)
        .variable("birth", ElType::Date)
        .variable("score", ElType::Integer)
        .variable("scores", ElType::List(Box::new(ElType::Integer)))
        .function("bmi", vec![ElType::Real, ElType::Real], ElType::Real);
    let mut imported = Scope::new();
    imported.variable("risk", ElType::Integer);
    scope.qualifier("lib", imported);
    scope
}

fn kind(source: &str) -> ExpressionErrorKind {
    check_boolean(source, &scope())
        .expect_err(&format!("{source:?} should be refused"))
        .kind
}

#[test]
fn a_boolean_variable_checks_and_reports_what_it_reads() {
    let checked = check_boolean("sepsis_likely", &scope()).expect("checks");
    assert_eq!(checked.ty(), &ElType::Boolean, "the type");
    assert!(
        checked.features().contains("sepsis_likely"),
        "the feature read"
    );
}

#[test]
fn a_qualified_read_through_an_alias_is_reported_as_a_pair() {
    let checked = check_boolean("lib.risk > 2", &scope()).expect("checks");
    assert!(
        checked.qualified().contains(&("lib".into(), "risk".into())),
        "the qualified read"
    );
}

#[test]
fn a_caller_function_is_typed_by_its_signature() {
    let checked = check("bmi(70.0, 1.8)", &scope(), &ElType::Real).expect("checks");
    assert_eq!(checked.ty(), &ElType::Real, "the result type");
}

#[test]
fn a_context_feature_without_parameters_types_from_the_class_table() {
    assert!(
        is_context_feature("now"),
        "now is a DECISION_CONTEXT feature"
    );
    check("now()", &scope(), &ElType::DateTime).expect("now() is a date-time");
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
    check_boolean("for_all s : scores ¦ s > 1", &scope()).expect("checks");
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
        check("onset + PT1H", &scope(), &ElType::DateTime)
            .expect_err("refused")
            .kind,
        ExpressionErrorKind::Temporal { .. }
    ));
}

#[test]
fn the_difference_of_two_points_is_refused_as_temporal() {
    assert!(matches!(
        check("onset - onset", &scope(), &ElType::Duration)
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
        check("lactate * dose", &scope(), &ElType::Any)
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
        check("plus(onset, PT1.5H)", &scope(), &ElType::Any)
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
fn a_date_moved_by_an_elapsed_component_is_refused_as_temporal() {
    assert!(matches!(
        check("plus(birth, PT2H)", &scope(), &ElType::Any)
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
    )
    .expect("checks");
    assert_eq!(
        checked.ty(),
        &ElType::Boolean,
        "the inferred type under Any"
    );
}
