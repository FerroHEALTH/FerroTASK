// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The values an evaluation produces, each present, absent or unknown
//! (CDS 3.0.0 draft, master04, "Absent and unknown values"), the RM values
//! read by attribute from their canonical JSON, the records of data
//! requirement rows, and the written form of an output value.

use std::collections::BTreeMap;
use std::sync::Arc;

use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::{ElObject, ElValue};

use crate::check::items;
use crate::evaluate::terminology::{Code, code};
use openehr_rm::v1_2::model::Container;
use openehr_rm::v1_2::typing::{RmType, attribute_type};
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
use serde_json::Value;

/// The BASE foundation type a terminology code value is written as
/// (master12, "Foundation types").
pub(crate) const TERMINOLOGY_CODE: &str = "Terminology_code";

/// The model type name of a row or table record, which no RM class name can
/// be.
pub(crate) const RECORD: &str = "#record";

/// A value in one of the three states of master04.
#[derive(Clone, PartialEq)]
pub(crate) enum State {
    /// A value of the expression's type.
    Present(ElValue),
    /// Known to be missing.
    Absent,
    /// Not determinable.
    Unknown,
}

impl State {
    /// Returns the value of a present state.
    pub(crate) fn present(&self) -> Option<&ElValue> {
        match self {
            Self::Present(value) => Some(value),
            Self::Absent | Self::Unknown => None,
        }
    }

    /// Returns a present `Boolean`.
    pub(crate) fn boolean(value: bool) -> Self {
        Self::Present(ElValue::Boolean(value))
    }

    /// Returns the state of `value`, absent when it is `None`.
    pub(crate) fn or_absent(value: Option<ElValue>) -> Self {
        value.map_or(Self::Absent, Self::Present)
    }

    /// Returns the state of `value`, unknown when it is `None`.
    pub(crate) fn or_unknown(value: Option<ElValue>) -> Self {
        value.map_or(Self::Unknown, Self::Present)
    }
}

/// A record of named fields, each in its own state: a data requirement row
/// or a decision table's outputs.
#[derive(Clone, Default)]
pub(crate) struct Record {
    fields: BTreeMap<String, State>,
    flavours: BTreeMap<String, ElValue>,
}

impl Record {
    /// Returns a row's record of `fields`, with the `null_flavour` of each
    /// absent element that records one.
    pub(crate) fn with_flavours(
        fields: BTreeMap<String, State>,
        flavours: BTreeMap<String, ElValue>,
    ) -> Self {
        Self { fields, flavours }
    }

    /// Returns the `null_flavour` the absent field `name` records.
    pub(crate) fn null_flavour(&self, name: &str) -> Option<ElValue> {
        self.flavours.get(name).cloned()
    }

    /// Returns the record as an EL value.
    pub(crate) fn into_value(self) -> ElValue {
        ElValue::Object(ElObject::new(RECORD, Arc::new(self)))
    }

    /// Returns the state of the field `name`, absent when the record has no
    /// such field.
    pub(crate) fn field(&self, name: &str) -> State {
        self.fields.get(name).cloned().unwrap_or(State::Absent)
    }
}

/// An RM value: its canonical JSON.
#[derive(Clone)]
pub(crate) struct Rm(
    #[expect(
        clippy::disallowed_types,
        reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
    )]
    pub(crate) Value,
);

/// Returns the EL value of an RM value's canonical JSON, an object of the
/// class its `_type` names, or `None` when it names none.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(crate) fn rm_object(json: &Value) -> Option<ElValue> {
    let class = json.get("_type")?.as_str()?.to_owned();
    Some(ElValue::Object(ElObject::new(
        class,
        Arc::new(Rm(json.clone())),
    )))
}

/// Returns the canonical JSON of an RM object value.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(crate) fn rm_json(value: &ElValue) -> Option<&Value> {
    match value {
        ElValue::Object(object) => object.downcast::<Rm>().map(|rm| &rm.0),
        _ => None,
    }
}

