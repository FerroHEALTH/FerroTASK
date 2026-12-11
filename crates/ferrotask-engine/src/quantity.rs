// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Comparing two `DV_QUANTITY` values, across units by UCUM.
//!
//! Two quantities compare after the second converts into the first's unit
//! by UCUM 2.2 (CDS 3.0.0 draft master04, "Quantities"; `docs/architecture.md`
//! section 6.6). FerroTASK converts one magnitude into the other's unit with
//! the `ucum` module of FerroBRIDGE's `ferrobridge-fhirpath`, and answers
//! unknown when the units do not convert: not commensurable, no UCUM
//! expression, a special or arbitrary unit the module refuses, a units
//! system other than UCUM, or a magnitude outside the decimal range.

use std::cmp::Ordering;

use ferrobridge_fhirpath::ucum::Canonical;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;
use rust_decimal::Decimal;

/// The UCUM code system URI, the one units system besides an absent one
/// whose units convert.
pub const UCUM: &str = "http://unitsofmeasure.org";

/// Compares the magnitudes of `left` and `right`, converting `right` into
/// `left`'s unit when the two differ.
///
/// Returns `None`, unknown under section 6.3, when the units do not convert
/// or a magnitude is not a number; never an error and never a false
/// ordering.
#[must_use]
pub fn compare(left: &DvQuantity, right: &DvQuantity) -> Option<Ordering> {
    if left.units == right.units && left.units_system == right.units_system {
        return left.magnitude.partial_cmp(&right.magnitude);
    }
    if !is_ucum(left) || !is_ucum(right) {
        return None;
    }
    let to = Canonical::parse(&left.units).ok()?;
    let from = Canonical::parse(&right.units).ok()?;
    if !from.is_commensurable(&to) {
        return None;
    }
    // NOTE: FerroTASK #129, docs/architecture.md section 6.6: a failed conversion is
    // the unknown answer, never a defect of the input, so its error is dropped.
    let converted = from
        .convert(Decimal::try_from(right.magnitude).ok()?, &to)
        .ok()?;
    Decimal::try_from(left.magnitude)
        .ok()?
        .partial_cmp(&converted)
}

/// Returns the magnitude of `quantity` converted into the UCUM unit `unit`.
///
/// CDS 3.0.0 draft, master04, "Quantities": `convert` and `magnitude_in`.
/// Returns `None`, unknown, when the units do not convert by the rules of
/// [`compare`] or the result is outside the binary64 range.
#[must_use]
pub fn convert(quantity: &DvQuantity, unit: &str) -> Option<f64> {
    if quantity.units == unit {
        return Some(quantity.magnitude);
    }
    if !is_ucum(quantity) {
        return None;
    }
    let from = Canonical::parse(&quantity.units).ok()?;
    let to = Canonical::parse(unit).ok()?;
    if !from.is_commensurable(&to) {
        return None;
    }
    // NOTE: FerroTASK #129, docs/architecture.md section 6.6: a failed conversion is
    // the unknown answer, never a defect of the input, so its error is dropped.
    let converted = from
        .convert(Decimal::try_from(quantity.magnitude).ok()?, &to)
        .ok()?;
    f64::try_from(converted)
        .ok()
        .filter(|value| value.is_finite())
}

/// Returns whether the quantity's units are UCUM: an absent units system,
/// which the RM reads as UCUM, or the UCUM URI.
fn is_ucum(quantity: &DvQuantity) -> bool {
    quantity
        .units_system
        .as_deref()
        .is_none_or(|system| system == UCUM)
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;

    use super::{UCUM, compare};

    fn quantity(magnitude: f64, units: &str) -> DvQuantity {
        DvQuantity {
            normal_status: None,
            normal_range: None,
            other_reference_ranges: None,
            magnitude_status: None,
            accuracy: None,
            accuracy_is_percent: None,
            magnitude,
            precision: None,
            units: units.to_owned(),
            units_system: None,
            units_display_name: None,
        }
    }

    #[test]
    fn one_gram_is_more_than_500_milligrams() {
        assert_eq!(
            Some(Ordering::Greater),
            compare(&quantity(1.0, "g"), &quantity(500.0, "mg")),
            "1 g against 500 mg"
        );
        assert_eq!(
            Some(Ordering::Less),
            compare(&quantity(500.0, "mg"), &quantity(1.0, "g")),
            "500 mg against 1 g"
        );
        assert_eq!(
            Some(Ordering::Equal),
            compare(&quantity(1000.0, "mg"), &quantity(1.0, "g")),
            "1000 mg is 1 g"
        );
    }

    #[test]
    fn mass_and_substance_concentrations_are_unknown() {
        assert_eq!(
            None,
            compare(&quantity(1.2, "mg/dL"), &quantity(106.0, "umol/L")),
            "mg/dL against umol/L does not convert"
        );
    }

    #[test]
    fn a_quantity_converts_into_a_commensurable_unit_only() {
        assert_eq!(
            Some(1500.0),
            super::convert(&quantity(1.5, "g"), "mg"),
            "1.5 g in mg"
        );
        assert_eq!(
            None,
            super::convert(&quantity(1.5, "g"), "mmol"),
            "mass into substance"
        );
    }

    #[test]
    fn a_unit_that_is_no_ucum_expression_is_unknown() {
        assert_eq!(
            None,
            compare(&quantity(5.0, "gm/dl"), &quantity(50.0, "g/L")),
            "gm/dl"
        );
        assert_eq!(
            None,
            compare(&quantity(5.0, "g/L"), &quantity(50.0, "not a unit")),
            "garbage"
        );
    }

    #[test]
    fn an_arbitrary_unit_is_unknown() {
        assert_eq!(
            None,
            compare(&quantity(5.0, "[IU]/L"), &quantity(5.0, "[IU]/mL")),
            "IU"
        );
    }

    #[test]
    fn a_special_unit_converts_where_ucum_defines_it() {
        assert_eq!(
            Some(Ordering::Equal),
            compare(&quantity(0.0, "Cel"), &quantity(32.0, "[degF]")),
            "0 Celsius is 32 Fahrenheit"
        );
        assert_eq!(
            None,
            compare(&quantity(7.0, "[pH]"), &quantity(1.0, "mol/L")),
            "pH does not convert"
        );
    }

    #[test]
    fn a_magnitude_outside_the_decimal_range_is_unknown() {
        assert_eq!(
            None,
            compare(&quantity(1.0, "g"), &quantity(1e300, "kg")),
            "overflow"
        );
        assert_eq!(
            None,
            compare(&quantity(f64::NAN, "g"), &quantity(1.0, "kg")),
            "NaN"
        );
    }

    #[test]
    fn equal_units_compare_directly_and_another_system_is_unknown() {
        assert_eq!(
            Some(Ordering::Less),
            compare(&quantity(1.0, "gm/dl"), &quantity(2.0, "gm/dl")),
            "the same unit needs no conversion"
        );
        let mut local = quantity(1.0, "g");
        local.units_system = Some("http://example.org/units".to_owned());
        assert_eq!(
            None,
            compare(&local, &quantity(500.0, "mg")),
            "another units system"
        );
        local.units_system = Some(UCUM.to_owned());
        assert_eq!(
            Some(Ordering::Greater),
            compare(&local, &quantity(500.0, "mg")),
            "UCUM named"
        );
    }
}
