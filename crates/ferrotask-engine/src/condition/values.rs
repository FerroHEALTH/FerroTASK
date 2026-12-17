// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The EL value environment over a plan's context values.
//!
//! A variable the caller has not set is absent, and an expression that reads
//! it is unknown rather than a default (`docs/architecture.md` section 6.3).
//! A context expression is evaluated where it is read, over the same values,
//! so its value always follows the variables it depends on: an expression
//! names no stored value of its own (PROC 2.0.0 draft, "Plan data context").

use std::collections::BTreeMap;

use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::eval::evaluate;
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::{
    ElEvalError, ElEvalErrorKind, ElIntervalValue, ElValue, ValueEnv, ValueScope,
};
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;

use crate::condition::context::{ContextError, Declared, PlanContext, VariableName};
use crate::condition::rm;

/// The values of a plan's context variables for one evaluation.
#[derive(Debug, Clone)]
pub struct ContextValues<'c> {
    context: &'c PlanContext,
    values: BTreeMap<VariableName, ElValue>,
}

impl<'c> ContextValues<'c> {
    /// Returns an environment over `context` in which every variable is
    /// absent.
    #[must_use]
    pub fn new(context: &'c PlanContext) -> Self {
        Self {
            context,
            values: BTreeMap::new(),
        }
    }

    /// Sets the variable `name` to `value`.
    ///
    /// # Errors
    ///
    /// [`ValueError::Name`] for a name that is no identifier,
    /// [`ValueError::Unknown`] for a name the context does not declare,
    /// [`ValueError::NotAVariable`] for a constant or an expression, and
    /// [`ValueError::Mismatch`] for a value of another type than the
    /// variable's.
    pub fn set(&mut self, name: &str, value: ElValue) -> Result<(), ValueError> {
        let key = VariableName::new(name).map_err(ValueError::Name)?;
        let declared = match self.context.declared(&key) {
            None => {
                return Err(ValueError::Unknown {
                    name: name.to_owned(),
                });
            }
            Some(Declared::Variable { ty, .. }) => ty,
            Some(Declared::Constant { .. } | Declared::Expression(_)) => {
                return Err(ValueError::NotAVariable {
                    name: name.to_owned(),
                });
            }
        };
        let found = value_type(&value);
        if !conforms(&found, declared, self.context) {
            return Err(ValueError::Mismatch {
                name: name.to_owned(),
                declared: declared.clone(),
                found,
            });
        }
        self.values.insert(key, value);
        Ok(())
    }

    /// Sets the variable `name` to the RM data value `value`.
    ///
    /// # Errors
    ///
    /// [`ValueError::DataValueJson`] or [`ValueError::DataValueType`] when the
    /// value has no canonical JSON naming its class, and the errors of
    /// [`Self::set`].
    pub fn set_data_value(&mut self, name: &str, value: &DataValue) -> Result<(), ValueError> {
        let object = rm::object(value)?;
        self.set(name, object)
    }

    /// Sets the variable `name` to `value`, the JSON a `CONTEXT_VALUE`
    /// holds, read as the variable's declared type: a model object from its
    /// canonical JSON naming its `_type`, a primitive from its JSON form.
    ///
    /// # Errors
    ///
    /// [`ValueError::Json`] for JSON that does not read as the declared
    /// type, and the errors of [`Self::set`].
    #[expect(
        clippy::disallowed_types,
        reason = "a CONTEXT_VALUE holds its value as JSON, read here by the declared type"
    )]
    pub fn set_json(&mut self, name: &str, value: &serde_json::Value) -> Result<(), ValueError> {
        let key = VariableName::new(name).map_err(ValueError::Name)?;
        let ty = match self.context.declared(&key) {
            Some(Declared::Variable { ty, .. }) => ty,
            Some(Declared::Constant { .. } | Declared::Expression(_)) => {
                return Err(ValueError::NotAVariable {
                    name: name.to_owned(),
                });
            }
            None => {
                return Err(ValueError::Unknown {
                    name: name.to_owned(),
                });
            }
        };
        let read = json_value(ty, value).ok_or_else(|| ValueError::Json {
            name: name.to_owned(),
            declared: ty.clone(),
        })?;
        self.set(name, read)
    }

    /// Returns the canonical JSON a model object `value` holds, or `None`
    /// for any other value.
    #[must_use]
    #[expect(
        clippy::disallowed_types,
        reason = "a model object holds its canonical JSON, the seam to the generated models"
    )]
    pub fn object_json(value: &ElValue) -> Option<&serde_json::Value> {
        match value {
            ElValue::Object(object) => object.downcast::<serde_json::Value>(),
            _ => None,
        }
    }
}

