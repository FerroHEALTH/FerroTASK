// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Work plan definitions written as canonical JSON and read onto the
//! `openehr-proc` model, with the deployment terms the tests run under.

use ferrotask_engine::gdl2::program::ContentHash;
use ferrotask_engine::plan::claim::{Claims, InactivityTime, Performer};
use ferrotask_engine::plan::instance::DeploymentTerms;
use ferrotask_engine::plan::timeline::CustomaryTimes;
use ferrotask_engine::plan::window::WindowLength;
use jiff::{SignedDuration, Timestamp};
use openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan;
use serde_json::from_str;

use super::{amsterdam, duration};

pub(super) fn text(value: &str) -> String {
    format!(r#"{{"_type": "DV_TEXT", "value": "{value}"}}"#)
}

/// A performable task with the extra members `fields`.
pub(super) fn task(node: &str, fields: &str) -> String {
    let separator = if fields.is_empty() { "" } else { ", " };
    format!(
        r#"{{"_type": "PERFORMABLE_TASK", "name": {}, "archetype_node_id": "{node}", "description": {},
        "action": {{"_type": "DEFINED_ACTION", "name": {}, "archetype_node_id": "at0900"}}{separator}{fields}}}"#,
        text("task"),
        text("a task"),
        text("act"),
    )
}

/// A `wait_spec` member waiting on one `TIMELINE_MOMENT`.
pub(super) fn moment_wait(offset: &str, origin: Option<i32>) -> String {
    let origin = origin.map_or(String::new(), |origin| {
        format!(r#", "timeline_origin": {origin}"#)
    });
    format!(
        r#""wait_spec": {{"_type": "TASK_WAIT", "events": [{{"_type": "TIMELINE_MOMENT", "name": {},
        "archetype_node_id": "at0800", "timeline_offset": {}{origin}}}]}}"#,
        text("moment"),
        duration(offset),
    )
}

/// A task group of `members` with the extra members `fields`.
pub(super) fn group(node: &str, members: &[String], fields: &str) -> String {
    let separator = if fields.is_empty() { "" } else { ", " };
    format!(
        r#"{{"_type": "TASK_GROUP", "name": {}, "archetype_node_id": "{node}", "description": {},
        "members": [{}]{separator}{fields}}}"#,
        text("group"),
        text("a group"),
        members.join(", "),
    )
}

/// A `repeat_spec` member: one or more iterations, `period` apart.
pub(super) fn unbounded_every(period: &str) -> String {
    format!(
        r#""repeat_spec": {{"_type": "TASK_REPEAT", "repeats": {{"_type": "Proper_interval", "lower": 1,
        "lower_included": true, "upper_included": false, "lower_unbounded": false,
        "upper_unbounded": true}}, "period": {}}}"#,
        duration(period),
    )
}

pub(super) fn work_plan(definition: &str) -> WorkPlan {
    work_plan_of(&[definition.to_owned()])
}

/// A work plan of one task plan per definition group in `definitions`.
pub(super) fn work_plan_of(definitions: &[String]) -> WorkPlan {
    let task_plans: Vec<String> = definitions
        .iter()
        .map(|definition| {
            format!(
                r#"{{"_type": "TASK_PLAN", "name": {}, "archetype_node_id": "openEHR-EHR-TASK_PLAN.test.v0",
                "description": {}, "definition": {definition}}}"#,
                text("task plan"),
                text("a task plan"),
            )
        })
        .collect();
    from_str(&format!(
        r#"{{"_type": "WORK_PLAN", "name": {}, "archetype_node_id": "openEHR-EHR-WORK_PLAN.test.v0",
        "original_language": {{"_type": "CODE_PHRASE",
            "terminology_id": {{"_type": "TERMINOLOGY_ID", "value": "ISO_639-1"}}, "code_string": "en"}},
        "plans": [], "calendar": {{"_type": "PLAN_CALENDAR"}}, "timeline": {{"_type": "PLAN_TIMELINE"}},
        "top_level_plans": [{}]}}"#,
        text("plan"),
        task_plans.join(", "),
    ))
    .unwrap()
}

pub(super) fn terms() -> DeploymentTerms {
    DeploymentTerms {
        window: WindowLength::default(),
        zone: amsterdam(),
        customary: CustomaryTimes::default(),
        global_timeout: SignedDuration::from_hours(24 * 30),
        inactivity: InactivityTime::new(SignedDuration::from_mins(30)).unwrap(),
    }
}

/// The first task plan claimed by its principal performer at `at`.
pub(super) fn claimed(at: Timestamp) -> Claims {
    let mut claims = Claims::default();
    claims
        .claim(0, Performer::new("nurse"), at, terms().inactivity)
        .unwrap();
    claims
}

pub(super) fn instant(at: &str) -> Timestamp {
    at.parse().unwrap()
}

pub(super) fn hash() -> ContentHash {
    ContentHash::of(b"the canonical bytes of the work plan")
}

pub(super) fn after(at: Timestamp, hours: i64) -> Timestamp {
    at.checked_add(SignedDuration::from_hours(hours)).unwrap()
}
