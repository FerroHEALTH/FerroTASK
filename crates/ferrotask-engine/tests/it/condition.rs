// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! TP conditions (TP §5.2) through `openehr-lang`: parsed into its tree,
//! type-checked against the plan context, evaluated over the context values,
//! and each free variable classified for the automation policy
//! (`docs/architecture.md` sections 5.1 and 10.1).

use ferrotask_engine::condition::compile::{Condition, ConditionError};
use ferrotask_engine::condition::context::{ContextError, Origin, PlanContext, VariableName};
use ferrotask_engine::condition::values::{ContextValues, ValueError};
use openehr_lang::v1_1::el::ElError;
use openehr_lang::v1_1::el::types::{ElType, ElTypeErrorKind};
use openehr_lang::v1_1::el::value::ElValue;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;

/// The context of the tests: the preferred vital-sign variables of TP §5.4
/// as patient data, a workflow flag, a constant and an expression.
fn context() -> PlanContext {
    let mut builder = PlanContext::builder();
    builder
        .variable("bp_systolic", ElType::Real, Origin::Patient)
        .expect("bp_systolic should declare");
    builder
        .variable("bp_diastolic", ElType::Real, Origin::Patient)
        .expect("bp_diastolic should declare");
    builder
        .variable("heart_rate", ElType::Real, Origin::Patient)
        .expect("heart_rate should declare");
    builder
        .variable(
            "bp",
            ElType::Model("DV_QUANTITY".to_owned()),
            Origin::Patient,
        )
        .expect("bp should declare");
    builder
        .variable(
            "doses",
            ElType::List(Box::new(ElType::Integer)),
            Origin::Patient,
        )
        .expect("doses should declare");
    builder
        .variable("consent_given", ElType::Boolean, Origin::Workflow)
        .expect("consent_given should declare");
    builder
        .constant("dose_limit", ElType::Integer, ElValue::Integer(500))
        .expect("dose_limit should declare");
    builder
        .expression("pulse_pressure", "bp_systolic - bp_diastolic")
        .expect("pulse_pressure should declare");
    builder.build().expect("the test context should build")
}

fn name(written: &str) -> VariableName {
    VariableName::new(written).expect("the test name should read")
}

fn quantity(magnitude: f64, units: &str) -> DataValue {
    DataValue::DvQuantity(DvQuantity {
        normal_status: None,
        normal_range: None,
        other_reference_ranges: None,
        magnitude_status: None,
        accuracy: None,
        accuracy_is_percent: None,
        magnitude,
        precision: None,
        units: units.to_owned(),
        units_system: None,
        units_display_name: None,
    })
}

#[test]
fn a_boolean_condition_resolves_each_name_and_classifies_it() {
    let context = context();
    let condition = Condition::compile_boolean("heart_rate > 100.0 and consent_given", &context)
        .expect("the condition should compile");
    assert_eq!(&ElType::Boolean, condition.ty());
    assert_eq!(
        Some(&Origin::Patient),
        condition.free_variables().get(&name("heart_rate"))
    );
    assert_eq!(
        Some(&Origin::Workflow),
        condition.free_variables().get(&name("consent_given"))
    );
    assert_eq!(Origin::Patient, condition.origin());
}

#[test]
fn a_condition_on_workflow_data_only_is_workflow() {
    let context = context();
    let condition = Condition::compile_boolean("consent_given and dose_limit = 500", &context)
        .expect("the condition should compile");
    assert_eq!(Origin::Workflow, condition.origin());
}

#[test]
fn a_camel_case_reference_names_no_variable() {
    // NOTE: PROC 2.0.0 draft, CONTEXT_VARIABLE: a name matches `[a-z][a-z0-9_]*`, one spelling only.
    let context = context();
    let refused = Condition::compile_boolean("heartRate > 100.0", &context);
    let Err(ConditionError::Type(error)) = refused else {
        panic!("expected a type error, got {refused:?}");
    };
    assert!(matches!(error.kind, ElTypeErrorKind::Unresolved { .. }));
}

