// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The values an evaluation computes with, and the operations on them
//! (`docs/architecture.md` sections 6.3 and 6.6).
//!
//! A value is absent when nothing was read and unknown when it cannot be
//! known (section 5.4); both carry the binding that made them so. Every
//! operator but `== null` and `!= null` gives unknown on either, and the
//! logical operators follow Kleene's three-valued logic.

use std::cmp::Ordering;
use std::fmt;

use openehr_rm::v1_1::data_types::basic::data_value::DataValue;
use openehr_rm::v1_1::data_types::basic::dv_boolean::DvBoolean;
use openehr_rm::v1_1::data_types::quantity::dv_count::DvCount;
use openehr_rm::v1_1::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_1::data_types::text::dv_coded_text::DvCodedText;
use openehr_rm::v1_1::data_types::text::dv_text::{DvText, DvTextData};
use rust_decimal::{Decimal, RoundingStrategy};

use crate::decision::Cause;
use crate::gdl2::evaluate::Failure;
use crate::gdl2::program::{Arithmetic, Constant, Function, Relation};
use crate::gdl2::types::{Attribute, RmType, Ty, holder};
use crate::quantity;
use crate::terminology::evaluate::Truth;

/// A value during evaluation. Its `Debug` rendering names no clinical value.
#[derive(Clone, PartialEq)]
pub(crate) enum Value {
    /// Nothing was read; the binding that read nothing.
    Absent(String),
    /// The value cannot be known, and why.
    Unknown(Cause),
    /// A Boolean.
    Boolean(bool),
    /// An Integer.
    Integer(i64),
    /// A Real.
    Real(f64),
    /// A String.
    String(String),
    /// A date and time, as its ISO 8601 text.
    DateTime(String),
    /// A date, as its ISO 8601 text.
    Date(String),
    /// A code phrase.
    Code(CodePhrase),
    /// A whole RM data value.
    Data(Box<DataValue>),
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent(binding) => write!(f, "Absent({binding})"),
            Self::Unknown(cause) => write!(f, "Unknown({cause:?})"),
            Self::Boolean(_) => f.write_str("Boolean"),
            Self::Integer(_) => f.write_str("Integer"),
            Self::Real(_) => f.write_str("Real"),
            Self::String(_) => f.write_str("String"),
            Self::DateTime(_) => f.write_str("DateTime"),
            Self::Date(_) => f.write_str("Date"),
            Self::Code(_) => f.write_str("Code"),
            Self::Data(_) => f.write_str("Data"),
        }
    }
}

impl Value {
    /// Returns whether the value is absent or unknown.
    pub(crate) fn is_missing(&self) -> bool {
        matches!(self, Self::Absent(_) | Self::Unknown(_))
    }

    /// Returns what made an absent or unknown value so: the binding that read
    /// nothing, or the cause an unknown value carries.
    pub(crate) fn cause(&self) -> Option<Cause> {
        match self {
            Self::Absent(binding) => Some(Cause::Binding {
                binding: binding.clone(),
            }),
            Self::Unknown(cause) => Some(cause.clone()),
            _ => None,
        }
    }

    /// Returns the value a constant holds.
    pub(crate) fn of(constant: &Constant) -> Self {
        match constant {
            Constant::Boolean(b) => Self::Boolean(*b),
            Constant::Integer(i) => Self::Integer(*i),
            Constant::Real(r) => Self::Real(*r),
            Constant::String(s) => Self::String(s.clone()),
            Constant::DateTime(d) => Self::DateTime(d.clone()),
            Constant::Date(d) => Self::Date(d.clone()),
            Constant::CodePhrase(c) => Self::Code(c.clone()),
            Constant::CodedText(c) => {
                Self::Data(Box::new(DataValue::DvText(DvText::DvCodedText(c.clone()))))
            }
            Constant::Ordinal(o) => Self::Data(Box::new(DataValue::DvOrdinal(o.clone()))),
            Constant::Quantity(q) => Self::Data(Box::new(DataValue::DvQuantity(q.clone()))),
        }
    }

