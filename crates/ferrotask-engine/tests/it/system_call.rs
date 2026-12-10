// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use ferrotask_engine::system_call::{
    BuiltIn, Operation, Parameter, SignatureFault, SystemCatalogue, Target, TypeDefClass, check,
};
use openehr_proc::v1_7::task_planning::definition::parameter_def::ParameterDef;
use openehr_proc::v1_7::task_planning::definition::system_call::SystemCall;

/// A risk calculator's one operation, in the shape of PROC TP §5.3.1's
/// `cds_calc_risk` example.
fn catalogue() -> SystemCatalogue {
    let operations = vec![Operation {
        name: "cds_calc_risk".to_owned(),
        parameters: vec![
            parameter("riskType", TypeDefClass::String, false),
            parameter("dateOfBirth", TypeDefClass::Date, false),
            parameter("isSmoker", TypeDefClass::Boolean, false),
            parameter("note", TypeDefClass::String, true),
        ],
    }];
    SystemCatalogue::new([("risk.example.org", operations.as_slice())])
}

fn parameter(name: &str, r#type: TypeDefClass, optional: bool) -> Parameter {
    Parameter {
        name: name.to_owned(),
        r#type,
        optional,
    }
}

/// One `EL_TYPE_DEF` in openEHR canonical JSON, its `type_anchor` a value of
/// the type it defines.
fn type_def(class: &str, type_name: &str) -> String {
    let anchor = match class {
        "TYPE_DEF_BOOLEAN" => "false",
        "TYPE_DEF_STRING" => r#""""#,
        "TYPE_DEF_REAL" => "0.0",
        _ => "0",
    };
    format!(r#"{{"_type":"{class}","type_name":"{type_name}","type_anchor":{anchor}}}"#)
}

/// Reads one `SYSTEM_CALL` from its canonical JSON.
fn read(json: &str) -> SystemCall {
    serde_json::from_str(json).expect("the SYSTEM_CALL should read")
}

/// An `API_CALL` to the risk calculator with `bound_parameters` and
/// `parameter_map`.
fn api_call(bound: &str, map: &str) -> SystemCall {
    read(&format!(
        r#"{{"_type":"API_CALL","system_id":"risk.example.org","call_name":"cds_calc_risk","bound_parameters":{bound},"parameter_map":{map}}}"#
    ))
}

fn risk_type(class: &str, type_name: &str) -> String {
    let type_def = type_def(class, type_name);
    format!(r#"[{{"name":"riskType","type":{type_def},"value":"hypertension risk"}}]"#)
}

const MAPPED: &str = r#"[{"name":"dateOfBirth","context_name":"subject_dob"},{"name":"isSmoker","context_name":"tobacco_use_status"}]"#;

const DATE_OF_BIRTH: &str = r#"[{"name":"dateOfBirth","context_name":"subject_dob"}]"#;

fn no_context(_: &str) -> bool {
    false
}

// NOTE: PROC TP §5.3.1 and the patched §5.3.3.1 (FerroTASK #103): the call's
// parameters are its map and bound parameters, checked against the system's.
#[test]
fn a_call_that_agrees_with_its_operation_reaches_it() {
    let catalogue = catalogue();
    let call = api_call(&risk_type("TYPE_DEF_STRING", "String"), MAPPED);
    let target = check(&call, &catalogue, no_context).expect("the call should agree");
    let Target::Configured(operation) = target else {
        panic!("the call should reach the configured operation");
    };
    assert_eq!(operation.name, "cds_calc_risk");
}

#[test]
fn a_bound_parameter_of_another_type_is_refused() {
    let catalogue = catalogue();
    let call = api_call(&risk_type("TYPE_DEF_INTEGER", "Integer"), MAPPED);
    let faults = check(&call, &catalogue, no_context).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::TypeMismatch {
            at: "bound_parameters[0].type".to_owned(),
            expected: "TYPE_DEF_STRING",
            found: "TYPE_DEF_INTEGER",
        }]
    );
}

#[test]
fn a_parameter_the_operation_lacks_is_refused() {
    let catalogue = catalogue();
    let map = r#"[{"name":"dateOfBirth","context_name":"subject_dob"},{"name":"isSmoker","context_name":"tobacco_use_status"},{"name":"sex","context_name":"subject_sex"}]"#;
    let call = api_call(&risk_type("TYPE_DEF_STRING", "String"), map);
    let faults = check(&call, &catalogue, no_context).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::UnknownParameter {
            at: "parameter_map[2].name".to_owned()
        }]
    );
}

#[test]
fn a_parameter_both_bound_and_mapped_is_refused() {
    let catalogue = catalogue();
    let map = r#"[{"name":"riskType","context_name":"risk"},{"name":"dateOfBirth","context_name":"subject_dob"},{"name":"isSmoker","context_name":"tobacco_use_status"}]"#;
    let call = api_call(&risk_type("TYPE_DEF_STRING", "String"), map);
    let faults = check(&call, &catalogue, no_context).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::SuppliedTwice {
            at: "bound_parameters[0]".to_owned()
        }]
    );
}

