// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Updating a planned execution.

use super::*;
use ferrotask_engine::phase::{Update, UpdateError, update};
use openehr_proc::draft::proc_2_0::history::execution_updated_event::ExecutionUpdatedEvent;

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
    let [
        ExecutionEvent::ContextEvent(context),
        ExecutionEvent::ExecutionUpdatedEvent(changed),
    ] = updated.events.as_slice()
    else {
        panic!(
            "a CONTEXT_EVENT and an EXECUTION_UPDATED_EVENT: {:?}",
            updated.events
        );
    };
    assert_eq!(
        ("target_volume", &ContextEventKind::Set),
        (context.variable.as_str(), &context.kind),
        "a parameter is recorded as set, never its value"
    );
    let ExecutionUpdatedEvent {
        target,
        timeline_origin,
        based_on,
        encounter,
        ..
    } = changed;
    assert_eq!(
        (&execution.uid, Some(&origin()), None, None),
        (
            target,
            timeline_origin.as_deref(),
            based_on.as_ref(),
            encounter.as_ref()
        )
    );
    assert_eq!(vec![volume()], updated.values);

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
