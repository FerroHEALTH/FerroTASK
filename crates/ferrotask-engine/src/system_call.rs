// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The signature of a Task Planning `SYSTEM_CALL`, taken from the system it
//! names, and the load-time check of a call against it.
//!
//! A `SYSTEM_CALL` carries no signature of its own: "The formal signature of
//! the call is the one the system identified by `_system_id_` publishes for
//! `_call_name_`" (PROC TP §5.3.3.1, patched by FerroTASK #103). A
//! deployment declares each system's operations, with their parameters, in
//! the `systems` runtime setting (`docs/architecture.md` sections 7.6 and
//! 25.11); a [`SystemCatalogue`] holds those declarations and [`check`]
//! refuses a call whose parameters disagree with them, before the artefact
//! is accepted.

use std::collections::{BTreeMap, BTreeSet};

use openehr_lang::v1_0::obsolete_elom::types::el_type_def::ElTypeDef;
use openehr_proc::v1_7::task_planning::definition::parameter_def::ParameterDef;
use openehr_proc::v1_7::task_planning::definition::parameter_mapping::ParameterMapping;
use openehr_proc::v1_7::task_planning::definition::system_call::SystemCall;

/// The name of the built-in system that runs a `QUERY_CALL` as a stored AQL
/// query on the CDR (`docs/architecture.md` section 7.6).
pub const CDR_AQL: &str = "cdr.aql";

/// The name of the built-in system that evaluates a deployed GDL2 guideline
/// for the plan's subject (`docs/architecture.md` section 7.6).
pub const GDL2_EVALUATE: &str = "gdl2.evaluate";

/// A descendant class of LANG `EL_TYPE_DEF`, the type of a parameter.
///
/// PROC TP §5.3.3.2 types `PARAMETER_DEF.type` as `EL_TYPE_DEF`, the one
/// type-definition class FerroTASK names (FerroTASK #226). A signature names
/// each parameter's type by its class name, and a bound parameter's
/// `EL_TYPE_DEF` reads into the same reference through
/// [`TypeDefClass::of`], so the two compare exactly.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum TypeDefClass {
    /// `TYPE_DEF_BOOLEAN`.
    #[serde(rename = "TYPE_DEF_BOOLEAN")]
    Boolean,
    /// `TYPE_DEF_DATE`.
    #[serde(rename = "TYPE_DEF_DATE")]
    Date,
    /// `TYPE_DEF_DATE_TIME`.
    #[serde(rename = "TYPE_DEF_DATE_TIME")]
    DateTime,
    /// `TYPE_DEF_DURATION`.
    #[serde(rename = "TYPE_DEF_DURATION")]
    Duration,
    /// `TYPE_DEF_INTEGER`.
    #[serde(rename = "TYPE_DEF_INTEGER")]
    Integer,
    /// `TYPE_DEF_OBJECT_REF`.
    #[serde(rename = "TYPE_DEF_OBJECT_REF")]
    ObjectRef,
    /// `TYPE_DEF_REAL`.
    #[serde(rename = "TYPE_DEF_REAL")]
    Real,
    /// `TYPE_DEF_STRING`.
    #[serde(rename = "TYPE_DEF_STRING")]
    String,
    /// `TYPE_DEF_TERMINOLOGY_CODE`.
    #[serde(rename = "TYPE_DEF_TERMINOLOGY_CODE")]
    TerminologyCode,
    /// `TYPE_DEF_TIME`.
    #[serde(rename = "TYPE_DEF_TIME")]
    Time,
    /// `TYPE_DEF_URI`.
    #[serde(rename = "TYPE_DEF_URI")]
    Uri,
}

