// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retrieve steps after the query (CDS 3.0.0 draft, master06 "The
//! retrieve", steps 3 to 8, with master05 "Windows and currency").

use ferrotask_engine::retrieve::compile::CompiledRequirement;
use ferrotask_engine::retrieve::rows::{
    Anchor, ONLY_UNFINISHED, PassedOver, Retrieved, Row, Selection, Value, retrieve,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_cds::draft::cds_3_0::result::exclusion_reason::ExclusionReason;
use openehr_cds::draft::cds_3_0::result::unknown_reason::UnknownReason;

use super::{amsterdam, compiled};

/// The evaluation instant of master05's example.
const NOW: &str = "2026-03-31T10:00:00+02:00";

/// A glycated haemoglobin requirement with `extra` members added.
fn hba1c(extra: &str) -> CompiledRequirement {
    compiled(&format!(
        r#"{{"_type": "DATA_REQUIREMENT", "name": "hba1c",
            "archetype_id": "openEHR-EHR-OBSERVATION.ferrotask_reading.v1",
            "elements": [
              {{"_type": "ELEMENT_BINDING", "name": "result",
                "path": "/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value",
                "rm_type": "DV_QUANTITY"}}
            ]{extra}}}"#
    ))
}

fn at(text: &str) -> Anchor {
    Anchor::instant(text.parse::<Timestamp>().unwrap())
}

fn row(anchor: Anchor, version: &str) -> Row<i64> {
    Row {
        anchor,
        selection: Selection::Selected,
        keys: vec![None],
        version: version.to_owned(),
        entry_position: 0,
        event_position: 0,
    }
}

fn run(requirement: &CompiledRequirement, rows: Vec<Row<i64>>) -> Retrieved<Row<i64>> {
    retrieve(requirement, &amsterdam(NOW), rows).unwrap()
}

fn versions(value: &Value<Row<i64>>) -> Vec<&str> {
    match value {
        Value::Many(rows) => rows.iter().map(|row| row.version.as_str()).collect(),
        Value::One(row) => vec![row.version.as_str()],
        other => panic!("no rows: {other:?}"),
    }
}

fn day(text: &str) -> Anchor {
    Anchor::date(
        text.parse().unwrap(),
        &TimeZone::get("Europe/Amsterdam").unwrap(),
    )
    .unwrap()
}

#[test]
fn the_window_closes_at_its_bounds_as_master05_s_example_says() {
    let requirement = hba1c(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}}, "cardinality": "many""#,
    );
    let retrieved = run(
        &requirement,
        vec![
            row(at("2025-12-31T09:59:00+01:00"), "outside"),
            row(at("2025-12-31T10:00:00+01:00"), "inside"),
            row(at("2026-03-31T10:00:01+02:00"), "future"),
        ],
    );
    assert_eq!(vec!["inside"], versions(&retrieved.value));
    assert_eq!(
        vec![(ExclusionReason::OutsideWindow, 2)],
        retrieved.exclusions.counts()
    );
}

#[test]
fn a_date_anchor_the_window_cuts_makes_the_value_unknown() {
    let requirement = hba1c(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}}, "cardinality": "many""#,
    );
    let retrieved = run(&requirement, vec![row(day("2025-12-31"), "cut")]);
    assert_eq!(
        Value::Unknown(UnknownReason::UncertainWindow),
        retrieved.value
    );
}

#[test]
fn a_date_anchor_wholly_inside_or_outside_the_window_is_certain() {
    let requirement = hba1c(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}}, "cardinality": "many""#,
    );
    let retrieved = run(
        &requirement,
        vec![
            row(day("2026-01-01"), "inside"),
            row(day("2025-12-30"), "outside"),
        ],
    );
    assert_eq!(vec!["inside"], versions(&retrieved.value));
    assert_eq!(
        vec![(ExclusionReason::OutsideWindow, 1)],
        retrieved.exclusions.counts()
    );
}

