// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The signature of a `SYSTEM_CALL`, taken from the system it names, and
//! the load-time check of a call against it.
//!
//! A `SYSTEM_CALL` "calls an operation of an application or service" by its
//! `service` and `operation`, with its parameters in `input_map` and
//! `output_map` (PROC 2.0.0 draft, the `SYSTEM_CALL` and
//! `PARAMETER_MAPPING` classes); the draft gives no signature of its own. A
//! deployment declares each system's operations, with their inputs and
//! outputs, in the `systems` runtime setting (`docs/architecture.md`
//! sections 7.6 and 25.11); a [`SystemCatalogue`] holds those declarations
//! and [`check`] refuses a call that disagrees with them, before the
//! artefact is accepted. [`SystemCaller`] is the port a checked call is
//! made through at run time.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;

use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::parameter_mapping::ParameterMapping;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCallData;
use openehr_rm::v1_2::data_types::uri::dv_uri::DvUri;
use serde_json::value::RawValue;

use crate::expression::type_conforms;

/// The name of the built-in system that runs a `QUERY_CALL` as a stored AQL
/// query on the CDR (`docs/architecture.md` section 7.6).
pub const CDR_AQL: &str = "cdr.aql";

/// One input or output of an operation's signature.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    /// The parameter's name in the system's API.
    pub name: String,
    /// The parameter's type, a BMM type name such as `String` or
    /// `List<DV_CODED_TEXT>`, the type vocabulary of the PROC 2.0.0 draft's
    /// expressions.
    pub r#type: String,
    /// Whether a call may leave the input out; every input is required
    /// unless the system says otherwise. An output is never required.
    #[serde(default)]
    pub optional: bool,
}

/// One operation a configured system publishes, with its signature.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// The operation's name, which `SYSTEM_CALL.call_name` names.
    pub name: String,
    /// The operation's inputs, each name once.
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    /// The operation's outputs, each name once.
    #[serde(default)]
    pub outputs: Vec<Parameter>,
}

/// The built-in systems, whose calls are checked by the built-in itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltIn {
    /// [`CDR_AQL`].
    CdrAql,
}

impl BuiltIn {
    /// Returns the built-in system a `system_id` names, if any.
    #[must_use]
    pub fn named(system_id: &str) -> Option<Self> {
        match system_id {
            CDR_AQL => Some(Self::CdrAql),
            _ => None,
        }
    }
}

/// The operations a deployment's configured systems publish, by system and
/// operation name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemCatalogue {
    systems: BTreeMap<String, BTreeMap<String, Operation>>,
}

impl SystemCatalogue {
    /// Builds the catalogue from each system's name and operations.
    ///
    /// The `systems` setting's validation holds each system and operation
    /// name to one entry, so a later duplicate replaces an earlier one only
    /// in a catalogue built from unvalidated input.
    #[must_use]
    pub fn new<'a>(systems: impl IntoIterator<Item = (&'a str, &'a [Operation])>) -> Self {
        let systems = systems
            .into_iter()
            .map(|(name, operations)| {
                let operations = operations
                    .iter()
                    .map(|operation| (operation.name.clone(), operation.clone()))
                    .collect();
                (name.to_owned(), operations)
            })
            .collect();
        Self { systems }
    }

    /// Returns the operation a system publishes under a name.
    #[must_use]
    pub fn operation(&self, system: &str, operation: &str) -> Option<&Operation> {
        self.systems.get(system)?.get(operation)
    }
}

/// What a call that passes [`check`] reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    /// A built-in system; the built-in checks the call's parameters against
    /// what it runs (the stored query, the guideline).
    BuiltIn(BuiltIn),
    /// An operation of a configured system, whose signature the call
    /// agrees with.
    Configured(&'a Operation),
}