    /// Returns the unknown value carrying this value's cause, or the cause
    /// `otherwise` names for a value that is neither absent nor unknown.
    pub(crate) fn unknown_or(&self, otherwise: Cause) -> Self {
        Self::Unknown(self.cause().unwrap_or(otherwise))
    }
}

/// Returns the RM value a known value is committed as in an element of
/// `types`: a data value as it is, and a primitive through the one holding
/// rule the compiler admits it by ([`holder`]); `None` for an absent or
/// unknown value.
pub(crate) fn commit(value: &Value, types: &[RmType]) -> Option<DataValue> {
    let ty = match value {
        Value::Data(data) => return Some((**data).clone()),
        Value::Boolean(_) => Ty::Boolean,
        Value::Integer(_) => Ty::Integer,
        Value::String(_) => Ty::String,
        Value::Code(_) => Ty::CodePhrase,
        _ => return None,
    };
    Some(match (holder(types, &ty)?, value) {
        (RmType::DvBoolean, Value::Boolean(b)) => DataValue::DvBoolean(DvBoolean { value: *b }),
        (RmType::DvCount, Value::Integer(magnitude)) => DataValue::DvCount(DvCount {
            normal_status: None,
            normal_range: None,
            other_reference_ranges: None,
            magnitude_status: None,
            accuracy: None,
            accuracy_is_percent: None,
            magnitude: *magnitude,
        }),
        (RmType::DvText, Value::String(text)) => DataValue::DvText(DvText::DvText(DvTextData {
            value: text.clone(),
            hyperlink: None,
            formatting: None,
            mappings: None,
            language: None,
            encoding: None,
        })),
        (RmType::DvCodedText, Value::Code(code)) => {
            DataValue::DvText(DvText::DvCodedText(DvCodedText {
                value: code
                    .preferred_term
                    .clone()
                    .unwrap_or_else(|| code.code_string.clone()),
                hyperlink: None,
                formatting: None,
                mappings: None,
                language: None,
                encoding: None,
                defining_code: code.clone(),
            }))
        }
        _ => return None,
    })
}

/// Converts an Integer to the nearest Real.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "an Integer operand of Real arithmetic is read as its nearest binary64"
)]
pub(crate) fn real_of(integer: i64) -> f64 {
    integer as f64
}

/// Reads `attribute` of a data value, absent when the value does not carry
/// it.
pub(crate) fn attribute(value: &DataValue, attribute: Attribute, binding: &str) -> Value {
    use Attribute as A;
    let absent = || Value::Absent(binding.to_owned());
    match (value, attribute) {
        (DataValue::DvQuantity(q), A::Magnitude) => Value::Real(q.magnitude),
        (DataValue::DvQuantity(q), A::Unit) => Value::String(q.units.clone()),
        (DataValue::DvQuantity(q), A::Precision) => q
            .precision
            .map_or_else(absent, |p| Value::Integer(i64::from(p))),
        (DataValue::DvCount(c), A::Magnitude) => Value::Integer(c.magnitude),
        (DataValue::DvOrdinal(o), A::Value) => Value::Integer(i64::from(o.value)),
        (DataValue::DvOrdinal(o), A::Code) => {
            Value::String(o.symbol.defining_code.code_string.clone())
        }
        (DataValue::DvOrdinal(o), A::TerminologyId) => {
            Value::String(o.symbol.defining_code.terminology_id.value.clone())
        }
        (DataValue::DvOrdinal(o), A::Term) => Value::String(o.symbol.value.clone()),
        (DataValue::DvBoolean(b), A::Value) => Value::Boolean(b.value),
        (DataValue::DvText(DvText::DvCodedText(c)), A::Value | A::Term) => {
            Value::String(c.value.clone())
        }
        (DataValue::DvText(DvText::DvCodedText(c)), A::Code) => {
            Value::String(c.defining_code.code_string.clone())
        }
        (DataValue::DvText(DvText::DvCodedText(c)), A::TerminologyId) => {
            Value::String(c.defining_code.terminology_id.value.clone())
        }
        (DataValue::DvText(DvText::DvText(t)), A::Value) => Value::String(t.value.clone()),
        (DataValue::DvDateTime(d), A::Value) => Value::DateTime(d.value.clone()),
        (DataValue::DvDate(d), A::Value) => Value::Date(d.value.clone()),
        (DataValue::DvTime(t), A::Value) => Value::String(t.value.clone()),
        (DataValue::DvDateTime(d), A::Year | A::Month | A::Day) => {
            calendar(&d.value, attribute).map_or_else(absent, Value::Integer)
        }
        (DataValue::DvDate(d), A::Year | A::Month | A::Day) => {
            calendar(&d.value, attribute).map_or_else(absent, Value::Integer)
        }
        (DataValue::DvProportion(p), A::Numerator) => Value::Real(p.numerator),
        (DataValue::DvProportion(p), A::Denominator) => Value::Real(p.denominator),
        _ => absent(),
    }
}

