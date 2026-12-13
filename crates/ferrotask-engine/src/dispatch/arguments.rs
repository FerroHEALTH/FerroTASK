// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A `SYSTEM_CALL`'s `input_map` evaluated over the context values its
//! task reads (PROC 2.0.0 draft, `SYSTEM_CALL` and `PARAMETER_MAPPING`;
//! `docs/architecture.md` section 7.6).
//!
//! [`evaluate`] binds the stored values in the plan's context and
//! evaluates each mapping's inline expression to the canonical JSON the
//! dispatch carries under the signature's input name. An input whose value
//! is absent or unknown is left out, as a decision call's is, so the
//! target sees no value the engine does not hold.

use std::collections::BTreeMap;

use openehr_lang::v1_1::el::value::{ElEvalError, ElValue};
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCallData;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde::ser::{Error as _, SerializeSeq as _};

use super::Arguments;
use crate::condition::compile::{Condition, ConditionError};
use crate::condition::context::{PlanContext, PlanContextError};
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

/// Evaluates `call`'s `input_map` over the context of `plan` with the
/// stored `values` the task reads.
///
/// # Errors
///
/// Returns an [`ArgumentError`] for a context or an expression that does
/// not compile, a value that cannot be bound, an expression that does not
/// evaluate and a value with no JSON form.
pub fn evaluate(
    plan: &WorkPlan,
    call: &SystemCallData,
    values: &[&ContextValue],
) -> Result<Arguments, ArgumentError> {
    let mappings = call.input_map.as_deref().unwrap_or_default();
    if mappings.is_empty() {
        return Ok(Arguments::default());
    }
    let context = PlanContext::of(plan).map_err(ArgumentError::Context)?;
    let (bound, _) = bind(&context, values)?;
    let mut arguments = BTreeMap::new();
    for mapping in mappings {
        let parameter = || mapping.parameter.clone();
        let Some(value) = input(&context, &bound, mapping.expression.as_deref(), &parameter)?
        else {
            continue;
        };
        let json = serde_json::value::to_raw_value(&Written(&value)).map_err(|source| {
            ArgumentError::Unwritable {
                parameter: parameter(),
                source,
            }
        })?;
        arguments.insert(parameter(), json);
    }
    Ok(Arguments::new(arguments))
}

/// The value one mapping's `expression` gives over `bound`; `None` when it
/// is absent or unknown.
fn input(
    context: &PlanContext,
    bound: &ContextValues<'_>,
    expression: Option<&ContextExpression>,
    parameter: &dyn Fn() -> String,
) -> Result<Option<ElValue>, ArgumentError> {
    let (inline, library) = match expression {
        Some(ContextExpression::ContextExpression(e)) => (e.expression.as_deref(), &e.library_ref),
        Some(ContextExpression::BooleanContextExpression(e)) => {
            (e.expression.as_deref(), &e.library_ref)
        }
        None => (None, &None),
    };
    let Some(source) = inline.filter(|_| library.is_none()) else {
        return Err(ArgumentError::NotInline {
            parameter: parameter(),
        });
    };
    let condition =
        Condition::compile(source, context).map_err(|source| ArgumentError::Expression {
            parameter: parameter(),
            source,
        })?;
    condition
        .evaluate(bound)
        .map_err(|source| ArgumentError::Evaluation {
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
