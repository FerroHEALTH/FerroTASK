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

use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::eval::evaluate;
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::{
    ElEvalError, ElEvalErrorKind, ElIntervalValue, ElValue, ValueEnv, ValueScope,
};
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;

use crate::condition::context::{ContextError, Declared, PlanContext, VariableName};
use crate::condition::rm;

/// The values of a plan's context variables for one evaluation.
#[derive(Debug, Clone)]
pub struct ContextValues<'c> {
    context: &'c PlanContext,
    values: BTreeMap<VariableName, ElValue>,
    /// The `Terminology_code`s each variable was read from, kept whole so a
    /// code written back keeps the `uri` it was read with.
    codes: BTreeMap<VariableName, Vec<TerminologyCode>>,
}

impl<'c> ContextValues<'c> {
    /// Returns an environment over `context` in which every variable is
    /// absent.
    #[must_use]
    pub fn new(context: &'c PlanContext) -> Self {
        Self {
            context,
            values: BTreeMap::new(),
            codes: BTreeMap::new(),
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
        self.codes.remove(&key);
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
        let mut codes = Vec::new();
        let read = json_value(ty, value, &mut codes).ok_or_else(|| ValueError::Json {
            name: name.to_owned(),
            declared: ty.clone(),
        })?;
        self.set(name, read)?;
        if !codes.is_empty() {
            self.codes.insert(key, codes);
        }
        Ok(())
    }

    /// Returns the `uri` of the `Terminology_code` this environment read
    /// that names `code`, with the same `terminology_id`,
    /// `terminology_version` and `code_string`; `None` when no code read
    /// names it with a `uri`, or the codes read name it with different ones.
    #[must_use]
    pub fn uri(&self, code: &TerminologyCode) -> Option<&str> {
        // NOTE: CDS 3.0.0 draft master12, Terminology codes: an engine writes `uri` only on a value that it read with one.
        let mut uris = self
            .codes
            .values()
            .flatten()
            .filter(|read| {
                read.terminology_id == code.terminology_id
                    && read.terminology_version == code.terminology_version
                    && read.code_string == code.code_string
            })
            .filter_map(|read| read.uri.as_deref());
        let uri = uris.next()?;
        uris.all(|other| other == uri).then_some(uri)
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
            // NOTE: PROC 2.0.0 draft, "Plan data context": an expression reads a variable by its name.
            (ValueScope::Context, None) => self.variable(name, at),
            _ => Err(unresolved(name, at)),
        }
    }

    fn bound_variable(&self, name: &str, at: usize) -> Result<Option<ElValue>, ElEvalError> {
        // NOTE: PROC 2.0.0 draft, "Plan data context": a variable is read by its name alone, so `$name` names nothing.
        Err(unresolved(&format!("${name}"), at))
    }
}

impl ContextValues<'_> {
    /// The value of the context variable `name`.
    fn variable(&self, name: &str, at: usize) -> Result<Option<ElValue>, ElEvalError> {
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
/// canonical JSON, a temporal value from its `Iso8601_*` object, another
/// primitive from its JSON form, and a list or set item
/// by item; `None` when it does not read as `ty`. Each `Terminology_code` it
/// reads is pushed to `codes` whole.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON, read here by the declared type"
)]
fn json_value(
    ty: &ElType,
    value: &serde_json::Value,
    codes: &mut Vec<TerminologyCode>,
) -> Option<ElValue> {
    let mut items = |item: &ElType| {
        value
            .as_array()?
            .iter()
            .map(|member| json_value(item, member, codes))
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
        ElType::Date => ElValue::Date(iso8601(ty, value)?),
        ElType::DateTime => ElValue::DateTime(iso8601(ty, value)?),
        ElType::Time => ElValue::Time(iso8601(ty, value)?),
        ElType::Duration => ElValue::Duration(iso8601(ty, value)?),
        ElType::TerminologyCode => ElValue::TerminologyCode(term_code(value, codes)?),
        ElType::List(item) => ElValue::List(items(item)?),
        ElType::Set(item) => ElValue::Set(items(item)?),
        _ => return None,
    })
}

/// Returns the EL text `[terminology::code]`, or
/// `[terminology(version)::code]`, of a `Terminology_code` in its one form;
/// `None` for any other JSON, a `CODE_PHRASE` included. The code read is
/// pushed to `codes`.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON, read here by the declared type"
)]
fn term_code(value: &serde_json::Value, codes: &mut Vec<TerminologyCode>) -> Option<String> {
    // NOTE: PROC Serialisation and CDS master12, Terminology codes: only the BASE class form reads, and a failed read is the refusal.
    let code = ferrotask_tp::terminology_code::read(value).ok()?;
    let (terminology, code_string) = (&code.terminology_id, &code.code_string);
    let text = match &code.terminology_version {
        Some(version) => format!("[{terminology}({version})::{code_string}]"),
        None => format!("[{terminology}::{code_string}]"),
    };
    codes.push(code);
    Some(text)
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

/// Returns the BASE class that holds a value of the EL temporal type `ty`,
/// or `None` for any other type.
fn iso8601_class(ty: &ElType) -> Option<&'static str> {
    // NOTE: CDS 3.0.0 draft, master04 "Types": the EL names Date, Date_time, Time and Duration denote the BASE `Iso8601_*` types.
    match ty {
        ElType::Date => Some("Iso8601_date"),
        ElType::DateTime => Some("Iso8601_date_time"),
        ElType::Time => Some("Iso8601_time"),
        ElType::Duration => Some("Iso8601_duration"),
        _ => None,
    }
}

