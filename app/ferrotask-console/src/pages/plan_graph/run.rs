// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run marks of the PROC 2.0.0 draft's appendix "Visual notation",
//! "Run marks", from an execution's records: each item's state, "not
//! reached", overdue, a pending proposal, an open hold and a repeated
//! item's place. Only the fields section 12 lists are read.

use std::collections::{BTreeMap, BTreeSet};

use ferrohealth_ui::view::plan_graph::{BadgeRole, Hold, Member, PlanNode, RepeatKind, RunState};
use ferrotask_operator_api::execution::{ItemExecution, WorkPlanExecution};
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;

use super::{Run, Unreadable};

/// The run marks of one execution, by plan and item.
pub(super) struct Marks<'e> {
    /// The latest item execution, by the plan id and the item id.
    latest: BTreeMap<(&'e str, &'e str), &'e ItemExecution>,
    /// The iterations created in the latest plan execution, by the plan id
    /// and the item id.
    created: BTreeMap<(&'e str, &'e str), BTreeSet<i32>>,
    /// The item executions a pending proposal targets.
    proposed: BTreeSet<&'e str>,
    /// The open holds, by the task execution they hold.
    held: BTreeMap<&'e str, Option<&'e str>>,
    /// The instant the page is drawn at.
    now: jiff::Timestamp,
}

impl<'e> Marks<'e> {
    /// The run marks of `run`: for each item, the execution in the plan's
    /// latest execution with the highest execution number.
    ///
    /// # Errors
    ///
    /// [`Unreadable::Execution`] when a plan execution number is not one.
    // NOTE: PROC 2.0.0 draft, "REPEAT_SPEC class", "Iterations": each iteration takes the
    // next `execution_number`, so the highest is the latest.
    pub(super) fn of(run: Run<'e>) -> Result<Self, Unreadable> {
        let execution: &'e WorkPlanExecution = run.execution;
        let plans: BTreeMap<&str, (&str, i32)> = execution
            .plans
            .iter()
            .map(|plan| {
                (
                    plan.uid.as_str(),
                    (plan.plan_id.as_str(), plan.execution_number),
                )
            })
            .collect();
        let latest_plan: BTreeMap<&str, i32> =
            plans
                .values()
                .fold(BTreeMap::new(), |mut latest, (id, number)| {
                    let entry = latest.entry(*id).or_insert(*number);
                    *entry = (*entry).max(*number);
                    latest
                });
        let mut latest: BTreeMap<(&str, &str), (i32, &ItemExecution)> = BTreeMap::new();
        let mut created: BTreeMap<(&str, &str), BTreeSet<i32>> = BTreeMap::new();
        for item in &execution.items {
            let Some(&(plan, plan_number)) = plans.get(item.plan_execution.as_str()) else {
                return Err(Unreadable::Execution);
            };
            let key = (plan, item.item_id.as_str());
            if latest_plan.get(plan) == Some(&plan_number)
                && let Some(iteration) = item.iteration
            {
                created.entry(key).or_default().insert(iteration);
            }
            let entry = latest.entry(key).or_insert((plan_number, item));
            if (plan_number, item.execution_number) > (entry.0, entry.1.execution_number) {
                *entry = (plan_number, item);
            }
        }
        // NOTE: PROC 2.0.0 draft, "PROPOSAL class" and "HOLD class": a `pending` proposal and
        // an `open` hold are the ones the run marks draw.
        let proposed = execution
            .proposals
            .iter()
            .filter(|proposal| proposal.state == "pending")
            .map(|proposal| proposal.target.as_str())
            .collect();
        let held = execution
            .holds
            .iter()
            .filter(|hold| hold.state == "open")
            .map(|hold| (hold.task_execution.as_str(), hold.hold_until.as_deref()))
            .collect();
        Ok(Self {
            latest: latest
                .into_iter()
                .map(|(key, (_, item))| (key, item))
                .collect(),
            created,
            proposed,
            held,
            now: run.now,
        })
    }

