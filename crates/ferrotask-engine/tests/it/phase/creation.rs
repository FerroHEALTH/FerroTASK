// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Creating an execution, with its refusals.

use super::*;

#[test]
fn create_makes_a_planned_execution_naming_its_definition() {
    let parameters = [volume()];
    let created = create_with(&plain(), &parameters, |_| {}).unwrap();
    let execution = &created.execution;
    assert_eq!(ExecutionStatus::Planned, execution.status);
    assert_eq!(plain().definition_id, execution.definition);
    assert_eq!(uid(702), execution.history_head);
    assert_eq!(Some(uid(701)), execution.ehr_id);
    assert_eq!("Europe/Amsterdam", execution.time_zone);
    assert_eq!(None, execution.activation_time);
    let event = crate::fixture::json(&created.events[0]);
    assert_eq!("RECORD_EVENT", event["_type"]);
    assert_eq!(crate::fixture::uid_json(&uid(700)), event["target"]);
    assert_eq!("planned", event["change"]["status"]);
    assert_eq!(None, event.get("cleared"), "a creation clears nothing");
    assert_eq!("performer", event["source"]);
}

#[test]
fn each_supplied_parameter_is_a_value_and_a_set_event_without_it() {
    let parameters = [volume()];
    let created = create_with(&plain(), &parameters, |_| {}).unwrap();
    assert_eq!(
        vec![(volume().name, Some(Box::new(volume().value)))],
        created
            .values
            .iter()
            .map(|value| (value.variable.clone(), value.value.clone()))
            .collect::<Vec<_>>()
    );
    let event = crate::fixture::json(&created.events[1]);
    assert_eq!("CONTEXT_VALUE", event["change"]["_type"]);
    assert_eq!("target_volume", event["change"]["variable"]);
    assert_eq!("present", event["change"]["state"]);
    assert_eq!(None, event["change"].get("value"), "never the value");
    assert_eq!(2, created.events.len());
}

#[test]
fn an_optional_parameter_left_out_takes_its_default() {
    let parameters = [volume()];
    let created = create_with(&plain(), &parameters, |_| {}).unwrap();
    assert_eq!(vec!["rate".to_owned()], created.defaults);
}

#[test]
fn a_missing_mandatory_parameter_is_refused() {
    assert_eq!(
        Err(CreateError::Missing("target_volume".to_owned())),
        create_with(&plain(), &[], |_| {})
    );
}

#[test]
fn an_ill_typed_parameter_is_refused() {
    let parameters = [Supplied {
        r#type: "String".to_owned(),
        ..volume()
    }];
    assert_eq!(
        Err(CreateError::IllTyped {
            name: "target_volume".to_owned(),
            expected: "Integer".to_owned(),
            found: "String".to_owned(),
        }),
        create_with(&plain(), &parameters, |_| {})
    );
}

#[test]
fn an_unknown_parameter_is_refused() {
    let parameters = [
        volume(),
        Supplied {
            name: "colour".to_owned(),
            ..volume()
        },
    ];
    assert_eq!(
        Err(CreateError::Unknown("colour".to_owned())),
        create_with(&plain(), &parameters, |_| {})
    );
}

#[test]
fn a_parameter_supplied_twice_is_refused() {
    let parameters = [volume(), volume()];
    assert_eq!(
        Err(CreateError::Twice("target_volume".to_owned())),
        create_with(&plain(), &parameters, |_| {})
    );
}

#[test]
fn a_definition_not_loaded_or_not_usable_is_refused() {
    let parameters = [volume()];
    assert_eq!(
        Err(CreateError::NotLoaded),
        create_with(&plain(), &parameters, |request| request.loaded = Loaded::No)
    );
    assert_eq!(
        Err(CreateError::NotUsable),
        create_with(&plain(), &parameters, |request| {
            request.loaded = Loaded::NotUsable;
        })
    );
}

#[test]
fn a_subject_of_another_kind_is_refused() {
    let parameters = [volume()];
    assert_eq!(
        Err(CreateError::SubjectKind {
            given: SubjectKind::Group,
            expected: SubjectKind::Individual,
        }),
        create_with(&plain(), &parameters, |request| {
            request.subject_kind = &SubjectKind::Group;
        })
    );
}

#[test]
fn an_individual_subject_without_an_ehr_is_refused() {
    let parameters = [volume()];
    assert_eq!(
        Err(CreateError::Ehr),
        create_with(&plain(), &parameters, |request| request.ehr_id = None)
    );
}

#[test]
fn a_halted_definition_creates_nothing() {
    let parameters = [volume()];
    let halts = Halts::none().with_artefact(HASH);
    assert_eq!(
        Err(CreateError::Halted(Halted::Artefact)),
        create_under(&halts, &plain(), &parameters, |_| {})
    );
    let global = Halts::global();
    assert_eq!(
        Err(CreateError::Halted(Halted::Global)),
        create_under(&global, &plain(), &parameters, |_| {})
    );
}
