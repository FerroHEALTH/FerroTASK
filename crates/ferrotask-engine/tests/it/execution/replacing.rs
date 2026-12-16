// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::*;

fn request<'a>(
    old: &'a WorkPlanExecution,
    tasks: &'a [OpenTask<'a>],
    definition: &'a WorkPlan,
    caller: &'a Caller,
    at: &'a Iso8601DateTime,
) -> Replace<'a> {
    Replace {
        old,
        plans: &[],
        tasks,
        definition,
        parameters: &[],
        loaded: Loaded::Usable,
        concept: Concept::Same,
        manifest: None,
        modules: None,
        uid: uid(710),
        history_head: uid(711),
        act: Act {
            caller,
            at,
            reason: None,
        },
    }
}

/// The newer version, with the parameters `crate::phase::plain` declares.
fn declaring() -> WorkPlan {
    let mut plan = crate::phase::plain();
    plan.definition_id = DefinitionId {
        value: NEWER.to_owned(),
    };
    plan
}

/// The newer version, declaring no parameter.
fn newer() -> WorkPlan {
    WorkPlan {
        context: None,
        ..declaring()
    }
}

#[test]
fn replace_abandons_the_old_execution_and_names_the_new() {
    let old = execution(ExecutionStatus::Active);
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    let replaced = replace(&request(&old, &[], &definition, &caller, &at), &mut || {
        uid(1)
    })
    .unwrap();
    assert_eq!(ExecutionStatus::Abandoned, replaced.old.execution.status);
    assert_eq!(Some(uid(710)), replaced.old.execution.replaced_by);
    let event = json(replaced.old.events.last().unwrap());
    assert_eq!(uid_json(&uid(700)), event["target"]);
    assert_eq!(uid_json(&uid(710)), event["change"]["replaced_by"]);
}

#[test]
fn the_new_execution_starts_planned_for_the_same_subject_naming_the_old() {
    let old = execution(ExecutionStatus::Active);
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    let replaced = replace(&request(&old, &[], &definition, &caller, &at), &mut || {
        uid(1)
    })
    .unwrap();
    let new = &replaced.new;
    assert_eq!(uid(710), new.uid);
    assert_eq!(definition.definition_id, new.definition);
    assert_eq!(ExecutionStatus::Planned, new.status);
    assert_eq!(Some(uid(700)), new.replaces);
    assert_eq!((&old.subject, &old.ehr_id), (&new.subject, &new.ehr_id));
    assert_eq!(old.time_zone, new.time_zone);
    assert_eq!(uid(711), new.history_head);
    assert_eq!(None, new.activation_time);
    assert_eq!(1, replaced.created.len(), "no parameter, no value event");
    let created = json(&replaced.created[0]);
    assert_eq!(uid_json(&uid(710)), created["target"]);
    assert_eq!(uid_json(&uid(700)), created["change"]["replaces"]);
    assert_eq!("planned", created["change"]["status"]);
}

#[test]
fn the_old_executions_started_work_is_held_with_outcome_cancel() {
    let old = execution(ExecutionStatus::Active);
    let started = task(1, "give_fluids", TaskState::Underway);
    let tasks = [open(&started, Work::Person)];
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    let replaced = replace(
        &request(&old, &tasks, &definition, &caller, &at),
        &mut || uid(2),
    )
    .unwrap();
    assert_eq!(TaskTransition::Cancel, replaced.old.holds[0].outcome);
}

#[test]
fn a_definition_not_loaded_is_refused() {
    let old = execution(ExecutionStatus::Active);
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    let request = Replace {
        loaded: Loaded::No,
        ..request(&old, &[], &definition, &caller, &at)
    };
    assert_eq!(
        Err(ReplaceError::NotLoaded),
        replace(&request, &mut || uid(1))
    );
}

#[test]
fn a_definition_neither_published_nor_a_candidate_is_refused() {
    let old = execution(ExecutionStatus::Active);
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    let request = Replace {
        loaded: Loaded::NotUsable,
        ..request(&old, &[], &definition, &caller, &at)
    };
    assert_eq!(
        Err(ReplaceError::NotUsable),
        replace(&request, &mut || uid(1))
    );
}

