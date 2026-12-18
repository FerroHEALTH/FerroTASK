// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Design mode: the work plan drawn alone on its artefact's page, each mark
//! of the PROC 2.0.0 draft's appendix "Visual notation" from the
//! definition model, and the notice in the graph's place when the
//! definition holds a value the draft does not define.

use ferrotask_operator_api::settings::schema::ArtefactKind;
use serde_json::json;

use super::{
    CHOICE, OTHER, RECORD, TASK_DEFINITION, artefact_page, definition, described, edited, encoded,
    execution_page,
};

/// The notice of a definition holding a value the draft does not define.
const UNKNOWN_VALUE: &str = "the definition holds a value the Task Planning draft does not define";

/// Asserts that `body` draws the graph's notice `notice` and no graph.
fn refused(body: &str, notice: &str) {
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(body.contains(notice), "the notice says why");
}

#[tokio::test]
async fn every_plan_item_class_and_group_is_drawn_with_its_kind_and_label() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("fui-plangraph"), "the graph is drawn");
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Plans and plan items": a box's label is a
    // task's `description`, or the item's `id`.
    for node in [
        "Sequential: steps",
        "Task: Record vital signs",
        "Parallel: checks",
        "Task: cultures",
        "Decision task: Evaluate the lactate",
        "External request: Order imaging",
        "Task: Ask about allergies",
        "Choice: result",
        "Branch: $lactate_high",
        "Branch: Otherwise",
        "Sub-plan: Start fluids",
        "Task: Reassess",
        "System request: Notify the pharmacy",
        "Hand-off: Hand off to the ward",
        "Sequential: fluid_steps",
    ] {
        assert!(body.contains(node), "{node} is drawn");
    }
    assert!(
        !body.contains("Synthetic record"),
        "an item's name is not its label"
    );
}

#[tokio::test]
async fn a_plan_is_headed_by_its_id() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Start fluids in admission runs fluids."));
    assert!(
        !body.contains("Synthetic admission in"),
        "no plan is headed by its name"
    );
}

#[tokio::test]
async fn a_task_writes_the_concept_of_the_definition_it_refines() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Definition: record_signs"));
    assert!(
        body.contains(&format!("/definitions/{}", encoded(TASK_DEFINITION))),
        "the task links its definition's page"
    );
}

#[tokio::test]
async fn a_hand_off_to_another_work_plan_names_it_with_no_arrow() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains(&format!("Hands off to {OTHER}")));
    assert!(!body.contains("Hand off to the ward in admission hands off to"));
}

#[tokio::test]
async fn an_item_that_is_not_required_is_optional_and_an_offered_one_is_discretionary() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("External request: Order imaging. Optional."));
    assert!(body.contains("Task: Ask about allergies. Optional. Discretionary."));
    assert!(
        !body.contains("Task: Record vital signs. Optional"),
        "a required item carries no tag"
    );
}

#[tokio::test]
async fn a_parallel_group_draws_its_join() {
    let body = artefact_page(&definition()).await;
    assert!(
        body.contains("Parallel: checks. Join: 2 of 3."),
        "join_count of the members, discretionary items left out"
    );
}

#[tokio::test]
async fn a_parallel_group_with_no_join_joins_all() {
    let body = artefact_page(&edited("/plans/0/body/members/1/join", json!(null))).await;
    assert!(body.contains("Parallel: checks. Join: all."));
}

#[tokio::test]
async fn a_choice_draws_its_kind_and_whether_a_person_may_override_it() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Choice: result. By condition. Override."));
}

#[tokio::test]
async fn a_choice_a_person_may_not_override_carries_no_override_tag() {
    let body = artefact_page(&edited(&format!("{CHOICE}/override"), json!("prohibited"))).await;
    assert!(body.contains("Choice: result. By condition."));
    assert!(!body.contains("Choice: result. By condition. Override."));
}

#[tokio::test]
async fn a_start_draws_its_event_its_preconditions_its_related_timing_and_its_override() {
    let body = artefact_page(&definition()).await;
    for badge in [
        "Starts: after PT2H (duration)",
        "Starts: when $ready",
        "Starts: may start early",
        "Starts: PT30M to PT60M after cultures ends (related timing)",
    ] {
        assert!(body.contains(badge), "{badge} is drawn");
    }
}