impl TypeDefClass {
    /// Returns the class of a read `EL_TYPE_DEF`.
    #[must_use]
    pub fn of(type_def: &ElTypeDef) -> Self {
        match type_def {
            ElTypeDef::TypeDefBoolean(_) => Self::Boolean,
            ElTypeDef::TypeDefDate(_) => Self::Date,
            ElTypeDef::TypeDefDateTime(_) => Self::DateTime,
            ElTypeDef::TypeDefDuration(_) => Self::Duration,
            ElTypeDef::TypeDefInteger(_) => Self::Integer,
            ElTypeDef::TypeDefObjectRef(_) => Self::ObjectRef,
            ElTypeDef::TypeDefReal(_) => Self::Real,
            ElTypeDef::TypeDefString(_) => Self::String,
            ElTypeDef::TypeDefTerminologyCode(_) => Self::TerminologyCode,
            ElTypeDef::TypeDefTime(_) => Self::Time,
            ElTypeDef::TypeDefUri(_) => Self::Uri,
        }
    }

    /// Returns the LANG class name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Boolean => "TYPE_DEF_BOOLEAN",
            Self::Date => "TYPE_DEF_DATE",
            Self::DateTime => "TYPE_DEF_DATE_TIME",
            Self::Duration => "TYPE_DEF_DURATION",
            Self::Integer => "TYPE_DEF_INTEGER",
            Self::ObjectRef => "TYPE_DEF_OBJECT_REF",
            Self::Real => "TYPE_DEF_REAL",
            Self::String => "TYPE_DEF_STRING",
            Self::TerminologyCode => "TYPE_DEF_TERMINOLOGY_CODE",
            Self::Time => "TYPE_DEF_TIME",
            Self::Uri => "TYPE_DEF_URI",
        }
    }
}

/// One parameter of an operation's signature.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    /// The parameter's name in the system's API.
    pub name: String,
    /// The parameter's type.
    pub r#type: TypeDefClass,
    /// Whether a call may leave the parameter out; every parameter is
    /// required unless the system says otherwise.
    #[serde(default)]
    pub optional: bool,
}

/// One operation a configured system publishes, with its signature.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// The operation's name, which `SYSTEM_CALL.call_name` names.
    pub name: String,
    /// The operation's parameters, each name once.
    #[serde(default)]
    pub parameters: Vec<Parameter>,
}

/// The built-in systems, whose calls are checked by the built-in itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltIn {
    /// [`CDR_AQL`].
    CdrAql,
    /// [`GDL2_EVALUATE`].
    Gdl2Evaluate,
}