    /// The latest execution of the item `item` of the plan `plan`.
    pub(super) fn latest(&self, plan: &str, item: &str) -> Option<&'e ItemExecution> {
        self.latest.get(&(plan, item)).copied()
    }

    /// Marks `node`, the item `item` of the plan `plan`, with its run
    /// marks.
    ///
    /// # Errors
    ///
    /// [`Unreadable::Execution`] when its state is none of the nine, or a
    /// time or an iteration does not read.
    pub(super) fn mark(
        &self,
        plan: &str,
        item: &str,
        node: &mut PlanNode,
    ) -> Result<(), Unreadable> {
        // NOTE: PROC 2.0.0 draft, "Visual notation", "Run marks": an item with no item
        // execution is drawn "not reached".
        let Some(execution) = self.latest(plan, item) else {
            node.state = Some(RunState::NotReached);
            return Ok(());
        };
        let state = run_state(&execution.state)?;
        node.state = Some(state);
        node.proposed = self.proposed.contains(execution.uid.as_str());
        node.hold = self.held.get(execution.uid.as_str()).map(|until| Hold {
            until: until.map(str::to_owned),
        });
        if overdue(state, execution, self.now)? {
            for badge in &mut node.badges {
                if let BadgeRole::Due { overdue } = &mut badge.role {
                    *overdue = true;
                }
            }
        }
        // NOTE: PROC 2.0.0 draft, "Visual notation", "Run marks", "Members by place only": an
        // iteration or instance is drawn by its `iteration` number, never by its focus.
        if let (Some(repeat), Some(iteration)) = (node.repeat.as_mut(), execution.iteration) {
            let place = u32::try_from(iteration).ok().ok_or(Unreadable::Execution)?;
            match repeat.kind {
                RepeatKind::Iterations => repeat.count = Some(place),
                RepeatKind::Instances => {
                    let made = self.created.get(&(plan, item)).map_or(0, BTreeSet::len);
                    let of = u32::try_from(made).ok().ok_or(Unreadable::Execution)?;
                    repeat.count = Some(of);
                    node.member = Some(Member { place, of });
                }
            }
        }
        Ok(())
    }
}

/// Whether `execution`, in `state`, is open past its `due_time` at `now`.
///
/// # Errors
///
/// [`Unreadable::Execution`] when its `due_time` is no instant.
// NOTE: PROC 2.0.0 draft, "Visual notation", "Run marks", "Overdue": while an item
// execution is open and the time is after its `due_time`.
pub(crate) fn overdue(
    state: RunState,
    execution: &ItemExecution,
    now: jiff::Timestamp,
) -> Result<bool, Unreadable> {
    let open = matches!(
        state,
        RunState::Planned | RunState::Available | RunState::Underway | RunState::Suspended
    );
    let Some(due) = execution.due_time.as_deref() else {
        return Ok(false);
    };
    let due: jiff::Timestamp = due.parse().ok().ok_or(Unreadable::Execution)?;
    Ok(open && now > due)
}

/// The run state of the wire state `state`.
///
/// # Errors
///
/// [`Unreadable::Execution`] for a state outside the nine.
// NOTE: PROC 2.0.0 draft, "Task lifecycle", "States": the nine states; any other refuses.
pub(crate) fn run_state(state: &str) -> Result<RunState, Unreadable> {
    Ok(match TaskState::from_wire(state) {
        TaskState::Planned => RunState::Planned,
        TaskState::Available => RunState::Available,
        TaskState::Underway => RunState::Underway,
        TaskState::Suspended => RunState::Suspended,
        TaskState::Completed => RunState::Completed,
        TaskState::Cancelled => RunState::Cancelled,
        TaskState::Abandoned => RunState::Abandoned,
        TaskState::Failed => RunState::Failed,
        TaskState::EnteredInError => RunState::EnteredInError,
        TaskState::Other(_) => return Err(Unreadable::Execution),
    })
}

#[cfg(test)]
mod tests {
    use super::{Marks, run_state};
    use crate::pages::plan_graph::{Run, Unreadable};
    use ferrohealth_ui::view::plan_graph::{Badge, BadgeRole, NodeKind, PlanNode, RunState};
    use ferrotask_operator_api::execution::{
        ItemExecution, ItemKind, TaskPlanExecution, WorkPlanExecution,
    };