/// One way a `SYSTEM_CALL` disagrees with the system it names.
///
/// Each fault names the attribute it was found at, relative to the call, so
/// the caller prefixes the element's path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SignatureFault {
    /// `service` names neither a built-in nor a configured system.
    #[error("service: no built-in or configured system has this name")]
    UnknownSystem,
    /// `operation` names no operation the system publishes.
    #[error("operation: the system publishes no operation of this name")]
    UnknownOperation,
    /// A mapping names no input, or no output, of the signature.
    #[error("{at}: the operation has no {side} of this name")]
    UnknownParameter {
        /// The attribute, such as `input_map[0].parameter`.
        at: String,
        /// `input` or `output`.
        side: &'static str,
    },
    /// A mapping's type does not conform to the type it is passed to: an
    /// input expression's to the signature's input, or the signature's
    /// output to the receiving variable's.
    #[error("{at}: {found} does not conform to {expected}")]
    TypeMismatch {
        /// The attribute, such as `input_map[0].expression`.
        at: String,
        /// The type the value is passed to.
        expected: String,
        /// The type of the value passed.
        found: String,
    },
    /// An output mapping's `variable` names no context variable.
    #[error("{at}: no context variable has this name")]
    UnknownVariable {
        /// The attribute, such as `output_map[0].variable`.
        at: String,
    },
    /// A parameter is mapped more than once on the same side.
    #[error("{at}: the parameter is already mapped")]
    SuppliedTwice {
        /// The attribute of the second mapping.
        at: String,
    },
    /// A required input of the signature is supplied by nothing.
    #[error("the required input {parameter} is not supplied")]
    Unsupplied {
        /// The signature's input name, a name of the system's API.
        parameter: String,
    },
}

/// Checks a non-decision `SYSTEM_CALL` against the signature of the
/// operation it names.
///
/// `service` names the system by its configured name and `operation` one of
/// its operations. Every `input_map` member names an input of the signature
/// once, and its expression's type conforms to the input's; every required
/// input is mapped. Every `output_map` member names an output once, and the
/// output's type conforms to that of the context variable it fills, which
/// `variable_type` answers. A `DECISION_CALL` is checked against its
/// module's signature instead (PROC 2.0.0 draft, "Decision calls").
///
/// # Errors
///
/// Returns every [`SignatureFault`] the call shows. A call to an unknown
/// system or operation shows that fault alone.
pub fn check<'a, 'v>(
    call: &SystemCallData,
    catalogue: &'a SystemCatalogue,
    variable_type: impl Fn(&str) -> Option<&'v str>,
) -> Result<Target<'a>, Vec<SignatureFault>> {
    let service = service(call);
    if let Some(built_in) = BuiltIn::named(service) {
        return Ok(Target::BuiltIn(built_in));
    }
    if !catalogue.systems.contains_key(service) {
        return Err(vec![SignatureFault::UnknownSystem]);
    }
    let Some(operation) = catalogue.operation(service, &call.operation) else {
        return Err(vec![SignatureFault::UnknownOperation]);
    };
    let mut faults = inputs(operation, call.input_map.as_deref().unwrap_or_default());
    faults.extend(outputs(
        operation,
        call.output_map.as_deref().unwrap_or_default(),
        variable_type,
    ));
    if faults.is_empty() {
        Ok(Target::Configured(operation))
    } else {
        Err(faults)
    }
}

/// The signature's parameters by name.
fn by_name(parameters: &[Parameter]) -> BTreeMap<&str, &Parameter> {
    parameters
        .iter()
        .map(|parameter| (parameter.name.as_str(), parameter))
        .collect()
}

/// Returns the declared parameter a mapping names, recording a fault when
/// it names none or one already mapped.
fn mapped<'p>(
    signature: &BTreeMap<&str, &'p Parameter>,
    mapping: &ParameterMapping,
    (side, at): (&'static str, &str),
    mapped: &mut BTreeSet<String>,
    faults: &mut Vec<SignatureFault>,
) -> Option<&'p Parameter> {
    let Some(parameter) = signature.get(mapping.parameter.as_str()).copied() else {
        faults.push(SignatureFault::UnknownParameter {
            at: format!("{at}.parameter"),
            side,
        });
        return None;
    };
    if mapped.insert(mapping.parameter.clone()) {
        Some(parameter)
    } else {
        faults.push(SignatureFault::SuppliedTwice { at: at.to_owned() });
        None
    }
}

