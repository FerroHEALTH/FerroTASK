// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use ferrotask_engine::system_call::{
    BuiltIn, Operation, SignatureFault, SystemCatalogue, Target, check,
};
use ferrotask_operator_api::settings::schema::Parameter;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;

/// A risk calculator's one operation: three required inputs, an optional
/// one and one output.
fn catalogue() -> SystemCatalogue {
    let operations = vec![Operation {
        name: "calc_risk".to_owned(),
        parameters: vec![
            parameter("riskType", "String", false),
            parameter("dateOfBirth", "Iso8601_date", false),
            parameter("isSmoker", "Boolean", false),
            parameter("note", "String", true),
        ],
        outputs: vec![parameter("risk", "Integer", false)],
    }];
    SystemCatalogue::new([("urn:example:risk", operations.as_slice())])
}

fn parameter(name: &str, r#type: &str, optional: bool) -> Parameter {
    Parameter {
        name: name.to_owned(),
        r#type: r#type.to_owned(),
        optional,
    }
}

/// One input mapping, its expression of the BMM type `ty`.
fn input(parameter: &str, ty: &str) -> String {
    format!(
        r#"{{"_type":"PARAMETER_MAPPING","parameter":"{parameter}","expression":{{"_type":"CONTEXT_EXPRESSION","expression":"x","type":"{ty}"}}}}"#
    )
}

/// One output mapping into the context variable `variable`.
fn output(parameter: &str, variable: &str) -> String {
    format!(r#"{{"_type":"PARAMETER_MAPPING","parameter":"{parameter}","variable":"{variable}"}}"#)
}

/// A `SYSTEM_CALL` of `operation` on `service` with the given maps.
fn call(service: &str, operation: &str, inputs: &[String], outputs: &[String]) -> SystemCall {
    let json = format!(
        r#"{{"_type":"SYSTEM_CALL","service":{{"_type":"DV_URI","value":"{service}"}},"operation":"{operation}","input_map":[{}],"output_map":[{}]}}"#,
        inputs.join(","),
        outputs.join(",")
    );
    serde_json::from_str(&json).expect("the SYSTEM_CALL should read")
}

/// A call to the risk calculator with the given maps.
fn risk(inputs: &[String], outputs: &[String]) -> SystemCall {
    call("urn:example:risk", "calc_risk", inputs, outputs)
}

/// The three required inputs, each of its declared type.
fn required() -> Vec<String> {
    vec![
        input("riskType", "String"),
        input("dateOfBirth", "Iso8601_date"),
        input("isSmoker", "Boolean"),
    ]
}

/// The context variables a test definition declares, with their types.
fn variables(name: &str) -> Option<&'static str> {
    match name {
        "risk_score" => Some("Integer"),
        "risk_real" => Some("Real"),
        "risk_text" => Some("String"),
        _ => None,
    }
}

// NOTE: PROC 2.0.0 draft, "SYSTEM_CALL class": a call names its service and
// operation, which the deployment's `systems` setting resolves (section 7.6).
#[test]
fn a_call_that_agrees_with_its_operation_reaches_it() {
    let catalogue = catalogue();
    let call = risk(&required(), &[output("risk", "risk_score")]);
    let target = check(&call, &catalogue, variables).expect("the call should agree");
    let Target::Configured(operation) = target else {
        panic!("the call should reach the configured operation");
    };
    assert_eq!(operation.name, "calc_risk");
}

#[test]
fn an_output_fills_a_variable_of_a_type_it_conforms_to() {
    let call = risk(&required(), &[output("risk", "risk_real")]);
    assert!(check(&call, &catalogue(), variables).is_ok());
}

#[test]
fn an_input_expression_of_another_type_is_refused() {
    let mut inputs = required();
    inputs[0] = input("riskType", "Integer");
    let faults = check(&risk(&inputs, &[]), &catalogue(), variables)
        .expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::TypeMismatch {
            at: "input_map[0].expression".to_owned(),
            expected: "String".to_owned(),
            found: "Integer".to_owned(),
        }]
    );
}

#[test]
fn an_output_into_a_variable_it_does_not_conform_to_is_refused() {
    let call = risk(&required(), &[output("risk", "risk_text")]);
    let faults = check(&call, &catalogue(), variables).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::TypeMismatch {
            at: "output_map[0].variable".to_owned(),
            expected: "String".to_owned(),
            found: "Integer".to_owned(),
        }]
    );
}

#[test]
fn an_output_into_an_undeclared_variable_is_refused() {
    let call = risk(&required(), &[output("risk", "elsewhere")]);
    let faults = check(&call, &catalogue(), variables).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::UnknownVariable {
            at: "output_map[0].variable".to_owned()
        }]
    );
}

#[test]
fn a_parameter_the_operation_lacks_is_refused_on_either_side() {
    let mut inputs = required();
    inputs.push(input("sex", "String"));
    let call = risk(&inputs, &[output("score", "risk_score")]);
    let faults = check(&call, &catalogue(), variables).expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![
            SignatureFault::UnknownParameter {
                at: "input_map[3].parameter".to_owned(),
                side: "input",
            },
            SignatureFault::UnknownParameter {
                at: "output_map[0].parameter".to_owned(),
                side: "output",
            },
        ]
    );
}

#[test]
fn a_parameter_mapped_twice_is_refused() {
    let mut inputs = required();
    inputs.push(input("riskType", "String"));
    let outputs = [output("risk", "risk_score"), output("risk", "risk_real")];
    let faults = check(&risk(&inputs, &outputs), &catalogue(), variables)
        .expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![
            SignatureFault::SuppliedTwice {
                at: "input_map[3]".to_owned()
            },
            SignatureFault::SuppliedTwice {
                at: "output_map[1]".to_owned()
            },
        ]
    );
}

#[test]
fn a_required_input_nothing_supplies_is_refused() {
    let inputs = [
        input("riskType", "String"),
        input("dateOfBirth", "Iso8601_date"),
    ];
    let faults = check(&risk(&inputs, &[]), &catalogue(), variables)
        .expect_err("the call should be refused");
    assert_eq!(
        faults,
        vec![SignatureFault::Unsupplied {
            parameter: "isSmoker".to_owned()
        }]
    );
}

#[test]
fn a_call_to_an_unconfigured_system_is_refused() {
    let call = call("urn:example:elsewhere", "calc_risk", &required(), &[]);
    let faults = check(&call, &catalogue(), variables).expect_err("the call should be refused");
    assert_eq!(faults, vec![SignatureFault::UnknownSystem]);
}

#[test]
fn a_call_to_an_operation_the_system_does_not_publish_is_refused() {
    let call = call("urn:example:risk", "calc_score", &required(), &[]);
    let faults = check(&call, &catalogue(), variables).expect_err("the call should be refused");
    assert_eq!(faults, vec![SignatureFault::UnknownOperation]);
}

// NOTE: docs/architecture.md section 7.6: the built-in systems run what they
// name, and check the call against it themselves.
#[test]
fn a_call_to_a_built_in_system_reaches_the_built_in() {
    let call = call("cdr.aql", "run", &[], &[]);
    let catalogue = SystemCatalogue::default();
    let target = check(&call, &catalogue, variables);
    assert_eq!(target, Ok(Target::BuiltIn(BuiltIn::CdrAql)));
}
