// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watched requirements of external variables, the refresh policy and
//! the currency of the newest entry read (PROC 2.0.0 draft, "Data
//! requirements and change detection").

use ferrotask_engine::cdr::{Column, Rows};
use ferrotask_engine::change::watch::{
    Occasion, Refresh, Staleness, WatchError, WatchSpec, newest, specs, stale_at, staleness,
};
use ferrotask_engine::retrieve::compile::{Fault, Reader};
use ferrotask_engine::retrieve::rows::Anchor;
use jiff::civil::date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_rm::Generation;

use super::amsterdam;
use super::templates::{READING, deployed};

/// A watched requirement over the readings, with `extra` members added.
fn requirement(extra: &str) -> String {
    format!(
        r#"{{"_type": "DATA_REQUIREMENT", "name": "readings",
            "archetype_id": "{READING}",
            "elements": [
              {{"_type": "ELEMENT_BINDING", "name": "systolic",
                "path": "/data[at0001]/events[at0002]/data[at0003]/items[at0004]/value",
                "rm_type": "DV_QUANTITY"}}
            ],
            "cardinality": "many"{extra}}}"#
    )
}

const QUERY: &str =
    r#"{"_type": "QUERY_CALL", "query_name": "eu.ferrotask::readings", "query_version": "1.0.0"}"#;
const SYSTEM: &str = r#"{"_type": "SYSTEM_CALL", "service": {"_type": "DV_URI", "value": "urn:ferrotask:test"}, "operation": "read"}"#;
const DECISION: &str = r#"{"_type": "DECISION_CALL", "service": {"_type": "DV_URI", "value": "urn:ferrotask:cds"}, "operation": "evaluate", "module": {"_type": "MODULE_ID", "value": "org.example::screen.v1.0.0"}}"#;

/// An external variable named `name` populated by `call`, with `members`.
fn external(name: &str, call: &str, members: &str) -> String {
    format!(
        r#"{{"_type": "EXTERNAL_VARIABLE", "name": "{name}", "type": "List<DV_QUANTITY>",
            "patient_derived": true, "populating_call": {call}, "output": "rows"{members}}}"#
    )
}

fn context(variables: &[String]) -> Vec<ContextVariable> {
    serde_json::from_str(&format!("[{}]", variables.join(","))).unwrap()
}

fn read(variables: &[String]) -> Result<Vec<WatchSpec>, WatchError> {
    specs(
        &context(variables),
        Generation::V1_2,
        &deployed(),
        "/context",
    )
}

fn watched(call: &str, refresh: &str) -> String {
    external(
        "pressure",
        call,
        &format!(
            r#", "refresh": "{refresh}", "data_requirements": [{}]"#,
            requirement("")
        ),
    )
}

#[test]
fn a_query_or_system_call_variable_with_requirements_is_watched_by_its_archetype() {
    let specs = read(&[watched(QUERY, "on_change"), watched(SYSTEM, "on_change")]).unwrap();
    assert_eq!(2, specs.len());
    for spec in &specs {
        assert_eq!("pressure", spec.variable());
        assert!(spec.is_watched());
        let [requirement] = spec.requirements() else {
            panic!("one requirement");
        };
        assert_eq!(Reader::Watch, requirement.reader());
        assert_eq!(READING, requirement.archetype_id());
    }
}

