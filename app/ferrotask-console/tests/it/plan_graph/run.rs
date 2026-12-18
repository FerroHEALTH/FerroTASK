// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Run mode: an execution of the work plan drawn over it on the
//! execution's page, with the run marks of the PROC 2.0.0 draft's appendix
//! "Visual notation", "Run marks": the nine states, "not reached",
//! overdue, proposals, holds and repeated items by place.

use ferrotask_operator_api::execution::{
    Hold, ItemExecution, ItemKind, Proposal, TaskPlanExecution, WorkPlanExecution,
};
use ferrotask_operator_api::settings::schema::ArtefactKind;

use super::{EXECUTION, WORK_PLAN, definition, described, execution_page};

/// The uid of the admission plan's execution.
const PLAN_EXECUTION: &str = "5b0e1c7a-0000-4000-8000-0000000c0002";

/// One item execution of the admission plan.
fn item(kind: ItemKind, id: &str, number: i32, state: &str) -> ItemExecution {
    ItemExecution {
        kind,
        uid: format!("synthetic-{id}-{number}"),
        plan_execution: String::from(PLAN_EXECUTION),
        item_id: String::from(id),
        execution_number: number,
        iteration: None,
        parent: None,
        retry_of: None,
        started_execution: None,
        state: String::from(state),
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        priority: None,
        chosen_branch: None,
        added_items: Vec::new(),
    }
}

/// One task execution of the admission plan.
fn task(id: &str, number: i32, state: &str) -> ItemExecution {
    item(ItemKind::TaskExecution, id, number, state)
}

/// An iteration of a repeated task.
fn pass(id: &str, number: i32, state: &str) -> ItemExecution {
    ItemExecution {
        iteration: Some(number),
        ..task(id, number, state)
    }
}

/// A proposal on the item execution `target` in `state`.
fn proposal(target: &str, state: &str) -> Proposal {
    Proposal {
        uid: format!("synthetic-proposal-{target}"),
        work_plan_execution: String::from(EXECUTION),
        target: target.to_owned(),
        kind: String::from("enable"),
        transition: None,
        state: state.to_owned(),
        created_time: String::from("2026-03-01T08:30:00Z"),
        decided_time: None,
    }
}

/// An open hold on the task execution `target` until `until`.
fn hold(target: &str, until: Option<&str>) -> Hold {
    Hold {
        uid: format!("synthetic-hold-{target}"),
        work_plan_execution: String::from(EXECUTION),
        task_execution: target.to_owned(),
        cause: String::from("exit"),
        outcome: String::from("cancel"),
        hold_until: until.map(str::to_owned),
        state: String::from("open"),
        created_time: String::from("2026-03-01T09:00:00Z"),
        ended_time: None,
    }
}

/// An execution of the admission plan with an item in each of the nine
/// states: the first task available and overdue on its third pass with a
/// pending proposal, the cultures retried and held, the choice gone down
/// its default branch with the last of three instances planned, and the
/// discretionary item and the fluids plan not reached.
pub(super) fn execution() -> WorkPlanExecution {
    let mut record = pass("record", 3, "available");
    record.due_time = Some(String::from("2026-03-01T09:00:00Z"));
    let mut choice = item(ItemKind::GroupExecution, "result", 1, "completed");
    choice.chosen_branch = Some(String::from("low"));
    WorkPlanExecution {
        uid: String::from(EXECUTION),
        definition: String::from(WORK_PLAN),
        replaces: None,
        replaced_by: None,
        status: String::from("active"),
        created_time: String::from("2026-03-01T08:00:00Z"),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        plans: vec![TaskPlanExecution {
            uid: String::from(PLAN_EXECUTION),
            work_plan_execution: String::from(EXECUTION),
            plan_id: String::from("admission"),
            execution_number: 1,
            started_by: None,
            status: String::from("active"),
            start_time: None,
            end_time: None,
        }],
        items: vec![
            item(ItemKind::GroupExecution, "steps", 1, "underway"),
            record,
            item(ItemKind::GroupExecution, "checks", 1, "suspended"),
            task("cultures", 1, "failed"),
            task("cultures", 2, "underway"),
            task("lactate", 1, "entered_in_error"),
            task("order", 1, "completed"),
            choice,
            pass("reassess", 1, "completed"),
            pass("reassess", 2, "cancelled"),
            pass("reassess", 3, "planned"),
            task("notify", 1, "abandoned"),
            task("hand", 1, "cancelled"),
        ],
        proposals: vec![
            proposal("synthetic-record-3", "pending"),
            proposal("synthetic-order-1", "accepted"),
        ],
        holds: vec![hold("synthetic-cultures-2", Some("2026-03-01T10:15:00Z"))],
    }
}

/// The page of `execution` over the synthetic work plan.
async fn page(execution: &WorkPlanExecution) -> String {
    execution_page(
        execution,
        (200, described(ArtefactKind::Tp, &definition())),
        200,
    )
    .await
}