/// Reads the feature `name` of an object: a record's field, or an RM
/// value's attribute by `openehr-rm`'s table of RM 1.2. `None` when the
/// object has no such feature, which the type check at load rules out.
pub(crate) fn feature(object: &ElObject, name: &str) -> Option<State> {
    if let Some(record) = object.downcast::<Record>() {
        return Some(record.field(name));
    }
    let json = &object.downcast::<Rm>()?.0;
    let found = attribute_type(&RmType::simple(object.type_name()), name).ok()?;
    let Some(member) = json.get(name) else {
        return Some(State::Absent);
    };
    let item = found.item.name().to_owned();
    let read = match found.attribute.container {
        Container::None => single(member, &item),
        Container::List => member
            .as_array()
            .and_then(|items| items.iter().map(|v| single(v, &item)).collect())
            .map(ElValue::List),
        Container::Set => member
            .as_array()
            .and_then(|items| items.iter().map(|v| single(v, &item)).collect())
            .map(ElValue::Set),
        Container::Hash => member.as_object().and_then(|entries| {
            entries
                .iter()
                .map(|(key, value)| Some((ElValue::String(key.clone()), single(value, &item)?)))
                .collect::<Option<Vec<_>>>()
                .map(ElValue::Map)
        }),
    };
    // NOTE: CDS master04 rule 1: a member that does not read as its declared
    // type gives no value the expression could rely on, so it is unknown.
    Some(State::or_unknown(read))
}

/// One RM value of the type `item`.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn single(json: &Value, item: &str) -> Option<ElValue> {
    let text = || json.as_str().map(str::to_owned);
    Some(match item {
        "Boolean" => ElValue::Boolean(json.as_bool()?),
        "Integer" => ElValue::Integer(i32::try_from(json.as_i64()?).ok()?),
        "Integer64" => ElValue::Integer64(json.as_i64()?),
        "Real" | "Double" => ElValue::Double(json.as_f64()?),
        "String" => ElValue::String(text()?),
        "Iso8601_date" => ElValue::Date(text()?),
        "Iso8601_date_time" => ElValue::DateTime(text()?),
        "Iso8601_time" => ElValue::Time(text()?),
        "Iso8601_duration" => ElValue::Duration(text()?),
        _ => {
            if !json.is_object() {
                return None;
            }
            let class = json.get("_type").and_then(Value::as_str).unwrap_or(item);
            ElValue::Object(ElObject::new(class, Arc::new(Rm(json.clone()))))
        }
    })
}

/// Returns the string member `name` of an RM object's JSON.
pub(crate) fn rm_text<'v>(value: &'v ElValue, name: &str) -> Option<&'v str> {
    rm_json(value)?.get(name)?.as_str()
}

/// Returns the model type name of an object value.
pub(crate) fn rm_class(value: &ElValue) -> Option<&str> {
    match value {
        ElValue::Object(object) => Some(object.type_name()),
        _ => None,
    }
}

/// Returns the terminology name and code string of a `Terminology_code`,
/// of an RM `CODE_PHRASE`, or of a `DV_CODED_TEXT`'s `defining_code`: the
/// name of a `TERMINOLOGY_ID` is its `value` up to any parenthesised
/// version (master04, "The type environment").
pub(crate) fn code_phrase(value: &ElValue) -> Option<(&str, &str)> {
    let json = rm_json(value)?;
    let phrase = match rm_class(value)? {
        TERMINOLOGY_CODE => {
            return Some((
                json.get("terminology_id")?.as_str()?,
                json.get("code_string")?.as_str()?,
            ));
        }
        "CODE_PHRASE" => json,
        _ => json.get("defining_code")?,
    };
    let identifier = phrase.get("terminology_id")?.get("value")?.as_str()?;
    // NOTE: BASE Base Types, TERMINOLOGY_ID.name(): the lexical form is `name(version)`, and CDS master07 matches a code by the name.
    let name = identifier
        .split_once('(')
        .map_or(identifier, |(name, _)| name);
    Some((name, phrase.get("code_string")?.as_str()?))
}

/// The foundation types written as an object with `_type` and `value`
/// (master12, "Foundation types"), by the EL value that holds each.
fn foundation(value: &ElValue) -> Option<(&'static str, &str)> {
    Some(match value {
        ElValue::Date(text) => ("Iso8601_date", text),
        ElValue::DateTime(text) => ("Iso8601_date_time", text),
        ElValue::Time(text) => ("Iso8601_time", text),
        ElValue::Duration(text) => ("Iso8601_duration", text),
        _ => return None,
    })
}