/// Reads the calendar year, month or day of an ISO 8601 date or date and
/// time as written.
fn calendar(text: &str, attribute: Attribute) -> Option<i64> {
    let mut parts = text.get(..10).unwrap_or(text).split('-');
    let part = match attribute {
        Attribute::Year => parts.next(),
        Attribute::Month => parts.nth(1),
        Attribute::Day => parts.nth(2),
        _ => None,
    }?;
    // NOTE: docs/architecture.md section 6.3: a date that leaves the part out
    // reads that part absent, never an error.
    part.parse().ok()
}

/// Returns the primitive a whole data value compares as.
fn natural(value: &Value) -> Value {
    match value {
        Value::Data(data) => match data.as_ref() {
            DataValue::DvBoolean(b) => Value::Boolean(b.value),
            DataValue::DvCount(c) => Value::Integer(c.magnitude),
            DataValue::DvText(DvText::DvCodedText(c)) => Value::String(c.value.clone()),
            DataValue::DvText(DvText::DvText(t)) => Value::String(t.value.clone()),
            DataValue::DvDateTime(d) => Value::DateTime(d.value.clone()),
            DataValue::DvDate(d) => Value::Date(d.value.clone()),
            _ => value.clone(),
        },
        other => other.clone(),
    }
}

/// Orders two date and time texts as the RM allows: as instants when both
/// carry an offset, as local date-times when neither does, and not at all
/// when one does and the other does not.
fn order_instants(left: &str, right: &str) -> Option<Ordering> {
    if let (Ok(l), Ok(r)) = (
        left.parse::<jiff::Timestamp>(),
        right.parse::<jiff::Timestamp>(),
    ) {
        return Some(l.cmp(&r));
    }
    let civil = |text: &str| -> Option<jiff::civil::DateTime> {
        let zoneless =
            !text.ends_with('Z') && text.get(10..).is_some_and(|t| !t.contains(['+', '-']));
        if zoneless { text.parse().ok() } else { None }
    };
    Some(civil(left)?.cmp(&civil(right)?))
}

/// Sets `attribute` of a data value from `value`, as an assignment to an
/// attribute of a whole value does; `false` when the value carries no such
/// attribute.
pub(crate) fn set_attribute(data: &mut DataValue, attribute: Attribute, value: &Value) -> bool {
    match (data, attribute, value) {
        (DataValue::DvQuantity(q), Attribute::Magnitude, Value::Real(m)) => q.magnitude = *m,
        (DataValue::DvQuantity(q), Attribute::Magnitude, Value::Integer(m)) => {
            q.magnitude = real_of(*m);
        }
        (DataValue::DvQuantity(q), Attribute::Unit, Value::String(u)) => u.clone_into(&mut q.units),
        (DataValue::DvQuantity(q), Attribute::Precision, Value::Integer(p)) => {
            q.precision = i32::try_from(*p).ok();
        }
        (DataValue::DvCount(c), Attribute::Magnitude, Value::Integer(m)) => c.magnitude = *m,
        _ => return false,
    }
    true
}