impl ValueEnv for ContextValues<'_> {
    fn feature(
        &self,
        scope: ValueScope<'_>,
        name: &str,
        args: Option<&[Option<ElValue>]>,
        at: usize,
    ) -> Result<Option<ElValue>, ElEvalError> {
        match (scope, args) {
            (ValueScope::Value(ElValue::Object(object)), None) => rm::read(object, name, at),
            (ValueScope::Context, None) => self.bound_variable(name, at),
            _ => Err(unresolved(name, at)),
        }
    }

    fn bound_variable(&self, name: &str, at: usize) -> Result<Option<ElValue>, ElEvalError> {
        let Ok(key) = VariableName::new(name) else {
            return Err(unresolved(name, at));
        };
        match self.context.declared(&key) {
            None => Err(unresolved(name, at)),
            Some(Declared::Variable { .. }) => Ok(self.values.get(&key).cloned()),
            Some(Declared::Constant { value, .. }) => Ok(Some(value.clone())),
            Some(Declared::Expression(condition)) => evaluate(condition.tree(), self),
        }
    }
}

/// Reads `value` as an EL value of type `ty`: a model object from its
/// canonical JSON, a primitive from its JSON form, and a list or set item
/// by item; `None` when it does not read as `ty`.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON, read here by the declared type"
)]
fn json_value(ty: &ElType, value: &serde_json::Value) -> Option<ElValue> {
    let items = |item: &ElType| {
        value
            .as_array()?
            .iter()
            .map(|member| json_value(item, member))
            .collect::<Option<Vec<_>>>()
    };
    Some(match ty {
        ElType::Model(_) => rm::object_json(value)?,
        ElType::Boolean => ElValue::Boolean(value.as_bool()?),
        ElType::Integer => ElValue::Integer(i32::try_from(value.as_i64()?).ok()?),
        ElType::Integer64 => ElValue::Integer64(value.as_i64()?),
        ElType::Real => ElValue::Real(real(value.as_number()?)?),
        ElType::Double => ElValue::Double(value.as_f64()?),
        ElType::String => ElValue::String(value.as_str()?.to_owned()),
        ElType::Date => ElValue::Date(value.as_str()?.to_owned()),
        ElType::DateTime => ElValue::DateTime(value.as_str()?.to_owned()),
        ElType::Time => ElValue::Time(value.as_str()?.to_owned()),
        ElType::Duration => ElValue::Duration(value.as_str()?.to_owned()),
        ElType::TerminologyCode => ElValue::TerminologyCode(term_code(value)?),
        ElType::List(item) => ElValue::List(items(item)?),
        ElType::Set(item) => ElValue::Set(items(item)?),
        _ => return None,
    })
}

/// Returns the EL text `[terminology::code]` of a `Terminology_code`, which
/// is written as a `CODE_PHRASE`; `None` for any other JSON.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON, read here by the declared type"
)]
fn term_code(value: &serde_json::Value) -> Option<String> {
    // NOTE: FerroTASK #1244, PROC Serialisation, and CDS master12, Foundation types: a Terminology_code is a CODE_PHRASE, and a failed read is the refusal.
    if value.get("_type")?.as_str()? != "CODE_PHRASE" {
        return None;
    }
    let phrase: CodePhrase = serde_json::from_value(value.clone()).ok()?;
    Some(format!(
        "[{}::{}]",
        phrase.terminology_id.value, phrase.code_string
    ))
}

