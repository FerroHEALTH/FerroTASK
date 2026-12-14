// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Equality and order over two present values (CDS 3.0.0 draft master04,
//! "Quantities" and "Text"; master05, "Partial dates and times").

use std::cmp::Ordering;

use ferrotask_engine::quantity;
use openehr_lang::v1_1::el::value::ElValue;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;

use crate::evaluate::expr::Run;
use crate::evaluate::number::{self, Number};
use crate::evaluate::terminology::{Code, code};
use crate::evaluate::time::{self, Point, Truth};
use crate::evaluate::value::{rm_class, rm_json, rm_object, rm_text};

/// The outcome of a comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Compared {
    /// A truth, unknown inside a partial value's uncertainty.
    Truth(Truth),
    /// Two quantities whose units do not convert: unknown, with
    /// `unit_not_convertible`.
    NotConvertible,
    /// A coded value in a terminology no code system reference matches:
    /// unknown, with `terminology_unmatched`.
    Unmatched(String),
}

/// Applies the relational operator `function` (EL's function name) to two
/// present values.
pub(crate) fn relation(run: &Run<'_>, function: &str, a: &ElValue, b: &ElValue) -> Compared {
    let clock = run.clock();
    if let (Some((pa, _)), Some((pb, _))) = (Point::of(a), Point::of(b)) {
        return Compared::Truth(time::relate(function, pa, pb, clock));
    }
    let is_quantity = |v: &ElValue| rm_class(v) == Some("DV_QUANTITY");
    if is_quantity(a) && is_quantity(b) {
        let (Some(qa), Some(qb)) = (dv_quantity(a), dv_quantity(b)) else {
            return Compared::NotConvertible;
        };
        return match quantity::compare(&qa, &qb) {
            Some(order) => Compared::Truth(by_order(function, order)),
            None => Compared::NotConvertible,
        };
    }
    if let (Some(na), Some(nb)) = (Number::of(a), Number::of(b)) {
        return Compared::Truth(
            number::compare(na, nb).and_then(|order| by_order(function, order)),
        );
    }
    if matches!(function, "equal" | "not_equal") {
        let equal = equality(run, a, b);
        return match equal {
            Compared::Truth(truth) if function == "not_equal" => Compared::Truth(truth.map(|t| !t)),
            other => other,
        };
    }
    let order = match (a, b) {
        (ElValue::String(a), ElValue::String(b)) => Some(a.cmp(b)),
        (ElValue::Character(a), ElValue::Character(b)) => Some(a.cmp(b)),
        (ElValue::Duration(_), ElValue::Duration(_)) => exact_order(a, b),
        _ => ordinal(a).zip(ordinal(b)).map(|(a, b)| a.cmp(&b)),
    };
    Compared::Truth(order.and_then(|order| by_order(function, order)))
}

/// The truth of `function` for an ordering.
fn by_order(function: &str, order: Ordering) -> Truth {
    Some(match function {
        "equal" => order.is_eq(),
        "not_equal" => order.is_ne(),
        "less_than" => order.is_lt(),
        "less_than_or_equal" => order.is_le(),
        "greater_than" => order.is_gt(),
        "greater_than_or_equal" => order.is_ge(),
        _ => return None,
    })
}

/// Two durations ordered by their elapsed time, when neither has a
/// calendar component (master05, "Durations": no calendar component
/// converts into elapsed time).
fn exact_order(a: &ElValue, b: &ElValue) -> Option<Ordering> {
    let (a, b) = (time::duration(a)?, time::duration(b)?);
    let exact = |d: &ferrotask_engine::temporal::Duration| {
        (d.months() == 0 && d.days() == 0).then(|| {
            if d.is_negative() {
                -d.exact()
            } else {
                d.exact()
            }
        })
    };
    Some(exact(&a)?.cmp(&exact(&b)?))
}

/// The `value` of a `DV_ORDINAL` or `DV_SCALE`, by which it is ordered.
fn ordinal(value: &ElValue) -> Option<i64> {
    match rm_class(value)? {
        "DV_ORDINAL" | "DV_SCALE" => rm_json(value)?.get("value")?.as_i64(),
        _ => None,
    }
}