#[test]
fn a_dollar_reference_names_no_variable() {
    // NOTE: PROC 2.0.0 draft, "Plan data context": an expression reads a variable by its name alone, so `$name` resolves to nothing.
    let context = context();
    let refused = Condition::compile_boolean("$heart_rate > 100.0", &context);
    let Err(ConditionError::Type(error)) = refused else {
        panic!("expected a type error, got {refused:?}");
    };
    assert!(matches!(error.kind, ElTypeErrorKind::Unresolved { .. }));
}

#[test]
fn a_name_the_context_does_not_declare_refuses_the_condition() {
    let context = context();
    let refused = Condition::compile_boolean("respiration_rate > 20", &context);
    let Err(ConditionError::Type(error)) = refused else {
        panic!("expected a type error, got {refused:?}");
    };
    assert_eq!(0, error.at, "the error locates the reference");
    assert!(matches!(error.kind, ElTypeErrorKind::Unresolved { .. }));
}

#[test]
fn an_ill_typed_condition_is_refused() {
    let context = context();
    let refused = Condition::compile_boolean(r#"heart_rate > "fast""#, &context);
    assert!(
        matches!(refused, Err(ConditionError::Type(_))),
        "a Real does not compare with a String: {refused:?}"
    );
}

#[test]
fn a_boolean_condition_of_another_type_is_refused() {
    let context = context();
    let refused = Condition::compile_boolean("heart_rate + 1", &context);
    assert_eq!(
        Err(ConditionError::NotBoolean {
            found: ElType::Real
        }),
        refused.map(|condition| condition.ty().clone())
    );
}

#[test]
fn a_production_the_reader_refuses_refuses_the_artefact_with_its_location() {
    let context = context();
    let refused = Condition::compile_boolean("not not consent_given", &context);
    let Err(ConditionError::Parse(ElError::Parse { at, .. })) = refused else {
        panic!("expected a located parse error, got {refused:?}");
    };
    assert_eq!(4, at, "the second `not` is where the reader stops");
}

#[test]
fn a_value_expression_compiles_and_evaluates() {
    // NOTE: TP §6.7.3: `DECISION_GROUP.value` is a `CONTEXT_EXPRESSION` of
    // any type, whose result each branch's `value_constraint` tests.
    let context = context();
    let condition =
        Condition::compile("heart_rate * 2.0", &context).expect("the value should compile");
    assert_eq!(&ElType::Real, condition.ty());
    let mut values = ContextValues::new(&context);
    values
        .set("heart_rate", ElValue::Real(60.0))
        .expect("heart_rate should set");
    assert_eq!(
        Some(ElValue::Real(120.0)),
        condition
            .evaluate(&values)
            .expect("the value should evaluate")
    );
}

#[test]
fn a_condition_holds_or_fails_on_the_values_set() {
    let context = context();
    let condition = Condition::compile_boolean("heart_rate > 100.0", &context)
        .expect("the condition should compile");
    let mut values = ContextValues::new(&context);
    values
        .set("heart_rate", ElValue::Real(120.0))
        .expect("heart_rate should set");
    assert_eq!(Ok(Some(true)), condition.holds(&values));
    values
        .set("heart_rate", ElValue::Real(80.0))
        .expect("heart_rate should set");
    assert_eq!(Ok(Some(false)), condition.holds(&values));
}

#[test]
fn an_absent_variable_leaves_the_condition_unknown() {
    let context = context();
    let condition = Condition::compile_boolean("heart_rate > 100.0", &context)
        .expect("the condition should compile");
    assert_eq!(Ok(None), condition.holds(&ContextValues::new(&context)));
}

#[test]
fn an_unknown_operand_does_not_hide_a_disjunction_that_holds() {
    let context = context();
    let condition = Condition::compile_boolean("heart_rate > 100.0 or consent_given", &context)
        .expect("the condition should compile");
    let mut values = ContextValues::new(&context);
    values
        .set("consent_given", ElValue::Boolean(true))
        .expect("consent_given should set");
    assert_eq!(Ok(Some(true)), condition.holds(&values));
}

#[test]
fn a_context_expression_is_read_through_its_variables() {
    let context = context();
    let condition = Condition::compile_boolean("pulse_pressure > 60.0", &context)
        .expect("the condition should compile");
    assert_eq!(
        Some(&Origin::Patient),
        condition.free_variables().get(&name("pulse_pressure")),
        "an expression over patient data is patient-derived"
    );
    let mut values = ContextValues::new(&context);
    values
        .set("bp_systolic", ElValue::Real(150.0))
        .expect("bp_systolic should set");
    assert_eq!(Ok(None), condition.holds(&values), "bp_diastolic is absent");
    values
        .set("bp_diastolic", ElValue::Real(80.0))
        .expect("bp_diastolic should set");
    assert_eq!(Ok(Some(true)), condition.holds(&values));
}

#[test]
fn a_constant_is_workflow_data_with_its_declared_value() {
    let context = context();
    let condition = Condition::compile_boolean("for_all d : doses ¦ d <= dose_limit", &context)
        .expect("the quantified condition should compile");
    assert_eq!(
        Some(&Origin::Workflow),
        condition.free_variables().get(&name("dose_limit"))
    );
    assert!(
        !condition.free_variables().contains_key(&name("d")),
        "the quantified name is bound"
    );
    let mut values = ContextValues::new(&context);
    values
        .set(
            "doses",
            ElValue::List(vec![ElValue::Integer(250), ElValue::Integer(600)]),
        )
        .expect("doses should set");
    assert_eq!(Ok(Some(false)), condition.holds(&values));
}

#[test]
fn an_rm_data_value_is_read_by_its_rm_attributes() {
    let context = context();
    let condition =
        Condition::compile_boolean(r#"bp.magnitude > 140.0 and bp.units = "mm[Hg]""#, &context)
            .expect("the condition over DV_QUANTITY should compile");
    let mut values = ContextValues::new(&context);
    values
        .set_data_value("bp", &quantity(150.0, "mm[Hg]"))
        .expect("bp should set");
    assert_eq!(Ok(Some(true)), condition.holds(&values));
}

#[test]
fn an_attribute_the_rm_type_lacks_refuses_the_condition() {
    let context = context();
    let refused = Condition::compile_boolean("bp.numerator > 1.0", &context);
    assert!(
        matches!(refused, Err(ConditionError::Type(_))),
        "DV_QUANTITY has no numerator: {refused:?}"
    );
}

#[test]
fn a_value_of_another_type_than_its_variable_is_refused() {
    let context = context();
    let mut values = ContextValues::new(&context);
    assert!(matches!(
        values.set("heart_rate", ElValue::String("fast".to_owned())),
        Err(ValueError::Mismatch { .. })
    ));
    assert!(matches!(
        values.set("dose_limit", ElValue::Integer(1)),
        Err(ValueError::NotAVariable { .. })
    ));
    assert!(matches!(
        values.set("respiration_rate", ElValue::Real(12.0)),
        Err(ValueError::Unknown { .. })
    ));
}

#[test]
fn expressions_that_refer_to_each_other_in_a_cycle_are_refused() {
    let mut builder = PlanContext::builder();
    builder
        .expression("first", "second + 1")
        .expect("first should declare");
    builder
        .expression("second", "first + 1")
        .expect("second should declare");
    assert!(matches!(builder.build(), Err(ContextError::Cycle { .. })));
}

#[test]
fn a_boolean_context_expression_of_another_type_is_refused() {
    let mut builder = PlanContext::builder();
    builder
        .variable("heart_rate", ElType::Real, Origin::Patient)
        .expect("heart_rate should declare");
    builder
        .boolean_expression("tachycardic", "heart_rate + 1")
        .expect("tachycardic should declare");
    assert!(matches!(
        builder.build(),
        Err(ContextError::Expression {
            source: ConditionError::NotBoolean { .. },
            ..
        })
    ));
}

#[test]
fn a_constant_of_another_type_than_declared_is_refused() {
    let mut builder = PlanContext::builder();
    assert!(matches!(
        builder.constant("limit", ElType::Integer, ElValue::String("high".to_owned())),
        Err(ContextError::ConstantType { .. })
    ));
}
