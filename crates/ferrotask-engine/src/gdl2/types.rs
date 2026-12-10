// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The types an expression is checked against.
//!
//! They are the RM data value types a binding path resolves to, the closed
//! set of GDL attributes each one takes, and the type of every expression
//! (`docs/architecture.md` sections 5.2 and 6.8).

use std::fmt;

/// An RM data value type a bound element can hold.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[expect(
    clippy::enum_variant_names,
    reason = "the variants carry the RM DV_ names"
)]
pub enum RmType {
    /// `DV_BOOLEAN`.
    DvBoolean,
    /// `DV_COUNT`.
    DvCount,
    /// `DV_QUANTITY`.
    DvQuantity,
    /// `DV_ORDINAL`.
    DvOrdinal,
    /// `DV_TEXT`, which a `DV_CODED_TEXT` conforms to.
    DvText,
    /// `DV_CODED_TEXT`.
    DvCodedText,
    /// `DV_DATE_TIME`.
    DvDateTime,
    /// `DV_DATE`.
    DvDate,
    /// `DV_TIME`.
    DvTime,
    /// `DV_DURATION`.
    DvDuration,
    /// `DV_PROPORTION`.
    DvProportion,
    /// `DV_IDENTIFIER`.
    DvIdentifier,
}

impl RmType {
    /// Returns the RM type a constraint's `rm_type_name` names, or `None`
    /// for a type no GDL2 expression reads.
    #[must_use]
    pub fn from_rm_name(name: &str) -> Option<Self> {
        Some(match name {
            "DV_BOOLEAN" => Self::DvBoolean,
            "DV_COUNT" => Self::DvCount,
            "DV_QUANTITY" => Self::DvQuantity,
            "DV_ORDINAL" => Self::DvOrdinal,
            "DV_TEXT" => Self::DvText,
            "DV_CODED_TEXT" => Self::DvCodedText,
            "DV_DATE_TIME" => Self::DvDateTime,
            "DV_DATE" => Self::DvDate,
            "DV_TIME" => Self::DvTime,
            "DV_DURATION" => Self::DvDuration,
            "DV_PROPORTION" => Self::DvProportion,
            "DV_IDENTIFIER" => Self::DvIdentifier,
            _ => return None,
        })
    }

    /// Returns the RM name of the type.
    #[must_use]
    pub fn rm_name(self) -> &'static str {
        match self {
            Self::DvBoolean => "DV_BOOLEAN",
            Self::DvCount => "DV_COUNT",
            Self::DvQuantity => "DV_QUANTITY",
            Self::DvOrdinal => "DV_ORDINAL",
            Self::DvText => "DV_TEXT",
            Self::DvCodedText => "DV_CODED_TEXT",
            Self::DvDateTime => "DV_DATE_TIME",
            Self::DvDate => "DV_DATE",
            Self::DvTime => "DV_TIME",
            Self::DvDuration => "DV_DURATION",
            Self::DvProportion => "DV_PROPORTION",
            Self::DvIdentifier => "DV_IDENTIFIER",
        }
    }

    /// Returns the type `attribute` reads on a value of this type, or `None`
    /// when the attribute is not in the type's closed set.
    #[must_use]
    pub fn attribute(self, attribute: Attribute) -> Option<Ty> {
        use Attribute as A;
        Some(match (self, attribute) {
            (Self::DvQuantity, A::Magnitude)
            | (Self::DvProportion, A::Numerator | A::Denominator) => Ty::Real,
            (Self::DvQuantity, A::Precision)
            | (Self::DvCount, A::Magnitude)
            | (Self::DvOrdinal, A::Value)
            | (Self::DvDateTime | Self::DvDate, A::Year | A::Month | A::Day) => Ty::Integer,
            (Self::DvBoolean, A::Value) => Ty::Boolean,
            (Self::DvQuantity, A::Unit)
            | (Self::DvText | Self::DvCodedText | Self::DvTime, A::Value)
            | (Self::DvCodedText | Self::DvOrdinal, A::Code | A::TerminologyId | A::Term) => {
                Ty::String
            }
            (Self::DvDateTime, A::Value) => Ty::DateTime,
            (Self::DvDate, A::Value) => Ty::Date,
            (_, A::NullFlavor) => Ty::Rm(vec![Self::DvCodedText]),
            _ => return None,
        })
    }
}

impl fmt::Display for RmType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.rm_name())
    }
}

/// A GDL attribute suffix on a variable, the closed vocabulary of the patched
/// `VARIABLE.attribute` (FerroTASK #321), each with the RM meaning its table
/// gives.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Attribute {
    /// `magnitude`: `DV_QUANTITY.magnitude` or `DV_COUNT.magnitude`.
    Magnitude,
    /// `unit`: `DV_QUANTITY.units`.
    Unit,
    /// `precision`: `DV_QUANTITY.precision`.
    Precision,
    /// `value`: the `value` of the data value.
    Value,
    /// `code`: `defining_code.code_string`, or `symbol.defining_code.code_string`
    /// of a `DV_ORDINAL`.
    Code,
    /// `terminology_id`: `defining_code.terminology_id.value`.
    TerminologyId,
    /// `term`: the `value` of a `DV_CODED_TEXT`, or of a `DV_ORDINAL`'s symbol.
    Term,
    /// `year`: the calendar year of a `DV_DATE_TIME` or `DV_DATE`.
    Year,
    /// `month`: the calendar month of a `DV_DATE_TIME` or `DV_DATE`.
    Month,
    /// `day`: the calendar day of a `DV_DATE_TIME` or `DV_DATE`.
    Day,
    /// `numerator`: `DV_PROPORTION.numerator`.
    Numerator,
    /// `denominator`: `DV_PROPORTION.denominator`.
    Denominator,
    /// `null_flavor`: `ELEMENT.null_flavor`.
    NullFlavor,
}