/// Orders two ISO 8601 texts by their calendar dates, a date and time taken
/// at date precision as written; `None` when either is no complete date
/// (FerroTASK #335, the RM's partial dates left unordered).
fn order_dates(left: &str, right: &str) -> Option<Ordering> {
    let date = |text: &str| -> Option<jiff::civil::Date> { text.get(..10)?.parse().ok() };
    Some(date(left)?.cmp(&date(right)?))
}

/// Applies unary minus: to an Integer, a Real or a quantity's magnitude;
/// unknown on an absent or unknown operand (FerroTASK #335).
///
/// # Errors
///
/// Returns [`Failure::Overflow`] for the negation of the least Integer.
pub(crate) fn negate(value: &Value) -> Result<Value, Failure> {
    Ok(match value {
        Value::Absent(_) | Value::Unknown(_) => value.unknown_or(Cause::Incomparable),
        Value::Integer(i) => Value::Integer(i.checked_neg().ok_or(Failure::Overflow)?),
        Value::Real(r) => Value::Real(-r),
        Value::Data(data) => match data.as_ref() {
            DataValue::DvQuantity(q) => {
                let mut negated = q.clone();
                negated.magnitude = -negated.magnitude;
                Value::Data(Box::new(DataValue::DvQuantity(negated)))
            }
            _ => Value::Unknown(Cause::Incomparable),
        },
        _ => Value::Unknown(Cause::Incomparable),
    })
}

/// Applies a relational operator; unknown when either side is absent or
/// unknown, except for `== null` and `!= null`.
pub(crate) fn relate(operator: Relation, left: &Value, right: &Value) -> Truth {
    let ordering = |o: Option<Ordering>| -> Truth {
        let Some(o) = o else {
            return Truth::Unknown;
        };
        let holds = match operator {
            Relation::Equal => o == Ordering::Equal,
            Relation::NotEqual => o != Ordering::Equal,
            Relation::Less => o == Ordering::Less,
            Relation::Greater => o == Ordering::Greater,
            Relation::LessOrEqual => o != Ordering::Greater,
            Relation::GreaterOrEqual => o != Ordering::Less,
        };
        if holds { Truth::True } else { Truth::False }
    };
    let equality = |same: bool| -> Truth {
        match (operator, same) {
            (Relation::Equal, true) | (Relation::NotEqual, false) => Truth::True,
            _ => Truth::False,
        }
    };
    if left.is_missing() || right.is_missing() {
        return Truth::Unknown;
    }
    if let (Value::Data(l), Value::Data(r)) = (left, right) {
        return match (l.as_ref(), r.as_ref()) {
            (DataValue::DvQuantity(a), DataValue::DvQuantity(b)) => {
                ordering(quantity::compare(a, b))
            }
            (DataValue::DvOrdinal(a), DataValue::DvOrdinal(b)) => match operator {
                Relation::Equal | Relation::NotEqual => {
                    equality(a.symbol.defining_code == b.symbol.defining_code)
                }
                _ => ordering(Some(a.value.cmp(&b.value))),
            },
            (
                DataValue::DvText(DvText::DvCodedText(a)),
                DataValue::DvText(DvText::DvCodedText(b)),
            ) => equality(a.defining_code == b.defining_code),
            (DataValue::DvText(DvText::DvCodedText(_)), DataValue::DvText(DvText::DvText(_)))
            | (DataValue::DvText(DvText::DvText(_)), DataValue::DvText(DvText::DvCodedText(_))) => {
                Truth::Unknown
            }
            _ => compare_primitives(&natural(left), &natural(right), ordering, equality),
        };
    }
    match (left, right) {
        (Value::Data(d), Value::Code(code)) | (Value::Code(code), Value::Data(d)) => {
            match d.as_ref() {
                DataValue::DvText(DvText::DvCodedText(c)) => equality(&c.defining_code == code),
                _ => Truth::Unknown,
            }
        }
        _ => compare_primitives(&natural(left), &natural(right), ordering, equality),
    }
}