    fn execution(state: &str, due: Option<&str>) -> WorkPlanExecution {
        WorkPlanExecution {
            uid: "synthetic-execution".into(),
            definition: "org.example::openEHR-PROC-WORK_PLAN.synthetic.v1.0.0".into(),
            replaces: None,
            replaced_by: None,
            status: "active".into(),
            created_time: "2026-03-01T08:00:00Z".into(),
            activation_time: None,
            timeline_origin: None,
            termination_time: None,
            plans: vec![TaskPlanExecution {
                uid: "synthetic-plan".into(),
                work_plan_execution: "synthetic-execution".into(),
                plan_id: "main".into(),
                execution_number: 1,
                started_by: None,
                status: "active".into(),
                start_time: None,
                end_time: None,
            }],
            items: vec![ItemExecution {
                kind: ItemKind::TaskExecution,
                uid: "synthetic-item".into(),
                plan_execution: "synthetic-plan".into(),
                item_id: "step".into(),
                execution_number: 1,
                iteration: None,
                parent: None,
                retry_of: None,
                started_execution: None,
                state: state.into(),
                available_time: None,
                earliest_start: None,
                due_time: due.map(Into::into),
                start_time: None,
                end_time: None,
                priority: None,
                chosen_branch: None,
                added_items: Vec::new(),
            }],
            proposals: Vec::new(),
            holds: Vec::new(),
        }
    }

    fn at(instant: &str) -> jiff::Timestamp {
        instant.parse().expect("a synthetic instant")
    }

    fn due_node() -> PlanNode {
        let mut node = PlanNode::new("step", NodeKind::Task, "step");
        node.badges.push(Badge::new(
            BadgeRole::Due { overdue: false },
            "PT1H after it is reached",
        ));
        node
    }

    fn marked(state: &str, due: Option<&str>, now: &str) -> Result<PlanNode, Unreadable> {
        let execution = execution(state, due);
        let marks = Marks::of(Run {
            execution: &execution,
            now: at(now),
        })?;
        let mut node = due_node();
        marks.mark("main", "step", &mut node)?;
        Ok(node)
    }

    fn overdue(node: &PlanNode) -> bool {
        node.badges
            .iter()
            .any(|badge| badge.role == BadgeRole::Due { overdue: true })
    }

    #[test]
    fn each_of_the_nine_states_reads() {
        for (wire, state) in [
            ("planned", RunState::Planned),
            ("available", RunState::Available),
            ("underway", RunState::Underway),
            ("suspended", RunState::Suspended),
            ("completed", RunState::Completed),
            ("cancelled", RunState::Cancelled),
            ("abandoned", RunState::Abandoned),
            ("failed", RunState::Failed),
            ("entered_in_error", RunState::EnteredInError),
        ] {
            assert_eq!(Ok(state), run_state(wire), "{wire}");
        }
    }

    #[test]
    fn a_state_outside_the_nine_is_refused() {
        assert_eq!(Err(Unreadable::Execution), run_state("synthetic_state"));
    }

    #[test]
    fn an_open_item_past_its_due_time_is_overdue() {
        let node = marked(
            "available",
            Some("2026-03-01T09:00:00Z"),
            "2026-03-01T09:00:01Z",
        )
        .expect("the execution reads");
        assert!(overdue(&node));
    }

    #[test]
    fn an_open_item_before_its_due_time_is_not_overdue() {
        let node = marked(
            "underway",
            Some("2026-03-01T09:00:00Z"),
            "2026-03-01T08:59:59Z",
        )
        .expect("the execution reads");
        assert!(!overdue(&node));
    }

    #[test]
    fn an_ended_item_past_its_due_time_is_not_overdue() {
        let node = marked(
            "completed",
            Some("2026-03-01T09:00:00Z"),
            "2026-03-01T10:00:00Z",
        )
        .expect("the execution reads");
        assert!(!overdue(&node));
    }

    #[test]
    fn a_due_time_that_does_not_read_is_refused() {
        assert_eq!(
            Err(Unreadable::Execution),
            marked("available", Some("synthetic"), "2026-03-01T10:00:00Z").map(|_| ())
        );
    }

    #[test]
    fn an_item_with_no_execution_is_not_reached() {
        let execution = execution("available", None);
        let marks = Marks::of(Run {
            execution: &execution,
            now: at("2026-03-01T10:00:00Z"),
        })
        .expect("the execution reads");
        let mut node = due_node();
        marks
            .mark("main", "another", &mut node)
            .expect("the execution reads");
        assert_eq!(Some(RunState::NotReached), node.state);
    }
}