#[tokio::test]
async fn a_timeout_draws_its_due_time_and_its_outcome() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Due: PT1H after it is reached"));
    assert!(body.contains("Timeout: PT1H after it is reached, then notify Ward nurse"));
}

#[tokio::test]
async fn a_dispatch_draws_its_callback_timeout() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Timeout: callback, PT4H after it is reached, then fail"));
}

#[tokio::test]
async fn an_interrupting_exit_draws_its_condition_its_outcome_and_its_hold() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Interrupting exit: when $stable, then completed, held PT15M"));
}

#[tokio::test]
async fn an_exit_on_an_event_with_no_outcome_cancels_and_does_not_interrupt() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Exit, not interrupting: Ward round (notification), then cancelled"));
}

#[tokio::test]
async fn a_repeat_draws_its_iterations_or_its_instances() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("Repeats: every PT3H, 4 times"));
    assert!(body.contains("Instances: $tubes instances, join 2 of $tubes"));
}

#[tokio::test]
async fn a_move_on_patient_data_draws_that_a_person_confirms_it() {
    let body = artefact_page(&definition()).await;
    assert!(body.contains("A person confirms: choice"));
    assert!(body.contains("A person confirms: priority, unless authorised"));
    assert!(
        !body.contains("A person confirms: start"),
        "a move on workflow facts carries no mark"
    );
}

#[tokio::test]
async fn a_definition_drawn_alone_carries_no_run_mark() {
    let body = artefact_page(&definition()).await;
    for mark in [
        ". Not reached.",
        ". Completed.",
        ". Waits for confirmation.",
        ". Held until",
    ] {
        assert!(!body.contains(mark), "{mark} is not drawn");
    }
}

#[tokio::test]
async fn an_unknown_group_ordering_refuses_the_graph() {
    // NOTE: PROC 2.0.0 draft, "TASK_GROUP class", `ordering`: `sequential` or `parallel`, and
    // "Serialisation": a definition the console cannot read is drawn as refused (#1329).
    let body = artefact_page(&edited(
        "/plans/0/body/members/1/ordering",
        json!("synthetic_ordering"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn an_unknown_join_refuses_the_graph() {
    let body = artefact_page(&edited(
        "/plans/0/body/members/1/join",
        json!("synthetic_join"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn an_unknown_choice_kind_refuses_the_graph() {
    let body = artefact_page(&edited(
        &format!("{CHOICE}/choice_kind"),
        json!("synthetic_kind"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn an_unknown_override_refuses_the_graph() {
    let body = artefact_page(&edited(
        &format!("{CHOICE}/override"),
        json!("synthetic_override"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn an_unknown_exit_outcome_refuses_the_graph() {
    let body = artefact_page(&edited(
        "/plans/0/body/members/1/members/0/exit/outcome",
        json!("synthetic_outcome"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn an_unknown_timeout_outcome_refuses_the_graph() {
    let body = artefact_page(&edited(
        &format!("{RECORD}/timeout/outcome"),
        json!("synthetic_outcome"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn an_unknown_temporal_relationship_refuses_the_graph() {
    let body = artefact_page(&edited(
        "/plans/0/body/members/3/start/related/0/relationship",
        json!("synthetic_relationship"),
    ))
    .await;
    refused(&body, UNKNOWN_VALUE);
}

#[tokio::test]
async fn a_definition_the_model_refuses_draws_a_notice() {
    let mut refused_definition = definition();
    if let Some(members) = refused_definition.as_object_mut() {
        members.insert(String::from("synthetic_member"), json!(true));
    }
    let body = artefact_page(&refused_definition).await;
    refused(
        &body,
        "the definition is not a work plan the Task Planning model reads",
    );
}

#[tokio::test]
async fn a_document_that_is_no_task_planning_artefact_draws_a_notice() {
    let body = execution_page(
        &super::run::execution(),
        (200, described(ArtefactKind::Cds, &definition())),
        200,
    )
    .await;
    refused(
        &body,
        "the definition is not a work plan the Task Planning model reads",
    );
}