fn compare_primitives(
    left: &Value,
    right: &Value,
    ordering: impl Fn(Option<Ordering>) -> Truth,
    equality: impl Fn(bool) -> Truth,
) -> Truth {
    match (left, right) {
        (Value::Integer(a), Value::Integer(b)) => ordering(Some(a.cmp(b))),
        (Value::Integer(a), Value::Real(b)) => ordering(real_of(*a).partial_cmp(b)),
        (Value::Real(a), Value::Integer(b)) => ordering(a.partial_cmp(&real_of(*b))),
        (Value::Real(a), Value::Real(b)) => ordering(a.partial_cmp(b)),
        (Value::String(a), Value::String(b)) => equality(a == b),
        (Value::Boolean(a), Value::Boolean(b)) => equality(a == b),
        (Value::Code(a), Value::Code(b)) => equality(a == b),
        (Value::DateTime(a), Value::DateTime(b)) => ordering(order_instants(a, b)),
        (Value::Date(a) | Value::DateTime(a), Value::Date(b))
        | (Value::Date(a), Value::DateTime(b)) => ordering(order_dates(a, b)),
        _ => Truth::Unknown,
    }
}

/// Tests a value against `null`: true when absent, false when present,
/// unknown when unknown (section 6.3).
pub(crate) fn is_null(value: &Value) -> Truth {
    match value {
        Value::Absent(_) => Truth::True,
        Value::Unknown(_) => Truth::Unknown,
        _ => Truth::False,
    }
}

/// Applies an arithmetic operator; unknown on an absent or unknown operand.
///
/// # Errors
///
/// Returns [`Failure::Overflow`] when integer arithmetic leaves 64 bits.
pub(crate) fn arithmetic(
    operator: Arithmetic,
    left: &Value,
    right: &Value,
) -> Result<Value, Failure> {
    if left.is_missing() {
        return Ok(left.unknown_or(Cause::Incomparable));
    }
    if right.is_missing() {
        return Ok(right.unknown_or(Cause::Incomparable));
    }
    let (left, right) = (natural(left), natural(right));
    if let (Value::Integer(a), Value::Integer(b)) = (&left, &right) {
        let integer = match operator {
            Arithmetic::Add => Some(a.checked_add(*b)),
            Arithmetic::Subtract => Some(a.checked_sub(*b)),
            Arithmetic::Multiply => Some(a.checked_mul(*b)),
            Arithmetic::Divide | Arithmetic::Exponent => None,
        };
        if let Some(result) = integer {
            return result.map(Value::Integer).ok_or(Failure::Overflow);
        }
    }
    let real = |v: &Value| match v {
        Value::Integer(i) => Some(real_of(*i)),
        Value::Real(r) => Some(*r),
        _ => None,
    };
    let (Some(a), Some(b)) = (real(&left), real(&right)) else {
        return Ok(Value::Unknown(Cause::Incomparable));
    };
    Ok(finite(match operator {
        Arithmetic::Add => a + b,
        Arithmetic::Subtract => a - b,
        Arithmetic::Multiply => a * b,
        Arithmetic::Divide => a / b,
        Arithmetic::Exponent => libm::pow(a, b),
    }))
}

/// Applies a function of `FUNCTION_KIND` with the pure-Rust `libm`, so the
/// result is the same bit pattern on every target (section 6.6).
///
/// # Errors
///
/// Returns [`Failure::Round`] for `round` of a NaN, an infinity or a value
/// outside a 64-bit integer.
pub(crate) fn function(function: Function, argument: &Value) -> Result<Value, Failure> {
    if argument.is_missing() {
        return Ok(argument.unknown_or(Cause::Incomparable));
    }
    let x = match natural(argument) {
        Value::Integer(i) => real_of(i),
        Value::Real(r) => r,
        _ => return Ok(Value::Unknown(Cause::Incomparable)),
    };
    Ok(finite(match function {
        Function::Abs => libm::fabs(x),
        Function::Ceil => libm::ceil(x),
        Function::Floor => libm::floor(x),
        Function::Exp => libm::exp(x),
        Function::Log => libm::log(x),
        Function::Log10 => libm::log10(x),
        Function::Log1p => libm::log1p(x),
        Function::Sqrt => libm::sqrt(x),
        Function::Sin => libm::sin(x),
        Function::Cos => libm::cos(x),
        Function::Round => return round(x).map(Value::Integer),
    }))
}