#[tokio::test]
async fn each_of_the_nine_states_is_drawn() {
    let body = page(&execution()).await;
    assert!(body.contains("fui-plangraph"), "the graph is drawn");
    for drawn in [
        "Sequential: steps. Underway.",
        "Task: Record vital signs. Available.",
        "Parallel: checks. Suspended.",
        "Task: cultures. Underway.",
        "Decision task: Evaluate the lactate. Entered in error.",
        "External request: Order imaging. Completed.",
        "Choice: result. Completed.",
        "Task: Reassess. Planned.",
        "System request: Notify the pharmacy. Abandoned.",
        "Hand-off: Hand off to the ward. Cancelled.",
    ] {
        assert!(body.contains(drawn), "{drawn} is drawn");
    }
}

#[tokio::test]
async fn a_failed_item_is_drawn_failed() {
    let mut failed = execution();
    failed
        .items
        .retain(|item| item.uid != "synthetic-cultures-2");
    let body = page(&failed).await;
    assert!(body.contains("Task: cultures. Failed."));
}

#[tokio::test]
async fn the_latest_execution_of_a_retried_item_gives_its_state() {
    let body = page(&execution()).await;
    assert!(body.contains("Task: cultures. Underway."));
    assert!(!body.contains("Task: cultures. Failed."));
}

#[tokio::test]
async fn an_item_with_no_execution_is_not_reached() {
    let body = page(&execution()).await;
    assert!(body.contains("Task: Ask about allergies. Not reached."));
    assert!(body.contains("Sequential: fluid_steps. Not reached."));
}

#[tokio::test]
async fn a_branch_not_chosen_is_not_reached_and_the_chosen_one_carries_no_mark() {
    let body = page(&execution()).await;
    assert!(body.contains("Branch: $lactate_high. Not reached."));
    assert!(body.contains("Sub-plan: Start fluids. Not reached."));
    assert!(body.contains("Branch: Otherwise."));
    assert!(!body.contains("Branch: Otherwise. Not reached."));
    for dropped in [". Chosen.", ". Not chosen."] {
        assert!(!body.contains(dropped), "{dropped} is not drawn");
    }
}

#[tokio::test]
async fn an_open_item_past_its_due_time_is_overdue() {
    let body = page(&execution()).await;
    assert!(body.contains("Due: PT1H after it is reached, overdue"));
}

#[tokio::test]
async fn an_ended_item_past_its_due_time_is_not_overdue() {
    let mut ended = execution();
    for item in &mut ended.items {
        if item.item_id == "record" {
            item.state = String::from("completed");
        }
    }
    let body = page(&ended).await;
    assert!(body.contains("Due: PT1H after it is reached"));
    assert!(!body.contains(", overdue"));
}

#[tokio::test]
async fn a_pending_proposal_waits_for_confirmation_and_a_decided_one_does_not() {
    let body = page(&execution()).await;
    assert!(body.contains("Task: Record vital signs. Available. Waits for confirmation."));
    assert!(!body.contains("Order imaging. Completed. Optional. Waits for confirmation"));
}

#[tokio::test]
async fn an_open_hold_says_until_when() {
    let body = page(&execution()).await;
    assert!(body.contains("Held until 2026-03-01T10:15:00Z"));
}

#[tokio::test]
async fn an_open_hold_with_no_end_waits_for_acknowledgement() {
    let mut held = execution();
    held.holds = vec![hold("synthetic-cultures-2", None)];
    let body = page(&held).await;
    assert!(body.contains("Held until acknowledged"));
}

#[tokio::test]
async fn an_ended_hold_is_not_drawn() {
    let mut ended = execution();
    for hold in &mut ended.holds {
        hold.state = String::from("ended");
    }
    let body = page(&ended).await;
    assert!(!body.contains("Held until"));
}

#[tokio::test]
async fn a_repeated_item_is_drawn_by_its_place() {
    let body = page(&execution()).await;
    assert!(body.contains("Repeats: every PT3H, 4 times, pass 3"));
    assert!(body.contains("Member 3 of 3"));
}

#[tokio::test]
async fn a_state_outside_the_nine_refuses_the_graph() {
    let mut unknown = execution();
    for item in &mut unknown.items {
        if item.item_id == "order" {
            item.state = String::from("synthetic_state");
        }
    }
    let body = page(&unknown).await;
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(
        body.contains(
            "the execution holds a state or a time the Task Planning draft does not define"
        )
    );
    assert!(body.contains("Execution record"), "the execution is drawn");
}

#[tokio::test]
async fn a_refused_definition_read_draws_a_notice_and_the_execution() {
    let body = execution_page(&execution(), (403, String::new()), 200).await;
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(body.contains("The plan graph cannot be drawn"));
    assert!(body.contains("Execution record"), "the execution is drawn");
}

#[tokio::test]
async fn a_refused_load_report_read_draws_a_notice() {
    let body = execution_page(
        &execution(),
        (200, described(ArtefactKind::Tp, &definition())),
        403,
    )
    .await;
    assert!(!body.contains("fui-plangraph"), "no graph is drawn");
    assert!(body.contains("the work plan&#39;s load report could not be read"));
}

#[tokio::test]
async fn the_run_marks_draw_no_proposal_or_hold_identifier() {
    let body = page(&execution()).await;
    for hidden in ["synthetic-proposal-", "synthetic-hold-"] {
        assert!(!body.contains(hidden), "{hidden} is not drawn");
    }
}