#[test]
fn a_row_older_than_the_currency_is_stale() {
    let requirement = hba1c(
        r#", "currency": {"_type": "Iso8601_duration", "value": "P30D"}, "cardinality": "many""#,
    );
    let retrieved = run(
        &requirement,
        vec![
            row(at("2026-03-01T09:59:59+01:00"), "stale"),
            row(at("2026-03-01T10:00:00+01:00"), "current"),
        ],
    );
    assert_eq!(vec!["current"], versions(&retrieved.value));
    assert_eq!(
        vec![(ExclusionReason::Stale, 1)],
        retrieved.exclusions.counts()
    );
}

#[test]
fn a_date_anchor_holding_the_currency_limit_makes_the_value_unknown() {
    let requirement = hba1c(
        r#", "currency": {"_type": "Iso8601_duration", "value": "P30D"}, "cardinality": "many""#,
    );
    let retrieved = run(&requirement, vec![row(day("2026-03-01"), "cut")]);
    assert_eq!(
        Value::Unknown(UnknownReason::UncertainCurrency),
        retrieved.value
    );
}

#[test]
fn an_absent_anchor_is_left_out_when_a_window_reads_it() {
    let requirement = hba1c(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}}, "cardinality": "many""#,
    );
    let retrieved = run(&requirement, vec![row(Anchor::Absent, "no-context")]);
    assert_eq!(Value::Many(Vec::new()), retrieved.value);
    assert_eq!(
        vec![(ExclusionReason::AnchorAbsent, 1)],
        retrieved.exclusions.counts()
    );
}

#[test]
fn an_absent_anchor_is_kept_when_nothing_reads_it() {
    let requirement = hba1c(r#", "cardinality": "many""#);
    let retrieved = run(&requirement, vec![row(Anchor::Absent, "no-context")]);
    assert_eq!(vec!["no-context"], versions(&retrieved.value));
}

#[test]
fn an_absent_anchor_is_left_out_under_reduction_latest() {
    let requirement = hba1c(r#", "cardinality": "one", "reduction": "latest""#);
    let retrieved = run(
        &requirement,
        vec![row(Anchor::Absent, "no-context"), row(at(NOW), "anchored")],
    );
    assert_eq!(vec!["anchored"], versions(&retrieved.value));
    assert_eq!(
        vec![(ExclusionReason::AnchorAbsent, 1)],
        retrieved.exclusions.counts()
    );
}

#[test]
fn the_selection_verdicts_leave_rows_out_by_reason() {
    let requirement = hba1c(r#", "selection": ["result.magnitude > 0"], "cardinality": "many""#);
    let mut absent = row(at(NOW), "absent");
    absent.selection = Selection::ElementAbsent;
    let mut not_selected = row(at(NOW), "not-selected");
    not_selected.selection = Selection::NotSelected;
    let retrieved = run(
        &requirement,
        vec![absent, not_selected, row(at(NOW), "kept")],
    );
    assert_eq!(vec!["kept"], versions(&retrieved.value));
    assert_eq!(
        vec![
            (ExclusionReason::SelectionElementAbsent, 1),
            (ExclusionReason::NotSelected, 1)
        ],
        retrieved.exclusions.counts()
    );
}

#[test]
fn an_unknown_selection_makes_the_value_unknown() {
    let requirement = hba1c(r#", "selection": ["result.magnitude > 0"], "cardinality": "many""#);
    let mut unknown = row(at(NOW), "unknown");
    unknown.selection = Selection::Unknown;
    let retrieved = run(&requirement, vec![row(at(NOW), "kept"), unknown]);
    assert_eq!(
        Value::Unknown(UnknownReason::UncertainSelection),
        retrieved.value
    );
}

#[test]
fn an_uncertain_window_is_named_before_an_uncertain_selection() {
    let requirement = hba1c(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}},
           "selection": ["result.magnitude > 0"], "cardinality": "many""#,
    );
    let mut unknown = row(at(NOW), "unknown");
    unknown.selection = Selection::Unknown;
    let retrieved = run(&requirement, vec![unknown, row(day("2025-12-31"), "cut")]);
    assert_eq!(
        Value::Unknown(UnknownReason::UncertainWindow),
        retrieved.value
    );
}

#[test]
fn a_row_a_later_step_leaves_out_carries_no_uncertainty() {
    let requirement = hba1c(
        r#", "window": {"_type": "TIME_WINDOW", "start_offset": {"_type": "Iso8601_duration", "value": "-P90D"}},
           "selection": ["result.magnitude > 0"], "cardinality": "many""#,
    );
    let mut cut = row(day("2025-12-31"), "cut");
    cut.selection = Selection::NotSelected;
    let retrieved = run(&requirement, vec![cut, row(at(NOW), "kept")]);
    assert_eq!(vec!["kept"], versions(&retrieved.value));
}

#[test]
fn the_order_keys_put_an_absent_key_last_in_either_direction() {
    for descending in [false, true] {
        let requirement = hba1c(&format!(
            r#", "order": [{{"_type": "ORDER_KEY", "element": "result",
                "descending": {descending}}}], "cardinality": "many""#
        ));
        let mut low = row(at(NOW), "low");
        low.keys = vec![Some(5)];
        let mut high = row(at(NOW), "high");
        high.keys = vec![Some(9)];
        let absent = row(at(NOW), "absent");
        let retrieved = run(&requirement, vec![absent, high, low]);
        let expected = if descending {
            vec!["high", "low", "absent"]
        } else {
            vec!["low", "high", "absent"]
        };
        assert_eq!(
            expected,
            versions(&retrieved.value),
            "descending {descending}"
        );
    }
}

