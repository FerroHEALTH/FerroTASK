// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The RM `DATA_VALUE` types a context value may have, typed and read
//! through `openehr-rm`'s model of RM 1.1.0.
//!
//! An RM value is an [`ElObject`] holding its canonical JSON; a feature of it
//! is the RM attribute of that name, typed by `openehr-rm`'s attribute table
//! and read from the JSON member (`docs/architecture.md` section 5.1). Our
//! own design.

use std::sync::Arc;

use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::{ElEvalError, ElEvalErrorKind, ElObject, ElValue};
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::model::{self, Container};
use openehr_rm::v1_1::typing::{RmType, attribute_type};
use serde::Deserialize;
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
use serde_json::Value as Json;

use crate::condition::values::ValueError;

/// Returns the EL type of the attribute `name` of the RM class `model`.
pub(super) fn feature_type(model: &str, name: &str) -> Option<ElType> {
    // NOTE: docs/architecture.md section 5.1: a class without the attribute
    // has no such feature, which the type checker reports as unresolved.
    let found = attribute_type(&RmType::simple(model), name).ok()?;
    Some(contained(found.container(), el_type(&found.item)))
}

/// Returns whether the RM class `sub` conforms to the RM class `sup`.
pub(super) fn conforms(sub: &str, sup: &str) -> bool {
    model::is_a(sub, sup)
}

/// Returns the EL value of an RM data value, an object of its RM class.
///
/// # Errors
///
/// [`ValueError::DataValueJson`] or [`ValueError::DataValueType`] when the
/// value has no canonical JSON naming its class.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(super) fn object(value: &DataValue) -> Result<ElValue, ValueError> {
    let json = serde_json::to_value(value).map_err(ValueError::DataValueJson)?;
    let class = json
        .get("_type")
        .and_then(Json::as_str)
        .ok_or(ValueError::DataValueType)?
        .to_owned();
    Ok(ElValue::Object(ElObject::new(class, Arc::new(json))))
}

/// Returns the EL value of a model object's canonical JSON, an object of
/// the class its `_type` names; `None` when it names none.
#[expect(
    clippy::disallowed_types,
    reason = "a model object is held as its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(super) fn object_json(json: &Json) -> Option<ElValue> {
    let class = json.get("_type").and_then(Json::as_str)?.to_owned();
    Some(ElValue::Object(ElObject::new(
        class,
        Arc::new(json.clone()),
    )))
}

/// Returns the attribute `name` of the RM object `object`, or `None` when
/// the value does not carry it.
///
/// # Errors
///
/// An [`ElEvalError`] when the object holds no RM value, its class has no
/// such attribute, or the member does not read as the attribute's type.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(super) fn read(
    object: &ElObject,
    name: &str,
    at: usize,
) -> Result<Option<ElValue>, ElEvalError> {
    let json = object
        .downcast::<Json>()
        .ok_or_else(|| failure(at, "the object holds no RM value"))?;
    let Ok(found) = attribute_type(&RmType::simple(object.type_name()), name) else {
        return Err(ElEvalError {
            at,
            kind: ElEvalErrorKind::Unresolved {
                name: name.to_owned(),
            },
        });
    };
    let Some(member) = json.get(name) else {
        return Ok(None);
    };
    let read = match found.container() {
        Container::None => single(member, &found.item, at)?,
        Container::List => ElValue::List(items(member, &found.item, at)?),
        Container::Set => ElValue::Set(items(member, &found.item, at)?),
        Container::Hash => {
            let entries = member
                .as_object()
                .ok_or_else(|| failure(at, "an RM hash is no JSON object"))?;
            let mut map = Vec::with_capacity(entries.len());
            for (key, value) in entries {
                map.push((
                    ElValue::String(key.clone()),
                    single(value, &found.item, at)?,
                ));
            }
            ElValue::Map(map)
        }
    };
    Ok(Some(read))
}

/// The items of an RM list or set.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn items(member: &Json, item: &RmType, at: usize) -> Result<Vec<ElValue>, ElEvalError> {
    member
        .as_array()
        .ok_or_else(|| failure(at, "an RM list is no JSON array"))?
        .iter()
        .map(|value| single(value, item, at))
        .collect()
}

/// One RM value of the type `item`.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
fn single(json: &Json, item: &RmType, at: usize) -> Result<ElValue, ElEvalError> {
    let mismatch = || failure(at, "an RM member does not read as its declared type");
    let text = || json.as_str().map(str::to_owned).ok_or_else(mismatch);
    Ok(match el_type(item) {
        ElType::Boolean => ElValue::Boolean(json.as_bool().ok_or_else(mismatch)?),
        ElType::Integer => ElValue::Integer(
            json.as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(mismatch)?,
        ),
        ElType::Integer64 => ElValue::Integer64(json.as_i64().ok_or_else(mismatch)?),
        ElType::Real => ElValue::Real(
            f32::deserialize(json)
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(mismatch)?,
        ),
        ElType::Double => ElValue::Double(json.as_f64().ok_or_else(mismatch)?),
        ElType::String => ElValue::String(text()?),
        ElType::Date => ElValue::Date(text()?),
        ElType::DateTime => ElValue::DateTime(text()?),
        ElType::Time => ElValue::Time(text()?),
        ElType::Duration => ElValue::Duration(text()?),
        _ => {
            let class = json
                .get("_type")
                .and_then(Json::as_str)
                .unwrap_or_else(|| item.name());
            if !json.is_object() {
                return Err(mismatch());
            }
            ElValue::Object(ElObject::new(class, Arc::new(json.clone())))
        }
    })
}

/// The EL type of one RM value of the type `item`: a BASE foundation type
/// EL knows, or the RM class as a model type.
fn el_type(item: &RmType) -> ElType {
    match item.name() {
        "Boolean" => ElType::Boolean,
        "Integer" => ElType::Integer,
        "Integer64" => ElType::Integer64,
        "Real" => ElType::Real,
        "Double" => ElType::Double,
        "String" => ElType::String,
        "Iso8601_date" => ElType::Date,
        "Iso8601_date_time" => ElType::DateTime,
        "Iso8601_time" => ElType::Time,
        "Iso8601_duration" => ElType::Duration,
        other => ElType::Model(other.to_owned()),
    }
}

/// The EL type of an attribute of `container` shape over items of `item`.
fn contained(container: Container, item: ElType) -> ElType {
    match container {
        Container::None => item,
        Container::List => ElType::List(Box::new(item)),
        Container::Set => ElType::Set(Box::new(item)),
        Container::Hash => ElType::Map(Box::new(ElType::String), Box::new(item)),
    }
}

/// An evaluation failure of this environment.
fn failure(at: usize, message: &str) -> ElEvalError {
    ElEvalError {
        at,
        kind: ElEvalErrorKind::Environment {
            message: message.to_owned(),
        },
    }
}