#[test]
fn a_definition_of_another_concept_is_refused() {
    let old = execution(ExecutionStatus::Active);
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    let request = Replace {
        concept: Concept::Other,
        ..request(&old, &[], &definition, &caller, &at)
    };
    assert_eq!(
        Err(ReplaceError::ConceptDiffers),
        replace(&request, &mut || uid(1))
    );
}

#[test]
fn the_version_the_execution_runs_is_refused() {
    let old = execution(ExecutionStatus::Active);
    let definition = WorkPlan {
        definition_id: old.definition.clone(),
        ..newer()
    };
    let (caller, at) = (caller(Source::Performer), at());
    assert_eq!(
        Err(ReplaceError::SameVersion),
        replace(&request(&old, &[], &definition, &caller, &at), &mut || {
            uid(1)
        })
    );
}

#[test]
fn an_ended_execution_is_not_replaced() {
    let old = execution(ExecutionStatus::Completed);
    let (definition, caller, at) = (newer(), caller(Source::Performer), at());
    assert_eq!(
        Err(ReplaceError::End(EndError::Ended(
            ExecutionStatus::Completed
        ))),
        replace(&request(&old, &[], &definition, &caller, &at), &mut || {
            uid(1)
        })
    );
}
/// Replaces an active execution with `declaring ()`, supplying `parameters`.
fn replace_supplying(parameters: &[Supplied]) -> Result<Replaced, ReplaceError> {
    let old = execution(ExecutionStatus::Active);
    let (definition, caller, at) = (declaring(), caller(Source::Performer), at());
    replace(
        &Replace {
            parameters,
            ..request(&old, &[], &definition, &caller, &at)
        },
        &mut || uid(1),
    )
}

// NOTE: PROC 2.0.0 draft, "Running executions and new definition versions": the new execution starts from its beginning, so it takes its parameters as create_execution does.
#[test]
fn a_supplied_parameter_is_a_value_of_the_new_execution_and_a_set_event() {
    let replaced = replace_supplying(&[crate::phase::volume()]).unwrap();
    assert_eq!(
        vec![(
            crate::phase::volume().name,
            Some(Box::new(crate::phase::volume().value))
        )],
        replaced
            .values
            .iter()
            .map(|value| (value.variable.clone(), value.value.clone()))
            .collect::<Vec<_>>()
    );
    assert!(
        replaced
            .values
            .iter()
            .all(|value| value.work_plan_execution == uid(710)),
        "each value is the new execution's"
    );
    let event = json(&replaced.created[1]);
    assert_eq!(uid_json(&replaced.values[0].uid), event["target"]);
    assert_eq!("CONTEXT_VALUE", event["change"]["_type"]);
    assert_eq!("target_volume", event["change"]["variable"]);
    assert_eq!(None, event["change"].get("value"), "never the value");
    assert_eq!(2, replaced.created.len());
}

#[test]
fn an_optional_parameter_left_out_is_left_to_its_default() {
    let replaced = replace_supplying(&[crate::phase::volume()]).unwrap();
    assert_eq!(vec!["rate".to_owned()], replaced.defaults);
}

#[test]
fn a_missing_mandatory_parameter_is_refused() {
    assert_eq!(
        Err(ReplaceError::Parameter(CreateError::Missing(
            "target_volume".to_owned()
        ))),
        replace_supplying(&[])
    );
}

#[test]
fn an_ill_typed_parameter_is_refused() {
    let parameters = [Supplied {
        r#type: "String".to_owned(),
        ..crate::phase::volume()
    }];
    assert_eq!(
        Err(ReplaceError::Parameter(CreateError::IllTyped {
            name: "target_volume".to_owned(),
            expected: "Integer".to_owned(),
            found: "String".to_owned(),
        })),
        replace_supplying(&parameters)
    );
}

#[test]
fn an_undeclared_parameter_is_refused() {
    let parameters = [
        crate::phase::volume(),
        Supplied {
            name: "flow".to_owned(),
            ..crate::phase::volume()
        },
    ];
    assert_eq!(
        Err(ReplaceError::Parameter(CreateError::Unknown(
            "flow".to_owned()
        ))),
        replace_supplying(&parameters)
    );
}

#[test]
fn a_parameter_supplied_twice_is_refused() {
    let parameters = [crate::phase::volume(), crate::phase::volume()];
    assert_eq!(
        Err(ReplaceError::Parameter(CreateError::Twice(
            "target_volume".to_owned()
        ))),
        replace_supplying(&parameters)
    );
}
