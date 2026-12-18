// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The banner an execution's page opens with: what in it is overdue or
//! failed (`docs/architecture.md` section 12).
//!
//! An item execution is overdue by the rule the run graph draws, and a
//! failed one needs attention until a retry answers it. The banner names
//! each by its plan item and execution number, never by a value.

use std::collections::BTreeSet;

use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::notice::{Announce, notice, notice_text};
use ferrohealth_ui::view::plan_graph::RunState;
use ferrotask_operator_api::execution::{ItemExecution, WorkPlanExecution};

use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::plan_graph::Unreadable;
use crate::pages::plan_graph::run::{overdue, run_state};

/// The id of the banner, which a link may name.
const BANNER: &str = "attention";

/// One thing in an execution that needs attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Concern<'e> {
    /// The execution itself is in `failed`.
    ExecutionFailed,
    /// The item execution is open past its `due_time`.
    Overdue(&'e ItemExecution),
    /// The item execution is in `failed` and no retry answers it.
    Failed(&'e ItemExecution),
}

/// The concerns of `execution` at `now`: the execution itself when it
/// failed, then each item execution overdue or failed with no retry, in the
/// order of its records.
///
/// # Errors
///
/// [`Unreadable::Execution`] when an item's state is none of the nine or
/// its `due_time` is no instant.
// NOTE: PROC 2.0.0 draft, "Retry": a retry is a new task execution whose `retry_of` names the
// failed one, so a failed execution some `retry_of` names has been answered.
pub(super) fn concerns(
    execution: &WorkPlanExecution,
    now: jiff::Timestamp,
) -> Result<Vec<Concern<'_>>, Unreadable> {
    let retried: BTreeSet<&str> = execution
        .items
        .iter()
        .filter_map(|item| item.retry_of.as_deref())
        .collect();
    let mut concerns = Vec::new();
    if execution.status == "failed" {
        concerns.push(Concern::ExecutionFailed);
    }
    for item in &execution.items {
        let state = run_state(&item.state)?;
        if overdue(state, item, now)? {
            concerns.push(Concern::Overdue(item));
        }
        if state == RunState::Failed && !retried.contains(item.uid.as_str()) {
            concerns.push(Concern::Failed(item));
        }
    }
    Ok(concerns)
}

/// Returns the banner of `execution` at `now`.
///
/// It is nothing when nothing in it is overdue or failed, a notice naming
/// each concern when something is, and a notice that says the records do
/// not read when they do not.
#[must_use]
pub(super) fn banner(locale: &Locale, execution: &WorkPlanExecution, now: jiff::Timestamp) -> Html {
    let concerns = match concerns(execution, now) {
        Ok(concerns) => concerns,
        Err(_unreadable) => {
            return notice_text(
                Tone::Bad,
                Announce::Status,
                tr(locale, Msg::AttentionUnreadable),
            );
        }
    };
    if concerns.is_empty() {
        return Html::empty();
    }
    // An overdue item is a warning; a failure is a fault.
    let tone = if concerns
        .iter()
        .all(|concern| matches!(concern, Concern::Overdue(_)))
    {
        Tone::Warn
    } else {
        Tone::Bad
    };
    let lines = Html::join(
        concerns
            .iter()
            .map(|concern| Html::raw(format!("<li>{}</li>", Html::text(words(locale, concern))))),
    );
    notice(
        tone,
        Announce::Status,
        Some(BANNER),
        Html::raw(format!(
            "<strong>{}</strong><ul>{lines}</ul>",
            Html::text(tr(locale, Msg::AttentionTitle))
        )),
    )
}

/// The words of one concern.
fn words(locale: &Locale, concern: &Concern<'_>) -> String {
    let item = |msg: Msg, item: &ItemExecution| {
        tr_with(
            locale,
            msg,
            &[
                ("item", item.item_id.clone().into()),
                ("number", item.execution_number.into()),
                ("due", item.due_time.clone().unwrap_or_default().into()),
            ],
        )
    };
    match concern {
        Concern::ExecutionFailed => tr(locale, Msg::AttentionExecutionFailed),
        Concern::Overdue(execution) => item(Msg::AttentionOverdue, execution),
        Concern::Failed(execution) => item(Msg::AttentionFailed, execution),
    }
}

#[cfg(test)]
mod tests {
    use super::{Concern, concerns};
    use crate::pages::plan_graph::Unreadable;
    use ferrotask_operator_api::execution::{ItemExecution, ItemKind, WorkPlanExecution};

    fn item(uid: &str, state: &str, due: Option<&str>) -> ItemExecution {
        ItemExecution {
            kind: ItemKind::TaskExecution,
            uid: uid.into(),
            plan_execution: "synthetic-plan".into(),
            item_id: "synthetic_step".into(),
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
        }
    }

    fn execution(status: &str, items: Vec<ItemExecution>) -> WorkPlanExecution {
        WorkPlanExecution {
            uid: "synthetic-execution".into(),
            definition: "org.example::openEHR-PROC-WORK_PLAN.synthetic.v1.0.0".into(),
            replaces: None,
            replaced_by: None,
            status: status.into(),
            created_time: "2026-03-01T08:00:00Z".into(),
            activation_time: None,
            timeline_origin: None,
            termination_time: None,
            plans: Vec::new(),
            items,
            proposals: Vec::new(),
            holds: Vec::new(),
        }
    }

    fn now() -> jiff::Timestamp {
        "2026-03-01T10:00:00Z".parse().expect("a synthetic instant")
    }

    #[test]
    fn an_open_item_past_its_due_time_is_overdue() {
        let run = execution(
            "active",
            vec![item(
                "synthetic-a",
                "available",
                Some("2026-03-01T09:00:00Z"),
            )],
        );
        let found = concerns(&run, now()).expect("the records read");
        assert_eq!(vec![Concern::Overdue(&run.items[0])], found);
    }

    #[test]
    fn an_item_before_its_due_time_or_ended_is_not_overdue() {
        let run = execution(
            "active",
            vec![
                item("synthetic-a", "underway", Some("2026-03-01T11:00:00Z")),
                item("synthetic-b", "completed", Some("2026-03-01T09:00:00Z")),
            ],
        );
        assert_eq!(Ok(Vec::new()), concerns(&run, now()));
    }

    #[test]
    fn a_failed_item_no_retry_answers_needs_attention() {
        let run = execution("active", vec![item("synthetic-a", "failed", None)]);
        let found = concerns(&run, now()).expect("the records read");
        assert_eq!(vec![Concern::Failed(&run.items[0])], found);
    }

    #[test]
    fn a_retried_failed_item_needs_no_attention() {
        let mut retry = item("synthetic-b", "planned", None);
        retry.retry_of = Some("synthetic-a".into());
        let run = execution("active", vec![item("synthetic-a", "failed", None), retry]);
        assert_eq!(Ok(Vec::new()), concerns(&run, now()));
    }

    #[test]
    fn a_failed_execution_needs_attention() {
        let run = execution("failed", Vec::new());
        assert_eq!(Ok(vec![Concern::ExecutionFailed]), concerns(&run, now()));
    }

    #[test]
    fn a_state_outside_the_nine_is_refused() {
        let run = execution("active", vec![item("synthetic-a", "synthetic_state", None)]);
        assert_eq!(Err(Unreadable::Execution), concerns(&run, now()));
    }

    #[test]
    fn a_due_time_that_is_no_instant_is_refused() {
        let run = execution(
            "active",
            vec![item("synthetic-a", "available", Some("synthetic-time"))],
        );
        assert_eq!(Err(Unreadable::Execution), concerns(&run, now()));
    }
}