/// Returns the canonical JSON of a present value (master10,
/// `NAMED_VALUE.value` and `OUTPUT_VALUE.value`; master12, "JSON form"): a
/// JSON boolean, number or string for a primitive, an object with `_type`
/// for a foundation type, the `Terminology_code` a terminology code names, the
/// RM value's own JSON with its magnitude rounded to `precision`, and an
/// array for a list. `None` for a value with no canonical form.
#[expect(
    clippy::disallowed_types,
    reason = "a NAMED_VALUE or OUTPUT_VALUE holds its value as canonical JSON (master10), the seam of the generated model"
)]
pub(crate) fn canonical(
    module: &DecisionModule,
    value: &ElValue,
    precision: Option<u32>,
) -> Option<Value> {
    if let Some((class, text)) = foundation(value) {
        return Some(serde_json::json!({ "_type": class, "value": text }));
    }
    Some(match value {
        ElValue::Boolean(b) => Value::Bool(*b),
        ElValue::Integer(n) => Value::from(*n),
        ElValue::Integer64(n) => Value::from(*n),
        ElValue::Real(x) => number(f64::from(*x), precision)?,
        ElValue::Double(x) => number(*x, precision)?,
        ElValue::String(text) => Value::String(text.clone()),
        ElValue::Character(c) => Value::String(c.to_string()),
        ElValue::TerminologyCode(_) => {
            let Some(Code::Coded(coding)) = code(module, value) else {
                return None;
            };
            let system = items(&module.terminology.code_systems)
                .iter()
                .find(|system| system.name == coding.reference)?;
            // NOTE: CDS master07, Terminology references: `#name` names its terminology by the first `openehr_ids` value and the reference's version, with no `uri`.
            let mut code = serde_json::json!({
                "_type": TERMINOLOGY_CODE,
                "terminology_id": items(&system.openehr_ids).first()?,
                "code_string": coding.code,
            });
            if let Some(version) = &system.version {
                code.as_object_mut()?.insert(
                    "terminology_version".to_owned(),
                    Value::from(version.as_str()),
                );
            }
            code
        }
        ElValue::Object(_) => {
            let mut json = rm_json(value)?.clone();
            if let (Some(places), Some(magnitude)) =
                (precision, json.get("magnitude").and_then(Value::as_f64))
            {
                *json.get_mut("magnitude")? = number(magnitude, Some(places))?;
            }
            json
        }
        ElValue::List(values) => Value::Array(
            values
                .iter()
                .map(|value| canonical(module, value, precision))
                .collect::<Option<_>>()?,
        ),
        ElValue::Date(_) | ElValue::DateTime(_) | ElValue::Time(_) | ElValue::Duration(_) => {
            return None;
        }
        ElValue::Set(_)
        | ElValue::Array(_)
        | ElValue::Map(_)
        | ElValue::Interval(_)
        | ElValue::Tuple(_) => return None,
    })
}

/// `x` as a JSON number, rounded to `precision` places when one is given.
#[expect(
    clippy::disallowed_types,
    reason = "a NAMED_VALUE or OUTPUT_VALUE holds its value as canonical JSON (master10), the seam of the generated model"
)]
fn number(x: f64, precision: Option<u32>) -> Option<Value> {
    let x = match precision {
        Some(places) => crate::evaluate::number::round(x, places)?,
        None => x,
    };
    serde_json::Number::from_f64(x).map(Value::Number)
}

