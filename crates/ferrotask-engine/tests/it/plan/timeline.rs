// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `TIMELINE_MOMENT` resolution (TP §6.9.2.1) read in the deployment's zone
//! (`docs/architecture.md` sections 7.5 and 25.3).

use ferrotask_engine::plan::timeline::{CustomaryTimes, Origins, TimelineError, resolve};
use jiff::Timestamp;
use jiff::civil::time;
use openehr_proc::v1_7::task_planning::definition::timeline_moment::TimelineMoment;
use serde_json::from_str;

use super::amsterdam;

fn moment(members: &str) -> TimelineMoment {
    let separator = if members.is_empty() { "" } else { ", " };
    from_str(&format!(
        r#"{{"_type": "TIMELINE_MOMENT", "name": {{"_type": "DV_TEXT", "value": "moment"}}, "archetype_node_id": "at0001"{separator}{members}}}"#
    ))
    .unwrap()
}

fn clock(at: &str) -> String {
    format!(r#"{{"_type": "CLOCK_TIME", "time": {{"_type": "Iso8601_time", "value": "{at}"}}}}"#)
}

fn offset(value: &str) -> String {
    format!(r#""timeline_offset": {}"#, super::duration(value))
}

fn fixed(at: &str) -> String {
    format!(r#""fixed_time": {}"#, clock(at))
}

fn instant(at: &str) -> Timestamp {
    at.parse().unwrap()
}

fn origins(work_plan: &str) -> Origins {
    Origins {
        work_plan: instant(work_plan),
        task_plan: instant(work_plan),
        inner_repeat: None,
        outer_repeat: None,
    }
}

fn resolved(members: &str, work_plan: &str) -> Result<Timestamp, String> {
    resolve(
        &moment(members),
        &origins(work_plan),
        &amsterdam(),
        &CustomaryTimes::default(),
    )
    .map_err(|error| error.to_string())
}

#[test]
fn an_offset_alone_is_the_origin_plus_the_offset() {
    assert_eq!(
        Ok(instant("2026-06-01T10:00:00Z")),
        resolved(&offset("PT2H"), "2026-06-01T08:00:00Z"),
        "two hours after the work plan's activation"
    );
}

#[test]
fn the_figure_of_section_6_9_2_1_offset_one_day_then_seven_thirty() {
    // NOTE: TP §6.9.2.1, the TIMELINE_MOMENT semantics figure: P1d then the first 07:30 after it.
    let members = format!("{}, {}", offset("P1D"), fixed("07:30:00"));
    assert_eq!(
        Ok(instant("2026-06-02T07:30:00+02:00")),
        resolved(&members, "2026-06-01T06:00:00+02:00"),
        "started before 07:30, the moment is 07:30 the next day"
    );
    assert_eq!(
        Ok(instant("2026-06-03T07:30:00+02:00")),
        resolved(&members, "2026-06-01T09:00:00+02:00"),
        "started after 07:30, the offset ends past 07:30 and the moment is the day after"
    );
}

#[test]
fn a_fixed_time_alone_is_its_first_occurrence_from_the_origin() {
    let members = fixed("07:30:00");
    assert_eq!(
        Ok(instant("2026-06-01T07:30:00+02:00")),
        resolved(&members, "2026-06-01T07:30:00+02:00"),
        "the origin itself is the first occurrence"
    );
    assert_eq!(
        Ok(instant("2026-06-02T07:30:00+02:00")),
        resolved(&members, "2026-06-01T07:31:00+02:00"),
        "a minute late, the next day's"
    );
}

#[test]
fn a_day_offset_moves_the_calendar_day_across_a_daylight_saving_change() {
    assert_eq!(
        Ok(instant("2026-03-29T08:00:00+02:00")),
        resolved(&offset("P1D"), "2026-03-28T08:00:00+01:00"),
        "one calendar day across the spring change is 23 hours"
    );
}

#[test]
fn a_local_time_in_the_spring_gap_moves_forward_by_the_gap() {
    // NOTE: docs/architecture.md section 25.3: 02:30 on a spring-forward night fires at 03:30.
    assert_eq!(
        Ok(instant("2026-03-29T03:30:00+02:00")),
        resolved(&fixed("02:30:00"), "2026-03-29T00:00:00+01:00"),
        "02:30 does not exist that night"
    );
}

#[test]
fn a_local_time_in_the_autumn_overlap_takes_its_first_occurrence() {
    assert_eq!(
        Ok(instant("2026-10-25T02:30:00+02:00")),
        resolved(&fixed("02:30:00"), "2026-10-25T00:00:00+02:00"),
        "02:30 happens twice; the first is in summer time"
    );
}

#[test]
fn a_customary_time_fires_at_the_start_of_its_interval() {
    let members = r#""fixed_time": {
        "_type": "CUSTOMARY_TIME",
        "time": {
            "_type": "DV_CODED_TEXT",
            "value": "morning",
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                "code_string": "at0010"
            }
        }
    }"#;
    let customary = CustomaryTimes::default().with("local", "at0010", time(7, 0, 0, 0));
    assert_eq!(
        Ok(instant("2026-06-02T07:00:00+02:00")),
        resolve(
            &moment(members),
            &origins("2026-06-01T12:00:00+02:00"),
            &amsterdam(),
            &customary,
        )
        .map_err(|error| error.to_string()),
        "morning starts at 07:00 in the deployment's table"
    );
    assert_eq!(
        Err(TimelineError::UnmappedCustomaryTime {
            terminology: "local".to_owned(),
            code: "at0010".to_owned(),
        }
        .to_string()),
        resolved(members, "2026-06-01T12:00:00+02:00"),
        "an unmapped term is refused"
    );
}

#[test]
fn a_moment_with_neither_attribute_is_refused() {
    assert_eq!(
        Err(TimelineError::NotMeaningful.to_string()),
        resolved("", "2026-06-01T08:00:00Z"),
        "TP §6.9.2.1: not considered meaningful"
    );
}

#[test]
fn a_repeat_origin_reads_the_iteration_entry_and_is_refused_unknown() {
    let members = format!(r#"{}, "timeline_origin": 2"#, offset("PT1H"));
    let mut known = origins("2026-06-01T08:00:00Z");
    known.inner_repeat = Some(instant("2026-06-05T08:00:00Z"));
    assert_eq!(
        Ok(instant("2026-06-05T09:00:00Z")),
        resolve(
            &moment(&members),
            &known,
            &amsterdam(),
            &CustomaryTimes::default()
        )
        .map_err(|error| error.to_string()),
        "an hour after the iteration's entry"
    );
    assert_eq!(
        Err(TimelineError::OriginUnknown {
            origin: "inner repeat section"
        }
        .to_string()),
        resolved(&members, "2026-06-01T08:00:00Z"),
        "no entry known yet"
    );
}

#[test]
fn a_negative_offset_and_a_zoned_clock_time_are_refused() {
    assert_eq!(
        Err(TimelineError::NegativeOffset("-PT1H".to_owned()).to_string()),
        resolved(&offset("-PT1H"), "2026-06-01T08:00:00Z"),
        "an offset never points before its origin"
    );
    assert_eq!(
        Err(TimelineError::ZonedClockTime("07:30:00Z".to_owned()).to_string()),
        resolved(&fixed("07:30:00Z"), "2026-06-01T08:00:00Z"),
        "a clock time is read in the deployment's zone"
    );
}
