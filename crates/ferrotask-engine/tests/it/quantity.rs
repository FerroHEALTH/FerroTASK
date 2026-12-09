// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::cmp::Ordering;

use ferrotask_engine::quantity::compare;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;

/// The corpus guidelines, relative to this crate's manifest.
const GUIDELINES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/specs/gdl-guideline-models/guidelines"
);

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

/// One corpus comparison: the guideline, its literal as written, and the
/// outcome against a CDR value in another unit.
struct Case {
    guideline: &'static str,
    literal: &'static str,
    magnitude: f64,
    units: &'static str,
    value: (f64, &'static str),
    expected: Option<Ordering>,
}

// NOTE: FerroTASK #129, docs/architecture.md section 6.6, converts by UCUM and reads every unit that
// does not convert as unknown; these literals are the corpus's own spellings.
const CASES: [Case; 9] = [
    Case {
        guideline: "A1C_calculator.v1",
        literal: ">=100,mg/dl",
        magnitude: 100.0,
        units: "mg/dl",
        value: (1.0, "g/L"),
        expected: Some(Ordering::Equal),
    },
    Case {
        guideline: "ABC_score_massive_transfusion.v1",
        literal: "<120,/min",
        magnitude: 120.0,
        units: "/min",
        value: (2.5, "/s"),
        expected: Some(Ordering::Less),
    },
    Case {
        guideline: "ABG.v1",
        literal: ">42,mm[Hg]",
        magnitude: 42.0,
        units: "mm[Hg]",
        value: (5.0, "kPa"),
        expected: Some(Ordering::Greater),
    },
    Case {
        guideline: "Horowitz_index.v0.1.0",
        literal: "<=13,kPa",
        magnitude: 13.0,
        units: "kPa",
        value: (100.0, "mm[Hg]"),
        expected: Some(Ordering::Less),
    },
    Case {
        guideline: "ACTION_ICU_score.v1",
        literal: "<70,a",
        magnitude: 70.0,
        units: "a",
        value: (840.0, "mo"),
        expected: Some(Ordering::Equal),
    },
    Case {
        guideline: "ABL_Without_Transfusion_guideline.v1",
        literal: "<=0,gm/dl",
        magnitude: 0.0,
        units: "gm/dl",
        value: (1.0, "g/dL"),
        expected: None,
    },
    Case {
        guideline: "Free_water_deficit_hypernatremia.v1",
        literal: ">200,mEq/l",
        magnitude: 200.0,
        units: "mEq/l",
        value: (200.0, "meq/L"),
        expected: None,
    },
    Case {
        guideline: "Acetaminophen_Overdose_and_NAC_Dosing.v1",
        literal: "<46,lb",
        magnitude: 46.0,
        units: "lb",
        value: (20.0, "kg"),
        expected: None,
    },
    Case {
        guideline: "Lights_Criteria_guideline.v1",
        literal: "<60,u/l",
        magnitude: 60.0,
        units: "u/l",
        value: (60.0, "U/L"),
        expected: None,
    },
];

#[test]
fn the_corpus_unit_spellings_compare_by_ucum_or_as_unknown() {
    for case in CASES {
        let text =
            std::fs::read_to_string(format!("{GUIDELINES}/{}.gdl2.json", case.guideline)).unwrap();
        assert!(
            text.contains(case.literal),
            "{} writes {}",
            case.guideline,
            case.literal
        );
        let (magnitude, units) = case.value;
        assert_eq!(
            case.expected,
            compare(
                &quantity(case.magnitude, case.units),
                &quantity(magnitude, units)
            ),
            "{} against {magnitude} {units} in {}",
            case.literal,
            case.guideline
        );
    }
}