#[test]
fn a_decision_call_variable_and_one_without_requirements_have_no_watch() {
    let specs = read(&[
        watched(DECISION, "on_change"),
        external("plain", QUERY, r#", "refresh": "on_activation""#),
    ])
    .unwrap();
    assert!(specs.is_empty(), "{specs:?}");
}

#[test]
fn a_watched_requirement_that_sets_a_retrieve_member_is_refused_at_its_path() {
    let variable = external(
        "pressure",
        QUERY,
        &format!(
            r#", "refresh": "on_change", "data_requirements": [{}]"#,
            requirement(r#", "reduction": "latest""#)
        ),
    );
    let WatchError::Requirement(error) = read(&[variable]).unwrap_err() else {
        panic!("a requirement refusal");
    };
    assert_eq!("/context/0/data_requirements/0/reduction", error.path());
    assert_eq!(&Fault::NotWatched("reduction"), error.fault());
}

#[test]
fn a_variable_read_on_use_or_activation_is_not_watched() {
    let specs = read(&[watched(QUERY, "on_use"), watched(SYSTEM, "on_activation")]).unwrap();
    assert_eq!(
        vec![false, false],
        specs.iter().map(WatchSpec::is_watched).collect::<Vec<_>>()
    );
}

#[test]
fn a_negative_read_age_is_refused() {
    let variable = external(
        "pressure",
        QUERY,
        r#", "refresh": "on_use", "max_read_age": {"_type": "Iso8601_duration", "value": "-PT5M"}, "data_requirements": []"#,
    );
    assert_eq!(
        WatchError::MaxReadAgeNegative {
            path: "/context/0/max_read_age".to_owned()
        },
        read(&[variable]).unwrap_err()
    );
}

fn refresh(members: &str) -> Refresh {
    let variables: [ContextVariable; 1] = context(&[external("pressure", QUERY, members)])
        .try_into()
        .unwrap();
    let [ContextVariable::ExternalVariable(variable)] = variables else {
        panic!("one external variable");
    };
    Refresh::of(&variable, "/context/0").unwrap()
}

fn minutes_before(now: &ZonedDateTime, minutes: i64) -> ZonedDateTime {
    now.checked_sub(SignedDuration::from_mins(minutes)).unwrap()
}

#[test]
fn on_activation_reads_once_at_activation() {
    let policy = refresh(r#", "refresh": "on_activation""#);
    let now = amsterdam("2026-03-29T12:00:00Z");
    let read = minutes_before(&now, 60);
    assert!(policy.reads(Occasion::Activation, None, &now).unwrap());
    for occasion in [Occasion::Use, Occasion::Change] {
        assert!(
            !policy.reads(occasion, Some(&read), &now).unwrap(),
            "{occasion:?}"
        );
    }
}

#[test]
fn on_use_reads_again_only_once_the_read_reaches_its_max_read_age() {
    let policy = refresh(
        r#", "refresh": "on_use", "max_read_age": {"_type": "Iso8601_duration", "value": "PT10M"}"#,
    );
    let now = amsterdam("2026-03-29T12:00:00Z");
    assert!(
        !policy
            .reads(Occasion::Use, Some(&minutes_before(&now, 9)), &now)
            .unwrap(),
        "a read nine minutes old is younger than its max_read_age"
    );
    assert!(
        policy
            .reads(Occasion::Use, Some(&minutes_before(&now, 10)), &now)
            .unwrap()
    );
    assert!(
        !policy
            .reads(Occasion::Change, Some(&minutes_before(&now, 60)), &now)
            .unwrap()
    );
}

#[test]
fn on_use_without_a_max_read_age_reads_on_every_use() {
    let policy = refresh(r#", "refresh": "on_use""#);
    let now = amsterdam("2026-03-29T12:00:00Z");
    assert!(policy.reads(Occasion::Use, Some(&now), &now).unwrap());
}

#[test]
fn on_change_reads_on_a_matching_change_and_at_activation() {
    let policy = refresh(&format!(
        r#", "refresh": "on_change", "data_requirements": [{}]"#,
        requirement("")
    ));
    let now = amsterdam("2026-03-29T12:00:00Z");
    let read = minutes_before(&now, 1);
    assert!(policy.reads(Occasion::Change, Some(&read), &now).unwrap());
    assert!(
        policy
            .reads(Occasion::Activation, Some(&read), &now)
            .unwrap()
    );
    assert!(!policy.reads(Occasion::Use, Some(&read), &now).unwrap());
}

fn currency_spec(currency: &str) -> WatchSpec {
    let variable = external(
        "pressure",
        QUERY,
        &format!(
            r#", "refresh": "on_change", "data_requirements": [{}]"#,
            requirement(&format!(
                r#", "currency": {{"_type": "Iso8601_duration", "value": "{currency}"}}"#
            ))
        ),
    );
    read(&[variable]).unwrap().remove(0)
}

#[test]
fn the_newest_entry_is_stale_once_its_anchor_passes_the_currency() {
    let spec = currency_spec("P1D");
    let [requirement] = spec.requirements() else {
        panic!("one requirement");
    };
    let now = amsterdam("2026-03-29T12:00:00Z");
    let at = |hours: i64| {
        Anchor::instant(
            now.timestamp()
                .checked_sub(SignedDuration::from_hours(hours))
                .unwrap(),
        )
    };
    assert_eq!(
        Some(Staleness::Current),
        staleness(requirement, &at(23), &now).unwrap()
    );
    assert_eq!(
        Some(Staleness::Stale),
        staleness(requirement, &at(25), &now).unwrap()
    );
    assert_eq!(
        Some(Staleness::Stale),
        staleness(requirement, &Anchor::Absent, &now).unwrap(),
        "an entry with no anchor time is never current"
    );
}

#[test]
fn a_date_the_currency_limit_falls_in_is_uncertain() {
    let spec = currency_spec("P1D");
    let [requirement] = spec.requirements() else {
        panic!("one requirement");
    };
    let zone = TimeZone::get("Europe/Amsterdam").unwrap();
    let now = amsterdam("2026-03-29T12:00:00Z");
    let day = Anchor::date(date(2026, 3, 28), &zone).unwrap();
    assert_eq!(
        Some(Staleness::Uncertain),
        staleness(requirement, &day, &now).unwrap()
    );
}

#[test]
fn a_requirement_without_currency_has_no_staleness() {
    let specs = read(&[watched(QUERY, "on_change")]).unwrap();
    let now = amsterdam("2026-03-29T12:00:00Z");
    assert_eq!(
        None,
        staleness(&specs[0].requirements()[0], &Anchor::Absent, &now).unwrap()
    );
}

/// The rows of a watched requirement's compiled query, one per entry:
/// the composition's uid, its start time and the entry.
fn compiled_rows(entries: &[&str]) -> Rows {
    let cell = |json: &str| serde_json::value::RawValue::from_string(json.to_owned()).unwrap();
    Rows {
        columns: ["#0", "#1", "#2"]
            .map(|name| Column {
                name: name.to_owned(),
                path: None,
            })
            .to_vec(),
        rows: entries
            .iter()
            .map(|entry| {
                vec![
                    cell(r#""8e7f6a5b-1c2d-4e3f-9a8b-7c6d5e4f3a2b::ferrotask::1""#),
                    cell(r#"{"_type": "DV_DATE_TIME", "value": "2026-03-01T00:00:00Z"}"#),
                    cell(entry),
                ]
            })
            .collect(),
    }
}

/// A reading whose history holds one event at each of `times`, and one
/// event of another node.
fn reading(times: &[&str]) -> String {
    let events: Vec<String> = times
        .iter()
        .map(|time| {
            format!(
                r#"{{"_type": "POINT_EVENT", "archetype_node_id": "at0002",
                    "time": {{"_type": "DV_DATE_TIME", "value": "{time}"}}}}"#
            )
        })
        .chain([r#"{"_type": "POINT_EVENT", "archetype_node_id": "at0099",
            "time": {"_type": "DV_DATE_TIME", "value": "2026-03-29T11:00:00Z"}}"#
            .to_owned()])
        .collect();
    format!(
        r#"{{"_type": "OBSERVATION", "archetype_node_id": "{READING}",
            "data": {{"_type": "HISTORY", "archetype_node_id": "at0001",
              "origin": {{"_type": "DV_DATE_TIME", "value": "2026-03-01T00:00:00Z"}},
              "events": [{}]}}}}"#,
        events.join(",")
    )
}

// NOTE: CDS 3.0.0 draft master06 "Time window and anchor": a reading read per event is
// anchored on each event's time, and an entry whose anchor does not read is left out.
#[test]
fn the_newest_entry_is_the_latest_event_of_the_watched_node() {
    let spec = currency_spec("P1D");
    let [requirement] = spec.requirements() else {
        panic!("one requirement");
    };
    let zone = TimeZone::get("Europe/Amsterdam").unwrap();
    let rows = compiled_rows(&[
        &reading(&["2026-03-28T10:00:00Z", "2026-03-29T08:00:00+01:00"]),
        &reading(&["2026-03-27T10:00:00Z"]),
        &reading(&["no date"]),
    ]);
    let found = newest(requirement, &rows, &zone).expect("a newest entry");
    let at: Timestamp = "2026-03-29T07:00:00Z".parse().unwrap();
    assert_eq!(
        Anchor::instant(at),
        found,
        "the newest event of node at0002"
    );
    assert_eq!(
        Some("2026-03-30T07:00:00Z".parse().unwrap()),
        stale_at(requirement, &found, &zone).unwrap(),
        "stale a day after its anchor"
    );
    assert_eq!(None, newest(requirement, &compiled_rows(&[]), &zone));
    let unwatched = read(&[watched(QUERY, "on_change")]).unwrap();
    assert_eq!(
        None,
        stale_at(&unwatched[0].requirements()[0], &found, &zone).unwrap(),
        "no currency, never stale"
    );
}