/// Returns the ISO 8601 text of a value of the temporal type `ty` written
/// as its typed object, or `None` for any other JSON, a plain string
/// included.
#[expect(
    clippy::disallowed_types,
    reason = "a CONTEXT_VALUE holds its value as JSON, read here by the declared type"
)]
fn iso8601(ty: &ElType, value: &serde_json::Value) -> Option<String> {
    // NOTE: PROC 2.0.0 draft "Serialisation" and CDS master12 "JSON form": an `Iso8601_*` value is an object of `_type` and `value` only.
    let class = iso8601_class(ty)?;
    let object = value.as_object()?;
    let text = object.get("value")?.as_str()?;
    (object.len() == 2 && object.get("_type")?.as_str()? == class).then(|| text.to_owned())
}

/// Returns the BASE class and the ISO 8601 text of a temporal `value`, the
/// members of the object it is written as, or `None` for any other value.
pub(crate) fn iso8601_written(value: &ElValue) -> Option<(&'static str, &str)> {
    let class = iso8601_class(&value_type(value))?;
    match value {
        ElValue::Date(text)
        | ElValue::Time(text)
        | ElValue::DateTime(text)
        | ElValue::Duration(text) => Some((class, text)),
        _ => None,
    }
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
    #![expect(
        clippy::disallowed_types,
        reason = "the tests write each context value as the JSON set_json reads"
    )]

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
        builder.build().expect("one variable builds")
    }

    #[expect(
        clippy::disallowed_types,
        reason = "a CONTEXT_VALUE holds its value as JSON, the seam set_json reads"
    )]
    fn read(
        context: &PlanContext,
        value: &serde_json::Value,
    ) -> Result<Option<ElValue>, ValueError> {
        let mut values = ContextValues::new(context);
        values.set_json("lactate", value)?;
        let name = VariableName::new("lactate").expect("an identifier");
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

    fn read_priority(value: &serde_json::Value) -> Result<Option<ElValue>, ValueError> {
        let mut builder = PlanContext::builder();
        let declared = builder.variable("priority", ElType::TerminologyCode, Origin::Patient);
        declared.expect("the variable is declared");
        let context = builder.build().expect("one variable builds");
        let mut values = ContextValues::new(&context);
        values.set_json("priority", value)?;
        let key = VariableName::new("priority").expect("an identifier");
        Ok(values.values.get(&key).cloned())
    }

    // NOTE: PROC 2.0.0 draft, Serialisation, and CDS 3.0.0 draft master12, Terminology codes.
    #[test]
    fn a_terminology_code_reads_only_in_the_base_class_form() {
        assert_eq!(
            Some(ElValue::TerminologyCode("[openehr(1.0)::stat]".to_owned())),
            read_priority(&json!({
                "_type": "Terminology_code",
                "terminology_id": "openehr",
                "terminology_version": "1.0",
                "code_string": "stat"
            }))
            .expect("the class form reads")
        );
    }

    #[test]
    fn a_code_phrase_where_a_terminology_code_is_declared_is_refused() {
        let phrase = json!({
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
            "code_string": "stat"
        });
        assert!(matches!(
            read_priority(&phrase),
            Err(ValueError::Json { .. })
        ));
    }

    /// A context with two `Terminology_code` variables, `first` and `second`,
    /// set to `stat` with the given `uri`s.
    fn uri_of_stat(first: Option<&str>, second: Option<&str>) -> Option<String> {
        let mut builder = PlanContext::builder();
        for name in ["first", "second"] {
            let declared = builder.variable(name, ElType::TerminologyCode, Origin::Patient);
            declared.expect("the variable is declared");
        }
        let context = builder.build().expect("two variables build");
        let mut values = ContextValues::new(&context);
        for (name, uri) in [("first", first), ("second", second)] {
            let mut code = json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "stat"});
            if let Some(uri) = uri {
                code["uri"] = json!(uri);
            }
            values.set_json(name, &code).expect("the code reads");
        }
        let stat = ferrotask_tp::terminology_code::read(
            &json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "stat"}),
        )
        .expect("a code");
        values.uri(&stat).map(str::to_owned)
    }

    // NOTE: CDS 3.0.0 draft master12, Terminology codes: an engine writes `uri` only on a value that it read with one.
    #[test]
    fn a_code_read_with_a_uri_gives_it_back_and_one_read_without_gives_none() {
        let uri = "https://terminology.example.org/openehr/stat";
        assert_eq!(Some(uri.to_owned()), uri_of_stat(Some(uri), None));
        assert_eq!(Some(uri.to_owned()), uri_of_stat(Some(uri), Some(uri)));
        assert_eq!(None, uri_of_stat(None, None));
    }

    #[test]
    fn codes_read_with_different_uris_give_none() {
        assert_eq!(
            None,
            uri_of_stat(
                Some("https://terminology.example.org/a/stat"),
                Some("https://terminology.example.org/b/stat")
            )
        );
    }

    #[test]
    fn a_variable_set_again_forgets_the_uri_it_was_read_with() {
        let mut builder = PlanContext::builder();
        let declared = builder.variable("priority", ElType::TerminologyCode, Origin::Patient);
        declared.expect("the variable is declared");
        let context = builder.build().expect("one variable builds");
        let mut values = ContextValues::new(&context);
        let code = json!({"_type": "Terminology_code", "terminology_id": "openehr",
            "code_string": "stat", "uri": "https://terminology.example.org/openehr/stat"});
        values.set_json("priority", &code).expect("the code reads");
        let stat = ElValue::TerminologyCode("[openehr::stat]".to_owned());
        values.set("priority", stat).expect("the value is set");
        let read = ferrotask_tp::terminology_code::read(&code).expect("a code");
        assert_eq!(None, values.uri(&read));
    }

    #[test]
    fn a_terminology_code_with_a_broken_uri_is_refused() {
        let code = json!({
            "_type": "Terminology_code",
            "terminology_id": "openehr",
            "code_string": "stat",
            "uri": "openehr|stat"
        });
        assert!(matches!(read_priority(&code), Err(ValueError::Json { .. })));
    }

    /// A context with one variable of each temporal type, named for it.
    fn temporal() -> PlanContext {
        let mut builder = PlanContext::builder();
        for (name, ty) in [
            ("on_day", ElType::Date),
            ("at_instant", ElType::DateTime),
            ("at_time", ElType::Time),
            ("lasting", ElType::Duration),
        ] {
            assert!(builder.variable(name, ty, Origin::Workflow).is_ok());
        }
        builder.build().expect("four variables build")
    }

    fn read_temporal(name: &str, value: &serde_json::Value) -> Result<Option<ElValue>, ValueError> {
        let context = temporal();
        let mut values = ContextValues::new(&context);
        values.set_json(name, value)?;
        let key = VariableName::new(name).expect("an identifier");
        Ok(values.values.get(&key).cloned())
    }

    #[test]
    fn each_temporal_value_reads_from_its_typed_object() {
        let cases = [
            (
                "on_day",
                "Iso8601_date",
                "2031-02-03",
                ElValue::Date("2031-02-03".to_owned()),
            ),
            (
                "at_instant",
                "Iso8601_date_time",
                "2031-02-03T04:05:06Z",
                ElValue::DateTime("2031-02-03T04:05:06Z".to_owned()),
            ),
            (
                "at_time",
                "Iso8601_time",
                "04:05:06",
                ElValue::Time("04:05:06".to_owned()),
            ),
            (
                "lasting",
                "Iso8601_duration",
                "PT7M",
                ElValue::Duration("PT7M".to_owned()),
            ),
        ];
        for (name, class, text, expected) in cases {
            assert_eq!(
                Some(expected),
                read_temporal(name, &json!({"_type": class, "value": text}))
                    .expect("the typed object reads"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_date_as_a_plain_string_is_refused() {
        assert!(matches!(
            read_temporal("on_day", &json!("2031-02-03")),
            Err(ValueError::Json { .. })
        ));
    }

    #[test]
    fn a_date_time_as_a_plain_string_is_refused() {
        assert!(matches!(
            read_temporal("at_instant", &json!("2031-02-03T04:05:06Z")),
            Err(ValueError::Json { .. })
        ));
    }

    #[test]
    fn a_time_as_a_plain_string_is_refused() {
        assert!(matches!(
            read_temporal("at_time", &json!("04:05:06")),
            Err(ValueError::Json { .. })
        ));
    }

    #[test]
    fn a_duration_as_a_plain_string_is_refused() {
        assert!(matches!(
            read_temporal("lasting", &json!("PT7M")),
            Err(ValueError::Json { .. })
        ));
    }

    #[test]
    fn a_typed_object_naming_another_iso8601_class_is_refused() {
        assert!(matches!(
            read_temporal(
                "on_day",
                &json!({"_type": "Iso8601_date_time", "value": "2031-02-03"})
            ),
            Err(ValueError::Json { .. })
        ));
    }

    #[test]
    fn a_typed_object_with_a_member_the_class_does_not_define_is_refused() {
        assert!(matches!(
            read_temporal(
                "lasting",
                &json!({"_type": "Iso8601_duration", "value": "PT7M", "unit": "minutes"})
            ),
            Err(ValueError::Json { .. })
        ));
    }

    #[test]
    fn a_typed_object_with_no_type_is_refused() {
        assert!(matches!(
            read_temporal("at_time", &json!({"value": "04:05:06"})),
            Err(ValueError::Json { .. })
        ));
    }
}