/// Returns the 32-bit float `number`'s decimal text rounds to, or `None`
/// outside the range of a 32-bit float.
fn real(number: &serde_json::Number) -> Option<f32> {
    // NOTE: openEHR EL, `Real` is a 32-bit float; reading the decimal text rounds once.
    number
        .to_string()
        .parse::<f32>()
        .ok()
        .filter(|real| real.is_finite())
}

/// A name the environment does not hold.
fn unresolved(name: &str, at: usize) -> ElEvalError {
    ElEvalError {
        at,
        kind: ElEvalErrorKind::Unresolved {
            name: name.to_owned(),
        },
    }
}

/// Returns the EL type of `value`: of a container, the type of its first
/// item, and `Any` when it is empty.
pub(super) fn value_type(value: &ElValue) -> ElType {
    let first = |items: &[ElValue]| items.first().map_or(ElType::Any, value_type);
    match value {
        ElValue::Boolean(_) => ElType::Boolean,
        ElValue::Integer(_) => ElType::Integer,
        ElValue::Integer64(_) => ElType::Integer64,
        ElValue::Real(_) => ElType::Real,
        ElValue::Double(_) => ElType::Double,
        ElValue::String(_) => ElType::String,
        ElValue::Character(_) => ElType::Character,
        ElValue::Date(_) => ElType::Date,
        ElValue::Time(_) => ElType::Time,
        ElValue::DateTime(_) => ElType::DateTime,
        ElValue::Duration(_) => ElType::Duration,
        ElValue::TerminologyCode(_) => ElType::TerminologyCode,
        ElValue::List(items) => ElType::List(Box::new(first(items))),
        ElValue::Set(items) => ElType::Set(Box::new(first(items))),
        ElValue::Array(items) => ElType::Array(Box::new(first(items))),
        ElValue::Map(entries) => entries.first().map_or_else(
            || ElType::Map(Box::new(ElType::Any), Box::new(ElType::Any)),
            |(key, value)| ElType::Map(Box::new(value_type(key)), Box::new(value_type(value))),
        ),
        ElValue::Interval(ElIntervalValue { lower, upper }) => {
            let bound = lower.as_ref().or(upper.as_ref());
            ElType::Interval(Box::new(
                bound.map_or(ElType::Any, |(value, _)| value_type(value)),
            ))
        }
        ElValue::Tuple(items) => ElType::Tuple(items.iter().map(value_type).collect()),
        ElValue::Object(object) => ElType::Model(object.type_name().to_owned()),
    }
}

