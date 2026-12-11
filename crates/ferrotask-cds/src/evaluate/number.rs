// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The number rules of CDS 3.0.0 draft master04, "Numbers": `Integer` and
//! `Integer64` as checked two's-complement integers, `Real` as binary64, an
//! overflow, a non-finite result or a division by zero as unknown, and one
//! rounding rule, half away from zero on the shortest decimal form.

use std::str::FromStr;

use openehr_lang::v1_1::el::value::ElValue;
use rust_decimal::{Decimal, RoundingStrategy};

/// A number an operator reads.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Number {
    /// An `Integer`.
    Integer(i32),
    /// An `Integer64`.
    Integer64(i64),
    /// A `Real` or `Double`, binary64.
    Real(f64),
}

impl Number {
    /// Reads a numeric value; a `DV_COUNT` converts to `Integer64`
    /// (master04, "The type environment").
    pub(crate) fn of(value: &ElValue) -> Option<Self> {
        Some(match value {
            ElValue::Integer(n) => Self::Integer(*n),
            ElValue::Integer64(n) => Self::Integer64(*n),
            ElValue::Real(x) => Self::Real(f64::from(*x)),
            ElValue::Double(x) => Self::Real(*x),
            ElValue::Object(_) if super::value::rm_class(value) == Some("DV_COUNT") => {
                Self::Integer64(super::value::rm_json(value)?.get("magnitude")?.as_i64()?)
            }
            _ => return None,
        })
    }

    /// Returns the number as binary64.
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "master04, Numbers: an integer is promoted to Real where a Real is expected, the nearest binary64"
    )]
    pub(crate) fn real(self) -> f64 {
        match self {
            Self::Integer(n) => f64::from(n),
            Self::Integer64(n) => n as f64,
            Self::Real(x) => x,
        }
    }

    /// Returns the value of the number.
    pub(crate) fn value(self) -> ElValue {
        match self {
            Self::Integer(n) => ElValue::Integer(n),
            Self::Integer64(n) => ElValue::Integer64(n),
            Self::Real(x) => ElValue::Double(x),
        }
    }

    /// Returns the two operands at their common type: `Integer` to
    /// `Integer64` to `Real` (master04, "The type environment").
    fn widen(self, other: Self) -> (Self, Self) {
        match (self, other) {
            (Self::Integer(a), Self::Integer64(b)) => {
                (Self::Integer64(i64::from(a)), Self::Integer64(b))
            }
            (Self::Integer64(a), Self::Integer(b)) => {
                (Self::Integer64(a), Self::Integer64(i64::from(b)))
            }
            (Self::Real(_), _) | (_, Self::Real(_)) => {
                (Self::Real(self.real()), Self::Real(other.real()))
            }
            pair => pair,
        }
    }
}

/// Why an operation has no value: master04 "Numbers" makes each unknown
/// with the message `arithmetic_undefined`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Undefined;

/// Applies the arithmetic operator `function` (EL's function name of the
/// operator) to two numbers.
pub(crate) fn arithmetic(function: &str, a: Number, b: Number) -> Result<Number, Undefined> {
    if function == "divide" {
        // NOTE: CDS master04, "The type environment": `/` on two integers gives a `Real`.
        let (a, b) = (a.real(), b.real());
        return finite(a / b);
    }
    if function == "exponent" {
        return finite(libm::pow(a.real(), b.real()));
    }
    match a.widen(b) {
        (Number::Integer(a), Number::Integer(b)) => {
            let result = match function {
                "add" => a.checked_add(b),
                "subtract" => a.checked_sub(b),
                "multiply" => a.checked_mul(b),
                "modulo" => a.checked_rem(b),
                _ => None,
            };
            result.map(Number::Integer).ok_or(Undefined)
        }
        (Number::Integer64(a), Number::Integer64(b)) => {
            let result = match function {
                "add" => a.checked_add(b),
                "subtract" => a.checked_sub(b),
                "multiply" => a.checked_mul(b),
                "modulo" => a.checked_rem(b),
                _ => None,
            };
            result.map(Number::Integer64).ok_or(Undefined)
        }
        (a, b) => {
            let (a, b) = (a.real(), b.real());
            match function {
                "add" => finite(a + b),
                "subtract" => finite(a - b),
                "multiply" => finite(a * b),
                "modulo" if b != 0.0 => finite(a % b),
                _ => Err(Undefined),
            }
        }
    }
}

