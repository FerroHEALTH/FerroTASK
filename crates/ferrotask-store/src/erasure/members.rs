// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The erased subject's members of group executions (`docs/architecture.md`
//! section 8.5, under GDPR Art 17).
//!
//! A group execution has no key of its own: each patient's items are sealed
//! under that patient's key. The erasure ends each such item that is still
//! open in `abandoned`, with a `TASK_TRANSITION_EVENT` in the clear whose
//! coded reason is `erased`, leaves its scope and every scope inside it and
//! disarms their timers, subscriptions and watches; every item of the
//! subject, ended or not, becomes a tombstone in the clear that keeps only
//! its place, its state and the reason, nothing personal. The rest of the
//! group runs on: an erased member counts as one that ended without
//! succeeding, which the group's aggregate state ignores when the member is
//! not required (PROC 2.0.0 draft, "Aggregate state"), and `serve`'s
//! scheduler runs the step after the move for each one it ended
//! (`erased_member`). The history keeps every row, those sealed under the
//! destroyed key as ciphertext, so the chain verifies. No specification
//! governs this: our own design.

use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::{
    TaskTransitionEvent, TaskTransitionEventData,
};
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ERASURE_CATEGORY, ErasureError};
use crate::history::{self, EventTarget};

/// The local code of the outcome an erased member ends with.
pub(super) const ERASED: &str = "erased";

/// A member's row as `erasing_members()` gives it: no personal data.
type MemberRow = (
    Uuid,
    Uuid,
    Uuid,
    bool,
    String,
    i32,
    Option<Uuid>,
    Option<Uuid>,
    String,
);

/// The coded outcome `erased`.
fn erased() -> Result<DvCodedText, ErasureError> {
    Ok(serde_json::from_value(serde_json::json!({
        "_type": "DV_CODED_TEXT", "value": ERASED,
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": ERASED}
    }))?)
}

/// Ends the erased subject's members of group executions inside
/// `connection`'s transaction, whose `ferrotask.erasing_key` names the
/// subject, and returns how many it ended.
///
/// # Errors
///
/// Returns [`ErasureError`] when a statement fails or a tombstone does not
/// encode.
pub(super) async fn end(connection: &mut PgConnection) -> Result<usize, ErasureError> {
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT item_execution_id, execution_id, plan_execution_id, is_group, item_id, \
         execution_number, parent, retry_of, state FROM erasing_members()",
    )
    .fetch_all(&mut *connection)
    .await?;
    let time: String = sqlx::query_scalar(
        "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
    )
    .fetch_one(&mut *connection)
    .await?;
    let time = Iso8601DateTime { value: time };
    let reason = erased()?;
    let mut ended = 0;
    for (id, execution_id, plan_execution, is_group, item_id, number, parent, retry_of, state) in
        rows
    {
        let from = TaskState::from_wire(&state);
        let open = matches!(
            from,
            TaskState::Planned | TaskState::Available | TaskState::Underway | TaskState::Suspended
        );
        let to = if open { TaskState::Abandoned } else { from.clone() };
        let left_at = if open {
            let (head, _) = history::append_event(
                connection,
                EventTarget {
                    instance_id: execution_id,
                    data_category: ERASURE_CATEGORY,
                    subject: None,
                },
                |sequence| {
                    ExecutionEvent::from(TaskTransitionEvent::from(TaskTransitionEventData {
                        sequence,
                        time: time.clone(),
                        source: EventSource::System,
                        actor: None,
                        reason: Some(Box::new(reason.clone())),
                        comment: None,
                        item_execution: id.into(),
                        item_id: item_id.clone(),
                        execution_number: number,
                        transition: Some(TaskTransition::Abandon),
                        from_state: Some(from.clone()),
                        to_state: TaskState::Abandoned,
                        entries: None,
                        proposal: None,
                    }))
                },
            )
            .await?;
            Some(head.seq)
        } else {
            None
        };
        let tombstone = tombstone(
            (id, plan_execution, is_group),
            (&item_id, number, parent, retry_of),
            &to,
            &time,
        )?;
        sqlx::query("SELECT tombstone_member($1, $2::jsonb, $3, $4)")
            .bind(id)
            .bind(serde_json::to_string(&tombstone)?)
            .bind(to.as_str())
            .bind(left_at)
            .execute(&mut *connection)
            .await?;
        if open {
            sqlx::query(
                "INSERT INTO erased_member (item_execution_id, execution_id) VALUES ($1, $2) \
                 ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(execution_id)
            .execute(&mut *connection)
            .await?;
            ended += 1;
        }
    }
    Ok(ended)
}

/// The tombstone of a member: its place, its state `to` and the outcome
/// `erased`, with no focus, EHR, owner, entries or other personal data.
fn tombstone(
    (id, plan_execution, is_group): (Uuid, Uuid, bool),
    (item_id, number, parent, retry_of): (&str, i32, Option<Uuid>, Option<Uuid>),
    to: &TaskState,
    time: &Iso8601DateTime,
) -> Result<ItemExecution, ErasureError> {
    let end_time = Some(Box::new(time.clone()));
    Ok(if is_group {
        ItemExecution::from(GroupExecution {
            uid: id.into(),
            plan_execution: plan_execution.into(),
            item_id: item_id.to_owned(),
            execution_number: number,
            iteration: None,
            parent: parent.map(Into::into),
            retry_of: retry_of.map(Into::into),
            discretionary: false,
            focus: None,
            ehr_id: None,
            state: to.clone(),
            available_time: None,
            earliest_start: None,
            due_time: None,
            start_time: None,
            end_time,
            chosen_branch: None,
            added_items: None,
        })
    } else {
        ItemExecution::from(TaskExecution {
            uid: id.into(),
            plan_execution: plan_execution.into(),
            item_id: item_id.to_owned(),
            execution_number: number,
            iteration: None,
            parent: parent.map(Into::into),
            retry_of: retry_of.map(Into::into),
            discretionary: false,
            focus: None,
            ehr_id: None,
            state: to.clone(),
            available_time: None,
            earliest_start: None,
            due_time: None,
            start_time: None,
            end_time,
            owner: None,
            business_status: Some(Box::new(erased()?)),
            priority: None,
            correlation_id: None,
            entries: None,
            reported_entries: None,
            decision_result: None,
            started_execution: None,
        })
    })
}