/// Equality (master04, "Text" and "Absent and unknown values").
fn equality(run: &Run<'_>, a: &ElValue, b: &ElValue) -> Compared {
    let coded = |v: &ElValue| {
        matches!(v, ElValue::TerminologyCode(_))
            || matches!(
                rm_class(v),
                Some("DV_CODED_TEXT" | "CODE_PHRASE" | "Terminology_code")
            )
    };
    if coded(a) && coded(b) {
        return codes_equal(run, a, b);
    }
    match (rm_class(a), rm_class(b)) {
        (Some("DV_TEXT"), Some("DV_TEXT")) => {
            return Compared::Truth(Some(rm_text(a, "value") == rm_text(b, "value")));
        }
        (Some(_), Some(_)) => return Compared::Truth(Some(rm_json(a) == rm_json(b))),
        _ => {}
    }
    match (a, b) {
        (ElValue::List(x), ElValue::List(y)) | (ElValue::Set(x), ElValue::Set(y)) => {
            if x.len() != y.len() {
                return Compared::Truth(Some(false));
            }
            let mut all = Some(true);
            for (x, y) in x.iter().zip(y) {
                match relation(run, "equal", x, y) {
                    Compared::Truth(truth) => {
                        all = crate::evaluate::expr::Logic::And.apply(all, truth);
                    }
                    other => return other,
                }
            }
            Compared::Truth(all)
        }
        (ElValue::Duration(_), ElValue::Duration(_)) => {
            Compared::Truth(Some(time::duration(a) == time::duration(b)))
        }
        _ => Compared::Truth(Some(a == b)),
    }
}

/// `=` on codes: the system and code exactly, with no terminology call
/// (master04, "Text"); a `DV_CODED_TEXT` against another by its
/// `defining_code`.
fn codes_equal(run: &Run<'_>, a: &ElValue, b: &ElValue) -> Compared {
    if let (Some(x), Some(y)) = (
        crate::evaluate::value::code_phrase(a),
        crate::evaluate::value::code_phrase(b),
    ) {
        return Compared::Truth(Some(x == y));
    }
    let module = run.module.module();
    let read = |v: &ElValue| match code(module, v) {
        Some(Code::Coded(coding)) => Ok(Some((coding.system, coding.code))),
        Some(Code::Unmatched(id)) => Err(id),
        Some(Code::Uncoded) | None => Ok(None),
    };
    match (read(a), read(b)) {
        (Err(id), _) | (_, Err(id)) => Compared::Unmatched(id),
        (Ok(Some(x)), Ok(Some(y))) => Compared::Truth(Some(x == y)),
        _ => Compared::Truth(None),
    }
}

/// Reads a `DV_QUANTITY` value onto `openehr-rm`'s model.
pub(crate) fn dv_quantity(value: &ElValue) -> Option<DvQuantity> {
    // NOTE: a value that is no DV_QUANTITY has no quantity to read, which the caller answers as absent.
    <DvQuantity as serde::Deserialize>::deserialize(rm_json(value)?).ok()
}

/// Why a quantity operation has no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantityFault {
    /// The units do not convert.
    NotConvertible,
    /// The magnitude overflows or is not a number.
    Undefined,
}

/// `+` and `-` of two quantities in the first one's unit, and `*` and `/`
/// of a quantity by a number (master04, "Quantities").
pub(crate) fn quantity_arithmetic(
    function: &str,
    a: &ElValue,
    b: &ElValue,
) -> Result<ElValue, QuantityFault> {
    let (quantity, scale, left) = match (dv_quantity(a), dv_quantity(b)) {
        (Some(qa), Some(qb)) => {
            let converted =
                quantity::convert(&qb, &qa.units).ok_or(QuantityFault::NotConvertible)?;
            let magnitude = number::arithmetic(
                function,
                Number::Real(qa.magnitude),
                Number::Real(converted),
            )
            .map_err(|_unread| QuantityFault::Undefined)?;
            return with_magnitude(a, magnitude.real());
        }
        (Some(qa), None) => (qa, Number::of(b), true),
        (None, Some(qb)) => (qb, Number::of(a), false),
        (None, None) => return Err(QuantityFault::Undefined),
    };
    let scale = scale.ok_or(QuantityFault::Undefined)?;
    let magnitude = match (function, left) {
        ("multiply", _) | ("divide", true) => {
            number::arithmetic(function, Number::Real(quantity.magnitude), scale)
        }
        _ => return Err(QuantityFault::Undefined),
    }
    .map_err(|_unread| QuantityFault::Undefined)?;
    with_magnitude(if left { a } else { b }, magnitude.real())
}

/// The quantity `value` with its magnitude replaced.
pub(crate) fn with_magnitude(value: &ElValue, magnitude: f64) -> Result<ElValue, QuantityFault> {
    let mut json = rm_json(value).ok_or(QuantityFault::Undefined)?.clone();
    let slot = json.get_mut("magnitude").ok_or(QuantityFault::Undefined)?;
    *slot = serde_json::Number::from_f64(magnitude)
        .ok_or(QuantityFault::Undefined)?
        .into();
    rm_object(&json).ok_or(QuantityFault::Undefined)
}
