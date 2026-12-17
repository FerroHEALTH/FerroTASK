// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The origin an activation gives the execution's timeline.

use super::*;

/// `plain()` with an optional `surgery` parameter and the timeline
/// origin `expression`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn surgical(expression: &str) -> WorkPlan {
    let mut plan = serde_json::to_value(plain()).unwrap();
    plan["context"].as_array_mut().unwrap().push(json!({
        "_type": "PARAMETER_VARIABLE",
        "name": "surgery",
        "type": "Iso8601_date_time",
        "patient_derived": false,
        "is_mandatory": false
    }));
    plan["timeline_origin"] = json!({
        "_type": "CONTEXT_EXPRESSION",
        "expression": expression,
        "type": "Iso8601_date_time"
    });
    serde_json::from_value(plan).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test writes the supplied value as its JSON"
)]
fn surgery(value: &str) -> Supplied {
    Supplied {
        name: "surgery".to_owned(),
        r#type: "Iso8601_date_time".to_owned(),
        value: json!({"_type": "Iso8601_date_time", "value": value}),
    }
}

fn evaluated(plan: &WorkPlan, values: &[Supplied]) -> Result<Option<String>, OriginError> {
    origin(plan, &planned(), values).map(|origin| origin.map(|origin| origin.value))
}

#[test]
fn the_definitions_origin_is_evaluated_over_the_context_values() {
    let plan = surgical("surgery");
    let values = [volume(), surgery("2027-01-05T08:00:00Z")];
    let evaluated = origin(&plan, &planned(), &values).unwrap();
    assert_eq!(
        Some("2027-01-05T09:00:00+01:00"),
        evaluated.as_ref().map(|origin| origin.value.as_str()),
        "the instant, written in the execution's zone"
    );
    let activated = activated(&plan, &planned(), evaluated).unwrap();
    let timeline_origin = activated.execution.timeline_origin.unwrap();
    assert_ne!(at(), *timeline_origin, "the origin is no activation time");
    assert_eq!("2027-01-05T09:00:00+01:00", timeline_origin.value);
}

#[test]
fn a_date_and_time_with_no_offset_is_placed_in_the_executions_zone() {
    let plan = surgical("surgery");
    assert_eq!(
        Some("2027-07-05T08:00:00+02:00".to_owned()),
        evaluated(&plan, &[volume(), surgery("2027-07-05T08:00:00")]).unwrap()
    );
}

#[test]
fn a_definition_with_no_origin_evaluates_none() {
    assert_eq!(None, evaluated(&plain(), &[volume()]).unwrap());
}

#[test]
fn an_origin_set_before_activation_is_not_evaluated() {
    let execution = WorkPlanExecution {
        timeline_origin: Some(Box::new(Iso8601DateTime {
            value: "2027-01-06T08:00:00Z".to_owned(),
        })),
        ..planned()
    };
    let got = origin(&surgical("surgery"), &execution, &[volume()]);
    assert!(matches!(got, Ok(None)), "{got:?}");
}

#[test]
fn an_unknown_origin_is_refused() {
    let got = evaluated(&surgical("surgery"), &[volume()]);
    assert!(matches!(got, Err(OriginError::Unknown)), "{got:?}");
}

#[test]
fn a_value_that_is_no_instant_is_refused() {
    let got = evaluated(
        &surgical("surgery"),
        &[volume(), surgery("the morning of surgery")],
    );
    assert!(matches!(got, Err(OriginError::NotAnInstant)), "{got:?}");
}

#[test]
fn a_value_of_another_type_is_refused() {
    let got = evaluated(&surgical("target_volume"), &[volume()]);
    assert!(matches!(got, Err(OriginError::NotADateTime)), "{got:?}");
}

#[test]
fn a_date_time_supplied_as_a_plain_string_is_refused() {
    // NOTE: PROC 2.0.0 draft, "Serialisation": an `Iso8601_date_time` value is its typed object, never a bare string.
    let plain = Supplied {
        name: "surgery".to_owned(),
        r#type: "Iso8601_date_time".to_owned(),
        value: json!("2027-01-05T08:00:00Z"),
    };
    let got = evaluated(&surgical("surgery"), &[volume(), plain]);
    assert!(matches!(got, Err(OriginError::Evaluation(_))), "{got:?}");
}