/// Keeps a finite Real; a NaN or an infinity is never a value but unknown
/// with its cause (section 6.6; our own design, as for `round`).
fn finite(x: f64) -> Value {
    if x.is_finite() {
        Value::Real(x)
    } else {
        Value::Unknown(Cause::NonFinite)
    }
}

/// `round`: the closest 64-bit integer, ties toward positive infinity
/// (GDL2 §5.3.2.7).
///
/// # Errors
///
/// Returns [`Failure::Round`] for a NaN, an infinity or an out-of-range
/// result.
pub(crate) fn round(x: f64) -> Result<i64, Failure> {
    if !x.is_finite() {
        return Err(Failure::Round);
    }
    let floor = libm::floor(x);
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    let decimal = Decimal::try_from(rounded).map_err(|_out_of_range| Failure::Round)?;
    i64::try_from(decimal).map_err(|_out_of_range| Failure::Round)
}

/// Rounds `magnitude` to `places` decimal places from its shortest
/// round-trip decimal form, ties toward positive infinity (section 6.6).
///
/// # Errors
///
/// Returns [`Failure::Precision`] for a negative precision or a magnitude
/// outside the decimal range.
pub(crate) fn round_places(magnitude: f64, places: i64) -> Result<f64, Failure> {
    let places = u32::try_from(places).map_err(|_out_of_range| Failure::Precision)?;
    let decimal = Decimal::from_scientific(&format!("{magnitude:e}"))
        .map_err(|_out_of_range| Failure::Precision)?;
    let strategy = if magnitude >= 0.0 {
        RoundingStrategy::MidpointAwayFromZero
    } else {
        RoundingStrategy::MidpointTowardZero
    };
    f64::try_from(decimal.round_dp_with_strategy(places, strategy))
        .map_err(|_out_of_range| Failure::Precision)
}

/// Kleene's conjunction.
pub(crate) fn and(left: Truth, right: Truth) -> Truth {
    match (left, right) {
        (Truth::False, _) | (_, Truth::False) => Truth::False,
        (Truth::True, Truth::True) => Truth::True,
        _ => Truth::Unknown,
    }
}

/// Kleene's disjunction.
pub(crate) fn or(left: Truth, right: Truth) -> Truth {
    match (left, right) {
        (Truth::True, _) | (_, Truth::True) => Truth::True,
        (Truth::False, Truth::False) => Truth::False,
        _ => Truth::Unknown,
    }
}

/// Kleene's negation.
pub(crate) fn not(truth: Truth) -> Truth {
    match truth {
        Truth::True => Truth::False,
        Truth::False => Truth::True,
        Truth::Unknown => Truth::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure, Truth, and, not, or, round, round_places};

    #[test]
    fn round_takes_ties_toward_positive_infinity() {
        assert_eq!(Ok(3), round(2.5));
        assert_eq!(Ok(-2), round(-2.5));
        assert_eq!(Ok(0), round(0.499_999_999_999_999_94));
        assert_eq!(Ok(-3), round(-2.6));
    }

    #[test]
    fn round_of_nan_infinity_or_overflow_is_a_failure() {
        assert_eq!(Err(Failure::Round), round(f64::NAN));
        assert_eq!(Err(Failure::Round), round(f64::INFINITY));
        assert_eq!(Err(Failure::Round), round(1.0e19));
    }

    #[test]
    fn precision_rounds_the_shortest_decimal_with_ties_up() {
        assert_eq!(2.5_f64.to_bits(), round_places(2.45, 1).unwrap().to_bits());
        assert_eq!(
            (-2.4_f64).to_bits(),
            round_places(-2.45, 1).unwrap().to_bits()
        );
        assert_eq!(
            21.3_f64.to_bits(),
            round_places(21.333_333, 1).unwrap().to_bits()
        );
    }

    #[test]
    fn the_logical_operators_follow_kleene() {
        assert_eq!(Truth::False, and(Truth::False, Truth::Unknown));
        assert_eq!(Truth::Unknown, and(Truth::True, Truth::Unknown));
        assert_eq!(Truth::True, or(Truth::True, Truth::Unknown));
        assert_eq!(Truth::Unknown, or(Truth::False, Truth::Unknown));
        assert_eq!(Truth::Unknown, not(Truth::Unknown));
    }
}