impl BuiltIn {
    /// Returns the built-in system a `system_id` names, if any.
    #[must_use]
    pub fn named(system_id: &str) -> Option<Self> {
        match system_id {
            CDR_AQL => Some(Self::CdrAql),
            GDL2_EVALUATE => Some(Self::Gdl2Evaluate),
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
    pub fn operation(&self, system_id: &str, call_name: &str) -> Option<&Operation> {
        self.systems.get(system_id)?.get(call_name)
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
    /// `system_id` names neither a built-in nor a configured system.
    #[error("system_id: no built-in or configured system has this name")]
    UnknownSystem,
    /// `call_name` names no operation the system publishes.
    #[error("call_name: the system publishes no operation of this name")]
    UnknownOperation,
    /// A bound or mapped parameter names no parameter of the signature.
    #[error("{at}: the operation has no parameter of this name")]
    UnknownParameter {
        /// The attribute, such as `bound_parameters[0].name`.
        at: String,
    },
    /// A bound parameter's type is not the signature's.
    #[error("{at}: the operation types this parameter as {expected}, not {found}")]
    TypeMismatch {
        /// The attribute, such as `bound_parameters[0].type`.
        at: String,
        /// The signature's type class.
        expected: &'static str,
        /// The bound parameter's type class.
        found: &'static str,
    },
    /// A parameter is supplied more than once across `parameter_map` and
    /// `bound_parameters`.
    #[error("{at}: the parameter is already supplied")]
    SuppliedTwice {
        /// The attribute of the second supply.
        at: String,
    },
    /// A required parameter of the signature is supplied by nothing.
    #[error("the required parameter {parameter} is not supplied")]
    Unsupplied {
        /// The signature's parameter name, a name of the system's API.
        parameter: String,
    },
}

/// Checks a `SYSTEM_CALL` against the signature of the operation it names.
///
/// The parameters of a call are the union of `parameter_map` and
/// `bound_parameters`, "where either may be empty" (PROC TP §5.3.1); every
/// name in them is a parameter of the signature, supplied once, and a bound
/// parameter's `EL_TYPE_DEF` is the signature's type. Every required
/// parameter is supplied, since "when the call is invoked, all required
/// parameters are passed" (§5.3.1). A `QUERY_CALL` also takes a parameter
/// from a Work Plan context value of the same name (§5.3.2), which
/// `is_context_value` answers.
///
/// # Errors
///
/// Returns every [`SignatureFault`] the call shows. A call to an unknown
/// system or operation shows that fault alone.
pub fn check<'a>(
    call: &SystemCall,
    catalogue: &'a SystemCatalogue,
    is_context_value: impl Fn(&str) -> bool,
) -> Result<Target<'a>, Vec<SignatureFault>> {
    let (system_id, call_name, parameter_map, bound_parameters, implicit) = match call {
        SystemCall::ApiCall(call) => (
            &call.system_id,
            &call.call_name,
            &call.parameter_map,
            &call.bound_parameters,
            false,
        ),
        SystemCall::QueryCall(call) => (
            &call.system_id,
            &call.call_name,
            &call.parameter_map,
            &call.bound_parameters,
            true,
        ),
    };
    if let Some(built_in) = BuiltIn::named(system_id) {
        return Ok(Target::BuiltIn(built_in));
    }
    if !catalogue.systems.contains_key(system_id.as_str()) {
        return Err(vec![SignatureFault::UnknownSystem]);
    }
    let Some(operation) = catalogue.operation(system_id, call_name) else {
        return Err(vec![SignatureFault::UnknownOperation]);
    };
    let faults = agree(
        operation,
        parameter_map.as_deref().unwrap_or_default(),
        bound_parameters.as_deref().unwrap_or_default(),
        |name| implicit && is_context_value(name),
    );
    if faults.is_empty() {
        Ok(Target::Configured(operation))
    } else {
        Err(faults)
    }
}

/// Lists how the supplied parameters disagree with the operation's
/// signature.
fn agree(
    operation: &Operation,
    parameter_map: &[ParameterMapping],
    bound_parameters: &[ParameterDef],
    implicit: impl Fn(&str) -> bool,
) -> Vec<SignatureFault> {
    let signature: BTreeMap<&str, &Parameter> = operation
        .parameters
        .iter()
        .map(|parameter| (parameter.name.as_str(), parameter))
        .collect();
    let mut faults = Vec::new();
    let mut supplied = BTreeSet::new();
    let mut supply = |name: &str, at: String, faults: &mut Vec<SignatureFault>| {
        let known = signature.get(name).copied();
        if known.is_none() {
            faults.push(SignatureFault::UnknownParameter {
                at: format!("{at}.name"),
            });
        } else if !supplied.insert(name.to_owned()) {
            faults.push(SignatureFault::SuppliedTwice { at });
        }
        known
    };
    for (index, mapping) in parameter_map.iter().enumerate() {
        supply(
            &mapping.name,
            format!("parameter_map[{index}]"),
            &mut faults,
        );
    }
    for (index, bound) in bound_parameters.iter().enumerate() {
        let at = format!("bound_parameters[{index}]");
        let Some(parameter) = supply(&bound.name, at.clone(), &mut faults) else {
            continue;
        };
        let found = TypeDefClass::of(&bound.r#type);
        if found != parameter.r#type {
            faults.push(SignatureFault::TypeMismatch {
                at: format!("{at}.type"),
                expected: parameter.r#type.name(),
                found: found.name(),
            });
        }
    }
    for parameter in &operation.parameters {
        let name = parameter.name.as_str();
        if !parameter.optional && !supplied.contains(name) && !implicit(name) {
            faults.push(SignatureFault::Unsupplied {
                parameter: parameter.name.clone(),
            });
        }
    }
    faults
}