#[test]
fn a_required_parameter_nothing_supplies_is_refused() {
    let catalogue = catalogue();
    let call = api_call(&risk_type("TYPE_DEF_STRING", "String"), DATE_OF_BIRTH);
    let faults = check(&call, &catalogue, no_context).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::Unsupplied {
            parameter: "isSmoker".to_owned()
        }]
    );
}

// NOTE: PROC TP §5.3.1: "all required parameters are passed", so a call to
// an API_CALL takes no parameter from a context value of the same name.
#[test]
fn an_api_call_takes_no_parameter_from_a_context_value_of_its_name() {
    let catalogue = catalogue();
    let call = api_call(&risk_type("TYPE_DEF_STRING", "String"), DATE_OF_BIRTH);
    let faults = check(&call, &catalogue, |name| name == "isSmoker")
        .expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::Unsupplied {
            parameter: "isSmoker".to_owned()
        }]
    );
}

// NOTE: PROC TP §5.3.2: a query parameter with the name of a context
// variable is supplied "by implicit substitution".
#[test]
fn a_query_call_takes_a_parameter_from_a_context_value_of_its_name() {
    let operations = vec![Operation {
        name: "stored_query".to_owned(),
        parameters: vec![parameter("ehr_id", TypeDefClass::String, false)],
    }];
    let catalogue = SystemCatalogue::new([("registry.example.org", operations.as_slice())]);
    let call = read(
        r#"{"_type":"QUERY_CALL","system_id":"registry.example.org","call_name":"stored_query","query_id":"org.example::registry.v1"}"#,
    );
    assert!(check(&call, &catalogue, |name| name == "ehr_id").is_ok());
    let faults = check(&call, &catalogue, no_context).expect_err("nothing supplies ehr_id");
    assert_eq!(
        faults,
        vec![SignatureFault::Unsupplied {
            parameter: "ehr_id".to_owned()
        }]
    );
}

#[test]
fn a_call_to_an_unconfigured_system_is_refused() {
    let call = read(
        r#"{"_type":"API_CALL","system_id":"elsewhere.example.org","call_name":"cds_calc_risk"}"#,
    );
    let faults = check(&call, &catalogue(), no_context).expect_err("the call should be refused");
    assert_eq!(faults, vec![SignatureFault::UnknownSystem]);
}

#[test]
fn a_call_to_an_operation_the_system_does_not_publish_is_refused() {
    let call =
        read(r#"{"_type":"API_CALL","system_id":"risk.example.org","call_name":"cds_calc_score"}"#);
    let faults = check(&call, &catalogue(), no_context).expect_err("the call should be refused");
    assert_eq!(faults, vec![SignatureFault::UnknownOperation]);
}

// NOTE: docs/architecture.md section 7.6: the built-in systems run what they
// name, and check the call against it themselves.
#[test]
fn a_call_to_a_built_in_system_reaches_the_built_in() {
    let call = read(
        r#"{"_type":"QUERY_CALL","system_id":"cdr.aql","call_name":"stored_query","query_id":"org.example::vitals.v1"}"#,
    );
    let catalogue = SystemCatalogue::default();
    let target = check(&call, &catalogue, no_context);
    assert_eq!(target, Ok(Target::BuiltIn(BuiltIn::CdrAql)));
}

// NOTE: PROC TP §5.3.3.2 and FerroTASK #226: `EL_TYPE_DEF` is the one
// type-definition class, read through its descendants into a type reference.
#[test]
fn every_el_type_def_descendant_reads_into_its_type_reference() {
    for class in [
        TypeDefClass::Boolean,
        TypeDefClass::Date,
        TypeDefClass::DateTime,
        TypeDefClass::Duration,
        TypeDefClass::Integer,
        TypeDefClass::ObjectRef,
        TypeDefClass::Real,
        TypeDefClass::String,
        TypeDefClass::TerminologyCode,
        TypeDefClass::Time,
        TypeDefClass::Uri,
    ] {
        let type_def = type_def(class.name(), "T");
        let parameter: ParameterDef =
            serde_json::from_str(&format!(r#"{{"name":"p","type":{type_def},"value":1}}"#))
                .unwrap_or_else(|error| panic!("{} should read: {error}", class.name()));
        assert_eq!(TypeDefClass::of(&parameter.r#type), class);
        let named: TypeDefClass = serde_json::from_str(&format!(r#""{}""#, class.name()))
            .expect("a signature should name it");
        assert_eq!(named, class);
    }
}

// NOTE: FerroTASK #226 patches `EXPR_TYPE_DEF` out of TP §5.2, so the name
// reads nowhere, in a definition or in a signature.
#[test]
fn any_other_type_definition_class_name_is_refused() {
    for name in [
        "EXPR_TYPE_DEF",
        "EL_TYPE_DEF",
        "EXPR_TYPE_DEF_INTEGER",
        "TYPE_DEF",
    ] {
        let type_def = type_def(name, "Integer");
        let parameter = serde_json::from_str::<ParameterDef>(&format!(
            r#"{{"name":"p","type":{type_def},"value":1}}"#
        ));
        assert!(
            parameter.is_err(),
            "{name} should not read as a PARAMETER_DEF type"
        );
        let named = serde_json::from_str::<TypeDefClass>(&format!(r#""{name}""#));
        assert!(named.is_err(), "{name} should not name a signature type");
    }
}