#[test]
fn the_fixed_tie_breaks_follow_the_anchor_then_version_entry_and_event() {
    let requirement = hba1c(r#", "cardinality": "many""#);
    let mut event_two = row(at("2026-03-01T08:00:00Z"), "b");
    event_two.event_position = 2;
    let mut event_one = row(at("2026-03-01T08:00:00Z"), "b");
    event_one.event_position = 1;
    let mut entry_one = row(at("2026-03-01T08:00:00Z"), "b");
    entry_one.entry_position = 1;
    entry_one.event_position = 0;
    let rows = vec![
        entry_one,
        row(at("2026-03-01T08:00:00Z"), "c"),
        event_two,
        row(at("2026-03-02T08:00:00Z"), "z-newest"),
        event_one,
        row(at("2026-03-01T08:00:00Z"), "a"),
    ];
    let Value::Many(rows) = run(&requirement, rows).value else {
        panic!("cardinality many gives a list");
    };
    let order: Vec<(&str, u32, u32)> = rows
        .iter()
        .map(|row| (row.version.as_str(), row.entry_position, row.event_position))
        .collect();
    assert_eq!(
        vec![
            ("z-newest", 0, 0),
            ("a", 0, 0),
            ("b", 0, 1),
            ("b", 0, 2),
            ("b", 1, 0),
            ("c", 0, 0)
        ],
        order
    );
}

#[test]
fn reduction_latest_keeps_the_greatest_anchor() {
    let requirement = hba1c(r#", "cardinality": "one", "reduction": "latest""#);
    let retrieved = run(
        &requirement,
        vec![
            row(at("2026-01-01T08:00:00Z"), "old"),
            row(at("2026-03-01T08:00:00Z"), "new"),
        ],
    );
    assert_eq!(vec!["new"], versions(&retrieved.value));
}

#[test]
fn reduction_earliest_keeps_the_least_anchor() {
    let requirement = hba1c(r#", "cardinality": "one", "reduction": "earliest""#);
    let retrieved = run(
        &requirement,
        vec![
            row(at("2026-03-01T08:00:00Z"), "new"),
            row(at("2026-01-01T08:00:00Z"), "old"),
        ],
    );
    assert_eq!(vec!["old"], versions(&retrieved.value));
}

#[test]
fn a_reduction_tie_falls_to_the_order() {
    let requirement = hba1c(r#", "cardinality": "one", "reduction": "latest""#);
    let retrieved = run(
        &requirement,
        vec![
            row(at("2026-03-01T08:00:00Z"), "b"),
            row(at("2026-03-01T08:00:00Z"), "a"),
        ],
    );
    assert_eq!(vec!["a"], versions(&retrieved.value));
}

#[test]
fn reduction_first_keeps_the_first_in_order() {
    let requirement = hba1c(
        r#", "order": [{"_type": "ORDER_KEY", "element": "result", "descending": true}],
           "cardinality": "one", "reduction": "first""#,
    );
    let mut low = row(at("2026-03-01T08:00:00Z"), "low");
    low.keys = vec![Some(5)];
    let mut high = row(at("2026-01-01T08:00:00Z"), "high");
    high.keys = vec![Some(9)];
    let retrieved = run(&requirement, vec![low, high]);
    assert_eq!(vec!["high"], versions(&retrieved.value));
}

#[test]
fn cardinality_one_with_no_row_is_absent() {
    let requirement = hba1c(r#", "cardinality": "one""#);
    assert_eq!(Value::Absent, run(&requirement, Vec::new()).value);
}

#[test]
fn cardinality_one_with_one_row_is_that_row() {
    let requirement = hba1c(r#", "cardinality": "one""#);
    let retrieved = run(&requirement, vec![row(at(NOW), "only")]);
    assert!(
        matches!(retrieved.value, Value::One(_)),
        "{:?}",
        retrieved.value
    );
    assert_eq!(vec!["only"], versions(&retrieved.value));
}

#[test]
fn cardinality_one_with_several_rows_is_ambiguous() {
    let requirement = hba1c(r#", "cardinality": "one""#);
    let retrieved = run(
        &requirement,
        vec![row(at(NOW), "first"), row(at(NOW), "second")],
    );
    assert_eq!(Value::Unknown(UnknownReason::Ambiguous), retrieved.value);
}

#[test]
fn cardinality_many_with_no_row_is_the_empty_list() {
    let requirement = hba1c(r#", "cardinality": "many""#);
    assert_eq!(Value::Many(Vec::new()), run(&requirement, Vec::new()).value);
}

// NOTE: CDS 3.0.0 draft master06, "Cardinality and reduction": an entry in a version that is not complete makes a value with no row unknown, with either cardinality.
#[test]
fn an_entry_passed_over_makes_a_value_with_no_row_unknown() {
    let passed = [
        PassedOver {
            unfinished: 1,
            ..PassedOver::default()
        },
        PassedOver {
            inactive: 1,
            ..PassedOver::default()
        },
    ];
    for cardinality in [r#", "cardinality": "one""#, r#", "cardinality": "many""#] {
        for passed in passed {
            assert_eq!(
                Value::Unknown(UnknownReason::Other(ONLY_UNFINISHED.to_owned())),
                run(&hba1c(cardinality), Vec::new())
                    .with_passed_over(passed)
                    .value,
                "{cardinality} {passed:?}"
            );
        }
    }
}

#[test]
fn a_date_anchor_covers_its_whole_day_in_the_zone() {
    let Anchor::Covered { earliest, latest } = day("2026-03-29") else {
        panic!("a date is covered");
    };
    assert_eq!(
        "2026-03-28T23:00:00Z".parse::<Timestamp>().unwrap(),
        earliest
    );
    assert_eq!(
        "2026-03-29T21:59:59.999999999Z"
            .parse::<Timestamp>()
            .unwrap(),
        latest
    );
}

#[test]
fn a_row_renders_no_value_in_debug() {
    let mut keyed = row(at(NOW), "v1");
    keyed.keys = vec![Some(123_456)];
    let rendered = format!("{keyed:?}");
    assert!(!rendered.contains("123456"), "{rendered}");
    assert!(!rendered.contains("v1"), "{rendered}");
}