/// A value the environment refuses to hold.
#[derive(Debug, thiserror::Error)]
pub enum ValueError {
    /// A name that is no identifier.
    #[error("the variable name does not read")]
    Name(#[source] ContextError),
    /// A name the plan context does not declare.
    #[error("the plan context declares no variable `{name}`")]
    Unknown {
        /// The name as written.
        name: String,
    },
    /// A constant or an expression, which the caller does not set.
    #[error("`{name}` is a constant or an expression, not a variable")]
    NotAVariable {
        /// The name as written.
        name: String,
    },
    /// A value of another type than the variable's.
    #[error("the variable `{name}` is declared {declared} and was given a {found}")]
    Mismatch {
        /// The name as written.
        name: String,
        /// The variable's type.
        declared: ElType,
        /// The type of the value.
        found: ElType,
    },
    /// An RM data value that does not serialise to JSON.
    #[error("the data value does not serialise to JSON")]
    DataValueJson(#[source] serde_json::Error),
    /// An RM data value whose JSON names no `_type`.
    #[error("the data value's JSON names no `_type`")]
    DataValueType,
    /// A JSON value that does not read as the variable's declared type.
    #[error("the value of `{name}` does not read as {declared}")]
    Json {
        /// The name as written.
        name: String,
        /// The variable's type.
        declared: ElType,
    },
}

#[cfg(test)]
mod tests {
    use openehr_lang::v1_1::el::types::ElType;
    use openehr_lang::v1_1::el::value::ElValue;
    use serde_json::json;

    use super::{ContextValues, ValueError};
    use crate::condition::context::{Origin, PlanContext, VariableName};

    fn context() -> PlanContext {
        let mut builder = PlanContext::builder();
        assert!(
            builder
                .variable("lactate", ElType::Real, Origin::Patient)
                .is_ok()
        );
        assert!(
            builder
                .variable("priority", ElType::TerminologyCode, Origin::Patient)
                .is_ok()
        );
        builder.build().expect("the variables build")
    }

    #[expect(
        clippy::disallowed_types,
        reason = "a CONTEXT_VALUE holds its value as JSON, the seam set_json reads"
    )]
    fn read(
        context: &PlanContext,
        value: &serde_json::Value,
    ) -> Result<Option<ElValue>, ValueError> {
        read_as(context, "lactate", value)
    }

    #[expect(
        clippy::disallowed_types,
        reason = "a CONTEXT_VALUE holds its value as JSON, the seam set_json reads"
    )]
    fn read_as(
        context: &PlanContext,
        variable: &str,
        value: &serde_json::Value,
    ) -> Result<Option<ElValue>, ValueError> {
        let mut values = ContextValues::new(context);
        values.set_json(variable, value)?;
        let name = VariableName::new(variable).expect("an identifier");
        Ok(values.values.get(&name).cloned())
    }

    #[test]
    fn a_json_number_reads_as_a_real_rounded_once_from_its_decimal_text() {
        let context = context();
        assert_eq!(
            Some(ElValue::Real(1.5)),
            read(&context, &json!(1.5)).expect("1.5 reads")
        );
        assert_eq!(
            Some(ElValue::Real(2.0)),
            read(&context, &json!(2)).expect("an integer reads")
        );
        assert_eq!(
            Some(ElValue::Real("0.1".parse::<f32>().expect("decimal text"))),
            read(&context, &json!(0.1)).expect("0.1 reads")
        );
    }

    #[test]
    fn a_number_outside_the_32_bit_range_is_refused() {
        let context = context();
        assert!(matches!(
            read(&context, &json!(1.0e39)),
            Err(ValueError::Json { .. })
        ));
        assert!(matches!(
            read(&context, &json!("1.5")),
            Err(ValueError::Json { .. })
        ));
    }

    // NOTE: FerroTASK #1244, PROC Serialisation and CDS master12, Foundation types: a
    // Terminology_code is read only as a CODE_PHRASE.
    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "a CONTEXT_VALUE holds its value as JSON, the seam set_json reads"
    )]
    fn a_terminology_code_reads_only_as_a_code_phrase() {
        let context = context();
        let phrase = json!({
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "urgent"
        });
        assert_eq!(
            Some(ElValue::TerminologyCode("[local::urgent]".to_owned())),
            read_as(&context, "priority", &phrase).expect("a CODE_PHRASE reads")
        );
        let foundation = json!({
            "_type": "Terminology_code",
            "terminology_id": "local",
            "code_string": "urgent"
        });
        assert!(matches!(
            read_as(&context, "priority", &foundation),
            Err(ValueError::Json { .. })
        ));
        let unwrapped_id = json!({
            "_type": "CODE_PHRASE",
            "terminology_id": "local",
            "code_string": "urgent"
        });
        assert!(matches!(
            read_as(&context, "priority", &unwrapped_id),
            Err(ValueError::Json { .. })
        ));
    }
}
