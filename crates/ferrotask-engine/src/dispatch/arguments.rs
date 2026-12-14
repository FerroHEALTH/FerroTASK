// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A call's `input_map` evaluated over the context values its task or
//! variable reads (PROC 2.0.0 draft, `SYSTEM_CALL`, `QUERY_CALL` and
//! `PARAMETER_MAPPING`; `docs/architecture.md` section 7.6).
//!
//! [`evaluate`] binds the stored values in the plan's context and
//! evaluates each mapping's inline expression to a `PARAMETER_VALUE` under
//! the signature's input name, with the type it checked as, and names the
//! patient-derived variables the arguments read. An input whose value is
//! absent or unknown is left out, as a decision call's is, so the target
//! sees no value the engine does not hold.

use std::collections::BTreeSet;

use openehr_lang::v1_1::el::value::{ElEvalError, ElValue};
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::parameter_mapping::ParameterMapping;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde::ser::{Error as _, SerializeSeq as _};

use crate::condition::compile::{Condition, ConditionError};
use crate::condition::context::{Origin, PlanContext, PlanContextError};
use crate::condition::outcome::{BindError, bind};
use crate::condition::values::ContextValues;

/// An `input_map` that does not evaluate; nothing is sent.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ArgumentError {
    /// The plan context cannot be built.
    #[error("the plan context cannot be built")]
    Context(#[source] PlanContextError),
    /// A stored value cannot be bound.
    #[error(transparent)]
    Bind(#[from] BindError),
    /// A mapping names a library expression or none.
    #[error("the input {parameter} has no inline expression")]
    NotInline {
        /// The signature's input name.
        parameter: String,
    },
    /// A mapping's expression does not compile.
    #[error("the expression of the input {parameter} does not compile")]
    Expression {
        /// The signature's input name.
        parameter: String,
        /// Why.
        #[source]
        source: ConditionError,
    },
    /// A mapping's expression does not evaluate.
    #[error("the expression of the input {parameter} does not evaluate")]
    Evaluation {
        /// The signature's input name.
        parameter: String,
        /// Why.
        #[source]
        source: ElEvalError,
    },
    /// A value has no canonical JSON form.
    #[error("the value of the input {parameter} has no JSON form")]
    Unwritable {
        /// The signature's input name.
        parameter: String,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
}

/// A call's evaluated inputs and what they read. Its `Debug` rendering
/// names no value.
#[derive(Clone, Default, PartialEq)]
pub struct Arguments {
    /// The inputs, in `input_map` order.
    pub parameters: Vec<ParameterValue>,
    /// The patient-derived variables the inputs read, by name.
    pub basis: BTreeSet<String>,
}

impl std::fmt::Debug for Arguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Arguments")
            .field("parameters", &super::Names(&self.parameters))
            .field("basis", &self.basis)
            .finish()
    }
}

impl Arguments {
    /// Returns [`Origin::Patient`] when an input reads patient data.
    #[must_use]
    pub fn origin(&self) -> Origin {
        if self.basis.is_empty() {
            Origin::Workflow
        } else {
            Origin::Patient
        }
    }
}

/// Evaluates a call's `input_map`, `mappings`, over the context of `plan`
/// with the stored `values` the task or variable reads.
///
/// # Errors
///
/// Returns an [`ArgumentError`] for a context or an expression that does
/// not compile, a value that cannot be bound, an expression that does not
/// evaluate and a value with no JSON form.
pub fn evaluate(
    plan: &WorkPlan,
    mappings: &[ParameterMapping],
    values: &[&ContextValue],
) -> Result<Arguments, ArgumentError> {
    let mut arguments = Arguments::default();
    if mappings.is_empty() {
        return Ok(arguments);
    }
    let context = PlanContext::of(plan).map_err(ArgumentError::Context)?;
    let (bound, _) = bind(&context, values)?;
    for mapping in mappings {
        let parameter = || mapping.parameter.clone();
        let condition = compile(&context, mapping.expression.as_deref(), &parameter)?;
        arguments.basis.extend(
            condition
                .free_variables()
                .iter()
                .filter(|(_, origin)| **origin == Origin::Patient)
                .map(|(name, _)| name.as_str().to_owned()),
        );
        let value = condition
            .evaluate(&bound)
            .map_err(|source| ArgumentError::Evaluation {
                parameter: parameter(),
                source,
            })?;
        let Some(value) = value else {
            continue;
        };
        // NOTE: no specification governs this: our own design; the value goes through its text, so a Real keeps the form it is written in.
        let value = serde_json::to_string(&Written(&value))
            .and_then(|text| serde_json::from_str(&text))
            .map_err(|source| ArgumentError::Unwritable {
                parameter: parameter(),
                source,
            })?;
        arguments.parameters.push(ParameterValue {
            name: parameter(),
            r#type: condition.ty().to_string(),
            value,
        });
    }
    Ok(arguments)
}

/// One mapping's `expression`, compiled.
fn compile(
    context: &PlanContext,
    expression: Option<&ContextExpression>,
    parameter: &dyn Fn() -> String,
) -> Result<Condition, ArgumentError> {
    let (inline, library) = match expression {
        Some(e) => (e.expression.as_deref(), &e.library_ref),
        None => (None, &None),
    };
    let Some(source) = inline.filter(|_| library.is_none()) else {
        return Err(ArgumentError::NotInline {
            parameter: parameter(),
        });
    };
    Condition::compile(source, context).map_err(|source| ArgumentError::Expression {
        parameter: parameter(),
        source,
    })
}

/// An EL value in the JSON form a `CONTEXT_VALUE` holds it in: a model
/// object as its canonical JSON, a primitive or a temporal value as its
/// JSON form, and a list or set item by item.
struct Written<'a>(&'a ElValue);

impl serde::Serialize for Written<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ElValue::Boolean(value) => serializer.serialize_bool(*value),
            ElValue::Integer(value) => serializer.serialize_i32(*value),
            ElValue::Integer64(value) => serializer.serialize_i64(*value),
            ElValue::Real(value) => serializer.serialize_f32(*value),
            ElValue::Double(value) => serializer.serialize_f64(*value),
            ElValue::String(text)
            | ElValue::Date(text)
            | ElValue::Time(text)
            | ElValue::DateTime(text)
            | ElValue::Duration(text) => serializer.serialize_str(text),
            ElValue::List(items) | ElValue::Set(items) => {
                let mut sequence = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    sequence.serialize_element(&Written(item))?;
                }
                sequence.end()
            }
            value => match ContextValues::object_json(value) {
                Some(object) => object.serialize(serializer),
                None => Err(S::Error::custom("the value has no JSON form")),
            },
        }
    }
}