/// Reads `json`, a value in canonical JSON, as a value of the declared type
/// `ty` (master10, `NAMED_VALUE.value`): `None` when it is not one.
#[expect(
    clippy::disallowed_types,
    reason = "a NAMED_VALUE or OUTPUT_VALUE holds its value as canonical JSON (master10), the seam of the generated model"
)]
pub(crate) fn from_canonical(json: &Value, ty: &ElType) -> Option<ElValue> {
    let foundation = |class: &str| {
        (json.get("_type")?.as_str()? == class)
            .then(|| json.get("value")?.as_str().map(str::to_owned))
            .flatten()
    };
    Some(match ty {
        ElType::Boolean => ElValue::Boolean(json.as_bool()?),
        ElType::Integer => ElValue::Integer(i32::try_from(json.as_i64()?).ok()?),
        ElType::Integer64 => ElValue::Integer64(json.as_i64()?),
        ElType::Real | ElType::Double => ElValue::Double(json.as_f64()?),
        ElType::String => ElValue::String(json.as_str()?.to_owned()),
        ElType::Date => ElValue::Date(foundation("Iso8601_date")?),
        ElType::DateTime => ElValue::DateTime(foundation("Iso8601_date_time")?),
        ElType::Time => ElValue::Time(foundation("Iso8601_time")?),
        ElType::Duration => ElValue::Duration(foundation("Iso8601_duration")?),
        ElType::TerminologyCode => {
            // NOTE: CDS master12, Terminology codes: only the class form reads, so a CODE_PHRASE or a broken member is no value of the type.
            ferrotask_tp::terminology_code::read(json).ok()?;
            rm_object(json)?
        }
        ElType::Model(class) => {
            let value = rm_object(json)?;
            openehr_rm::v1_2::model::is_a(rm_class(&value)?, class).then_some(value)?
        }
        ElType::List(item) => ElValue::List(
            json.as_array()?
                .iter()
                .map(|value| from_canonical(value, item))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

/// Returns the text of a present value as an EL literal would write it, the
/// fallback of a card text's display form.
fn literal(value: &ElValue, precision: Option<u32>) -> Option<String> {
    Some(match value {
        ElValue::Boolean(true) => "True".to_owned(),
        ElValue::Boolean(false) => "False".to_owned(),
        ElValue::Integer(n) => n.to_string(),
        ElValue::Integer64(n) => n.to_string(),
        ElValue::Real(x) => decimal(f64::from(*x), precision)?,
        ElValue::Double(x) => decimal(*x, precision)?,
        ElValue::String(text) => format!("{text:?}"),
        ElValue::Character(c) => format!("'{c}'"),
        ElValue::Date(text)
        | ElValue::Time(text)
        | ElValue::DateTime(text)
        | ElValue::Duration(text)
        | ElValue::TerminologyCode(text) => text.clone(),
        ElValue::Object(_)
        | ElValue::List(_)
        | ElValue::Set(_)
        | ElValue::Array(_)
        | ElValue::Map(_)
        | ElValue::Interval(_)
        | ElValue::Tuple(_) => return None,
    })
}

/// Returns the display form of a present value in a card text (master07,
/// "Placeholders in card texts"): a number's decimal form, rounded to
/// `precision` places when given; a `DV_QUANTITY`'s magnitude, a space and
/// its UCUM unit; a `DV_CODED_TEXT`'s `value` text; a date or date-time in
/// its ISO 8601 extended form; any other data value by its `value` text or
/// its magnitude. `None` for a value with no display form.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(crate) fn display(value: &ElValue, precision: Option<u32>) -> Option<String> {
    match value {
        ElValue::String(text) => Some(text.clone()),
        ElValue::Character(c) => Some(c.to_string()),
        ElValue::Object(_) => {
            let json = rm_json(value)?;
            let magnitude = || {
                json.get("magnitude")
                    .and_then(Value::as_f64)
                    .and_then(|magnitude| decimal(magnitude, precision))
            };
            if rm_class(value)? == "DV_QUANTITY" {
                let units = json.get("units").and_then(Value::as_str)?;
                return Some(format!("{} {units}", magnitude()?));
            }
            json.get("value")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(magnitude)
        }
        _ => literal(value, precision),
    }
}

/// The decimal form of `x`, rounded to `precision` places when one is
/// given, else the shortest form that reads back to the same value
/// (master07, "Placeholders in card texts").
fn decimal(x: f64, precision: Option<u32>) -> Option<String> {
    let x = match precision {
        Some(places) => crate::evaluate::number::round(x, places)?,
        None => x,
    };
    let text = x.to_string();
    Some(match precision {
        Some(places) if places > 0 => {
            let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
            let width = usize::try_from(places).ok()?;
            format!("{whole}.{fraction:0<width$}")
        }
        _ => text,
    })
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the tests write each value as the canonical JSON a slot holds"
    )]

    use serde_json::json;

    use super::{code_phrase, from_canonical, rm_object};
    use openehr_lang::v1_1::el::types::ElType;

    #[test]
    fn a_versioned_terminology_id_is_matched_by_its_name() {
        let coded = rm_object(&json!({
            "_type": "DV_CODED_TEXT",
            "value": "Atrial fibrillation",
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "SNOMED-CT(20260101)"},
                "code_string": "49436004"
            }
        }))
        .unwrap();
        assert_eq!(Some(("SNOMED-CT", "49436004")), code_phrase(&coded));
    }

    #[test]
    fn a_terminology_code_value_reads_only_in_the_class_form() {
        let class = json!({
            "_type": "Terminology_code",
            "terminology_id": "administrative_gender",
            "code_string": "male"
        });
        assert!(from_canonical(&class, &ElType::TerminologyCode).is_some());
        let phrase = json!({
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "administrative_gender"},
            "code_string": "male"
        });
        assert!(from_canonical(&phrase, &ElType::TerminologyCode).is_none());
        let broken = json!({
            "_type": "Terminology_code",
            "terminology_id": "administrative_gender",
            "code_string": "male",
            "uri": "administrative_gender|male"
        });
        assert!(from_canonical(&broken, &ElType::TerminologyCode).is_none());
    }
}