#[cfg(test)]
mod unknown_tests {
    use super::{Cause, Value, arithmetic, function, is_null, relate};
    use crate::gdl2::program::{Arithmetic, Function, Relation};
    use crate::terminology::evaluate::Truth;

    #[test]
    fn arithmetic_and_functions_on_absent_or_unknown_give_unknown() {
        let absent = Value::Absent("gt0001".to_owned());
        let unknown = Value::Unknown(Cause::Binding {
            binding: "gt0003".to_owned(),
        });
        assert_eq!(
            Ok(Value::Unknown(Cause::Binding {
                binding: "gt0001".to_owned()
            })),
            arithmetic(Arithmetic::Multiply, &absent, &Value::Integer(2))
        );
        assert_eq!(
            Ok(Value::Unknown(Cause::Binding {
                binding: "gt0003".to_owned()
            })),
            arithmetic(Arithmetic::Add, &Value::Real(1.0), &unknown)
        );
        assert_eq!(
            Ok(Value::Unknown(Cause::Binding {
                binding: "gt0003".to_owned()
            })),
            function(Function::Sqrt, &unknown)
        );
    }

    #[test]
    fn a_comparison_on_absent_or_unknown_is_unknown() {
        let absent = Value::Absent("gt0001".to_owned());
        assert_eq!(
            Truth::Unknown,
            relate(Relation::Equal, &absent, &Value::Integer(1))
        );
        assert_eq!(
            Truth::Unknown,
            relate(
                Relation::Less,
                &Value::Integer(1),
                &Value::Unknown(Cause::Incomparable)
            )
        );
    }

    #[test]
    fn null_is_true_for_absent_false_for_present_and_unknown_for_unknown() {
        assert_eq!(Truth::True, is_null(&Value::Absent(String::new())));
        assert_eq!(Truth::False, is_null(&Value::Integer(0)));
        assert_eq!(
            Truth::Unknown,
            is_null(&Value::Unknown(Cause::Incomparable))
        );
    }

    #[test]
    fn integer_overflow_is_a_failure() {
        assert_eq!(
            Err(crate::gdl2::evaluate::Failure::Overflow),
            arithmetic(
                Arithmetic::Add,
                &Value::Integer(i64::MAX),
                &Value::Integer(1)
            )
        );
    }
}

#[cfg(test)]
mod finite_tests {
    use super::{Cause, Value, arithmetic, function};
    use crate::gdl2::program::{Arithmetic, Function};

    #[test]
    fn division_by_zero_and_non_finite_functions_are_unknown_never_values() {
        assert_eq!(
            Ok(Value::Unknown(Cause::NonFinite)),
            arithmetic(Arithmetic::Divide, &Value::Integer(1), &Value::Integer(0))
        );
        assert_eq!(
            Ok(Value::Unknown(Cause::NonFinite)),
            function(Function::Log, &Value::Real(0.0))
        );
        assert_eq!(
            Ok(Value::Unknown(Cause::NonFinite)),
            function(Function::Sqrt, &Value::Real(-1.0))
        );
        assert_eq!(
            Ok(Value::Unknown(Cause::NonFinite)),
            arithmetic(
                Arithmetic::Exponent,
                &Value::Real(1.0e300),
                &Value::Integer(2)
            )
        );
    }
}