/// Lists how `input_map` disagrees with the operation's inputs.
fn inputs(operation: &Operation, input_map: &[ParameterMapping]) -> Vec<SignatureFault> {
    let signature = by_name(&operation.parameters);
    let mut faults = Vec::new();
    let mut supplied = BTreeSet::new();
    for (index, mapping) in input_map.iter().enumerate() {
        let at = format!("input_map[{index}]");
        let Some(parameter) = mapped(
            &signature,
            mapping,
            ("input", &at),
            &mut supplied,
            &mut faults,
        ) else {
            continue;
        };
        // NOTE: PROC 2.0.0 draft, PARAMETER_MAPPING `Inv_one_side`: the loader
        // refuses an input without its expression, so only a present one is typed.
        if let Some(expression) = &mapping.expression {
            let found = match expression.as_ref() {
                ContextExpression::BooleanContextExpression(e) => &e.r#type,
                ContextExpression::ContextExpression(e) => &e.r#type,
            };
            if !type_conforms(found, &parameter.r#type) {
                faults.push(SignatureFault::TypeMismatch {
                    at: format!("{at}.expression"),
                    expected: parameter.r#type.clone(),
                    found: found.clone(),
                });
            }
        }
    }
    for parameter in &operation.parameters {
        if !parameter.optional && !supplied.contains(&parameter.name) {
            faults.push(SignatureFault::Unsupplied {
                parameter: parameter.name.clone(),
            });
        }
    }
    faults
}

/// Lists how `output_map` disagrees with the operation's outputs and the
/// variables they fill.
fn outputs<'v>(
    operation: &Operation,
    output_map: &[ParameterMapping],
    variable_type: impl Fn(&str) -> Option<&'v str>,
) -> Vec<SignatureFault> {
    let signature = by_name(&operation.outputs);
    let mut faults = Vec::new();
    let mut filled = BTreeSet::new();
    for (index, mapping) in output_map.iter().enumerate() {
        let at = format!("output_map[{index}]");
        let Some(output) = mapped(
            &signature,
            mapping,
            ("output", &at),
            &mut filled,
            &mut faults,
        ) else {
            continue;
        };
        // NOTE: PROC 2.0.0 draft, PARAMETER_MAPPING `Inv_one_side`: the loader
        // refuses an output without its variable, so only a present one is typed.
        let Some(variable) = &mapping.variable else {
            continue;
        };
        match variable_type(variable) {
            None => faults.push(SignatureFault::UnknownVariable {
                at: format!("{at}.variable"),
            }),
            Some(declared) if !type_conforms(&output.r#type, declared) => {
                faults.push(SignatureFault::TypeMismatch {
                    at: format!("{at}.variable"),
                    expected: declared.to_owned(),
                    found: output.r#type.clone(),
                });
            }
            Some(_) => {}
        }
    }
    faults
}

/// Returns the name of the system a call's `service` names.
#[must_use]
pub fn service(call: &SystemCallData) -> &str {
    match &call.service {
        DvUri::DvUri(uri) => uri.value.as_str(),
        DvUri::DvEhrUri(uri) => uri.value.as_str(),
    }
}

/// One `SYSTEM_CALL` as the engine makes it. Its `Debug` rendering names
/// no value.
#[derive(Clone)]
pub struct SystemRequest {
    /// The configured system, by the name `service` gives.
    pub system: String,
    /// The operation.
    pub operation: String,
    /// One canonical JSON value per input the call supplies, by the
    /// signature's input name.
    pub inputs: BTreeMap<String, Box<RawValue>>,
}

impl fmt::Debug for SystemRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemRequest")
            .field("system", &self.system)
            .field("operation", &self.operation)
            .field("inputs", &self.inputs.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// What an operation answered: one canonical JSON value per output it
/// returned, by the signature's output name. An output it left out has no
/// value. Its `Debug` rendering names no value.
#[derive(Clone, Default)]
pub struct SystemAnswer {
    /// The outputs returned.
    pub outputs: BTreeMap<String, Box<RawValue>>,
}

impl fmt::Debug for SystemAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemAnswer")
            .field("outputs", &self.outputs.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// The port a non-decision `SYSTEM_CALL` is made through: the operations
/// of the deployment's configured systems.
///
/// An implementation never answers a call it could not make with an
/// answer: every refusal and failure is [`SystemCaller::Error`], which
/// carries the upstream status when the system gave one.
pub trait SystemCaller {
    /// A call that did not reach an answer of the operation.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Makes `request` once.
    fn call(
        &self,
        request: &SystemRequest,
    ) -> impl Future<Output = Result<SystemAnswer, Self::Error>> + Send;
}
