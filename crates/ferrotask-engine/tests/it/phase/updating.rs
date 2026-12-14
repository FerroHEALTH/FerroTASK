// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Updating a planned execution.

use super::*;
use ferrotask_engine::phase::{Update, UpdateError, update};

fn origin() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-05T08:00:00Z".to_owned(),
    }
}

fn updating<'a>(
    execution: &'a WorkPlanExecution,
    plan: &'a WorkPlan,
    parameters: &'a [Supplied],
    caller: &'a Caller,
    at: &'a Iso8601DateTime,
) -> Update<'a> {
    Update {
        execution,
        definition: plan,
        parameters,
        based_on: None,
        encounter: None,
        timeline_origin: Some(origin()),
        act: Act {
            caller,
            at,
            reason: None,
        },
    }
}

#[test]
fn a_planned_execution_takes_its_parameters_and_fields_each_recorded() {
    let (plan, execution, caller, at) = (plain(), planned(), caller(), at());
    let parameters = [volume()];
    let updated = update(&updating(&execution, &plan, &parameters, &caller, &at)).unwrap();
    assert_eq!(
        Some(Box::new(origin())),
        updated.execution.timeline_origin,
        "the record holds the new field"
    );
    let [context, changed] = updated.events.as_slice() else {
        panic!("a value's event and the execution's: {:?}", updated.events);
    };
    let context = crate::fixture::json(context);
    assert_eq!(
        ("target_volume", None),
        (
            context["change"]["variable"].as_str().unwrap(),
            context["change"].get("value")
        ),
        "a parameter is recorded as set, never its value"
    );
    let changed = crate::fixture::json(changed);
    assert_eq!(crate::fixture::uid_json(&execution.uid), changed["target"]);
    assert_eq!(
        serde_json::to_value(origin()).unwrap(),
        changed["change"]["timeline_origin"]
    );
    assert_eq!(None, changed["change"].get("based_on"));
    assert_eq!(None, changed["change"].get("encounter"));
    assert_eq!(
        vec![(volume().name, Some(Box::new(volume().value)))],
        updated
            .values
            .iter()
            .map(|value| (value.variable.clone(), value.value.clone()))
            .collect::<Vec<_>>()
    );

    let activated = activated(&plan, &updated.execution, None).unwrap();
    assert_eq!(
        Some(Box::new(origin())),
        activated.execution.timeline_origin,
        "activation keeps the origin set before it"
    );
}

#[test]
fn an_active_execution_or_an_empty_update_is_refused() {
    let (plan, caller, at) = (plain(), caller(), at());
    let active = activated(&plan, &planned(), None).unwrap().execution;
    assert_eq!(
        Err(UpdateError::NotPlanned(ExecutionStatus::Active)),
        update(&updating(&active, &plan, &[], &caller, &at))
    );
    let execution = planned();
    let mut nothing = updating(&execution, &plan, &[], &caller, &at);
    nothing.timeline_origin = None;
    assert_eq!(Err(UpdateError::Nothing), update(&nothing));
    let unknown = [Supplied {
        name: "rate_limit".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(1),
    }];
    assert_eq!(
        Err(UpdateError::Parameter(CreateError::Unknown(
            "rate_limit".to_owned()
        ))),
        update(&updating(&execution, &plan, &unknown, &caller, &at))
    );
}