impl Attribute {
    /// Returns the attribute the suffix `name` spells, or `None` for a name
    /// outside the vocabulary.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "magnitude" => Self::Magnitude,
            "unit" => Self::Unit,
            "precision" => Self::Precision,
            "value" => Self::Value,
            "code" => Self::Code,
            "terminology_id" => Self::TerminologyId,
            "term" => Self::Term,
            "year" => Self::Year,
            "month" => Self::Month,
            "day" => Self::Day,
            "numerator" => Self::Numerator,
            "denominator" => Self::Denominator,
            "null_flavor" => Self::NullFlavor,
            _ => return None,
        })
    }

    /// Returns the suffix as written.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Magnitude => "magnitude",
            Self::Unit => "unit",
            Self::Precision => "precision",
            Self::Value => "value",
            Self::Code => "code",
            Self::TerminologyId => "terminology_id",
            Self::Term => "term",
            Self::Year => "year",
            Self::Month => "month",
            Self::Day => "day",
            Self::Numerator => "numerator",
            Self::Denominator => "denominator",
            Self::NullFlavor => "null_flavor",
        }
    }
}

/// Returns the RM type a primitive of `found` is held as in an element of
/// `types`.
///
/// A Boolean is held as a `DV_BOOLEAN`, an Integer as a `DV_COUNT`, a String
/// as a `DV_TEXT` and a code phrase as a `DV_CODED_TEXT`. The compiler admits
/// a whole assignment and the evaluator commits it through this one rule.
#[must_use]
pub fn holder(types: &[RmType], found: &Ty) -> Option<RmType> {
    match found {
        Ty::Boolean if types == [RmType::DvBoolean] => Some(RmType::DvBoolean),
        Ty::Integer if types == [RmType::DvCount] => Some(RmType::DvCount),
        Ty::String if types == [RmType::DvText] => Some(RmType::DvText),
        Ty::CodePhrase
            if !types.is_empty()
                && types
                    .iter()
                    .all(|t| matches!(t, RmType::DvText | RmType::DvCodedText)) =>
        {
            Some(RmType::DvCodedText)
        }
        _ => None,
    }
}

/// The type of an expression.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "of")]
pub enum Ty {
    /// `Boolean`.
    Boolean,
    /// `Integer`, held as a 64-bit integer.
    Integer,
    /// `Real`, IEEE 754 binary64.
    Real,
    /// `String`.
    String,
    /// A date and time.
    DateTime,
    /// A date.
    Date,
    /// A `CODE_PHRASE`.
    CodePhrase,
    /// A whole RM data value of one of these types; more than one when the
    /// template admits alternatives.
    Rm(Vec<RmType>),
    /// The type of `null`, which only `==` and `!=` take.
    Null,
}

impl Ty {
    /// Returns whether the type is numeric.
    #[must_use]
    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Integer | Self::Real)
    }

    /// Returns whether a value of `other` may be stored where this type is
    /// expected: the same type, or an Integer where a Real is expected.
    #[must_use]
    pub fn accepts(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Real, Self::Integer) => true,
            (Self::Rm(expected), Self::Rm(found)) => found.iter().all(|t| expected.contains(t)),
            _ => self == other,
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean => f.write_str("Boolean"),
            Self::Integer => f.write_str("Integer"),
            Self::Real => f.write_str("Real"),
            Self::String => f.write_str("String"),
            Self::DateTime => f.write_str("DateTime"),
            Self::Date => f.write_str("Date"),
            Self::CodePhrase => f.write_str("CODE_PHRASE"),
            Self::Null => f.write_str("null"),
            Self::Rm(types) => {
                let names: Vec<_> = types.iter().map(|t| t.rm_name()).collect();
                f.write_str(&names.join("|"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Attribute, RmType, Ty};

    #[test]
    fn a_quantity_takes_magnitude_unit_and_precision_only() {
        assert_eq!(
            Some(Ty::Real),
            RmType::DvQuantity.attribute(Attribute::Magnitude)
        );
        assert_eq!(
            Some(Ty::String),
            RmType::DvQuantity.attribute(Attribute::Unit)
        );
        assert_eq!(
            Some(Ty::Integer),
            RmType::DvQuantity.attribute(Attribute::Precision)
        );
        assert_eq!(None, RmType::DvQuantity.attribute(Attribute::Code));
        assert_eq!(None, RmType::DvQuantity.attribute(Attribute::Value));
    }

    #[test]
    fn a_coded_text_takes_code_and_a_plain_text_does_not() {
        assert_eq!(
            Some(Ty::String),
            RmType::DvCodedText.attribute(Attribute::Code)
        );
        assert_eq!(None, RmType::DvText.attribute(Attribute::Code));
    }

    #[test]
    fn units_label_and_count_are_no_gdl_attributes() {
        assert_eq!(None, Attribute::from_name("units"));
        assert_eq!(None, Attribute::from_name("label"));
        assert_eq!(None, Attribute::from_name("count"));
        assert_eq!(Some(Attribute::Unit), Attribute::from_name("unit"));
        for attribute in [
            Attribute::Magnitude,
            Attribute::TerminologyId,
            Attribute::NullFlavor,
        ] {
            assert_eq!(Some(attribute), Attribute::from_name(attribute.name()));
        }
    }

    #[test]
    fn a_real_accepts_an_integer_and_not_the_reverse() {
        assert!(Ty::Real.accepts(&Ty::Integer));
        assert!(!Ty::Integer.accepts(&Ty::Real));
    }
}