/// Negates a number.
pub(crate) fn negate(a: Number) -> Result<Number, Undefined> {
    match a {
        Number::Integer(n) => n.checked_neg().map(Number::Integer).ok_or(Undefined),
        Number::Integer64(n) => n.checked_neg().map(Number::Integer64).ok_or(Undefined),
        Number::Real(x) => Ok(Number::Real(-x)),
    }
}

/// Compares two numbers at their common type.
pub(crate) fn compare(a: Number, b: Number) -> Option<std::cmp::Ordering> {
    match a.widen(b) {
        (Number::Integer(a), Number::Integer(b)) => Some(a.cmp(&b)),
        (Number::Integer64(a), Number::Integer64(b)) => Some(a.cmp(&b)),
        (a, b) => a.real().partial_cmp(&b.real()),
    }
}

/// A finite real, or [`Undefined`].
pub(crate) fn finite(x: f64) -> Result<Number, Undefined> {
    if x.is_finite() {
        Ok(Number::Real(x))
    } else {
        Err(Undefined)
    }
}

/// How [`round_with`] rounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rounding {
    /// `round`: half away from zero.
    HalfAwayFromZero,
    /// `floor`: toward negative infinity.
    Floor,
    /// `ceiling`: toward positive infinity.
    Ceiling,
    /// `truncate`: toward zero.
    Truncate,
}

/// Rounds `x` to `places` decimal places, half away from zero (master04,
/// "Numbers"; the rule of output precision too).
pub(crate) fn round(x: f64, places: u32) -> Option<f64> {
    round_with(x, places, Rounding::HalfAwayFromZero)
}

/// Rounds `x` to `places` decimal places, from 0 to 15, on the shortest
/// decimal string that reads back to the same binary64 value (master04,
/// "Numbers"); `None` for a `places` outside that range or a value outside
/// the decimal range.
pub(crate) fn round_with(x: f64, places: u32, rounding: Rounding) -> Option<f64> {
    if places > 15 || !x.is_finite() {
        return None;
    }
    let decimal = Decimal::from_str(&x.to_string()).ok()?;
    let strategy = match rounding {
        Rounding::HalfAwayFromZero => RoundingStrategy::MidpointAwayFromZero,
        Rounding::Floor => RoundingStrategy::ToNegativeInfinity,
        Rounding::Ceiling => RoundingStrategy::ToPositiveInfinity,
        Rounding::Truncate => RoundingStrategy::ToZero,
    };
    f64::from_str(&decimal.round_dp_with_strategy(places, strategy).to_string()).ok()
}

#[cfg(test)]
mod tests {
    use super::{Number, Rounding, Undefined, arithmetic, round, round_with};

    #[test]
    fn rounding_is_half_away_from_zero_on_the_shortest_decimal() {
        assert_eq!(Some(3.0), round(2.5, 0), "2.5");
        assert_eq!(Some(-3.0), round(-2.5, 0), "-2.5");
        assert_eq!(
            Some(1.01),
            round(1.005, 2),
            "1.005 is written 1.005, so it rounds up"
        );
        assert_eq!(None, round(1.0, 16), "places above 15");
    }

    #[test]
    fn floor_ceiling_and_truncate_take_places() {
        assert_eq!(Some(-1.3), round_with(-1.25, 1, Rounding::Floor), "floor");
        assert_eq!(
            Some(-1.2),
            round_with(-1.25, 1, Rounding::Ceiling),
            "ceiling"
        );
        assert_eq!(
            Some(-1.2),
            round_with(-1.25, 1, Rounding::Truncate),
            "truncate"
        );
    }

    #[test]
    fn overflow_and_division_by_zero_are_undefined() {
        assert!(
            matches!(
                arithmetic("add", Number::Integer(i32::MAX), Number::Integer(1)),
                Err(Undefined)
            ),
            "Integer overflow"
        );
        assert!(
            matches!(
                arithmetic("divide", Number::Integer(1), Number::Integer(0)),
                Err(Undefined)
            ),
            "division by zero"
        );
        assert!(
            matches!(
                arithmetic("divide", Number::Integer(1), Number::Integer(2)),
                Ok(Number::Real(x)) if (x - 0.5).abs() < f64::EPSILON
            ),
            "two integers divide to a Real"
        );
    }
}
