// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The erased subject's members of group executions (`docs/architecture.md`
//! section 8.5, under GDPR Art 17).
//!
//! A group execution has no key of its own: each patient's items are sealed
//! under that patient's key. The erasure ends each such item that is still
//! open in `abandoned`, leaves its scope and every scope inside it and
//! disarms their timers, subscriptions and watches; every item of the
//! subject, ended or not, becomes a tombstone in the clear that keeps only
//! its place, its state and the reason, nothing personal. Its event, in the
//! clear with the coded reason `erased`, carries the whole tombstone and
//! clears every other attribute, so the history rebuilds the tombstone from
//! that event alone: a `TASK_TRANSITION_EVENT` for an open item, a
//! `RECORD_EVENT` for an ended one. The rest of the
//! group runs on: an erased member counts as one that ended without
//! succeeding, which the group's aggregate state ignores when the member is
//! not required (PROC 2.0.0 draft, "Aggregate state"), and `serve`'s
//! scheduler runs the step after the move for each one it ended
//! (`erased_member`). The history keeps every row, those sealed under the
//! destroyed key as ciphertext, so the chain verifies. No specification
//! governs this: our own design.

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::record_event::RecordEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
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
        let to = if open {
            TaskState::Abandoned
        } else {
            from.clone()
        };
        let tombstone = tombstone(
            (id, plan_execution, is_group),
            (&item_id, number, parent, retry_of),
            &to,
            &time,
        )?;
        let (change, cleared) = replacing(&tombstone, is_group)?;
        let (head, _) = history::append_event(
            connection,
            EventTarget {
                instance_id: execution_id,
                data_category: ERASURE_CATEGORY,
                subject: None,
            },
            |sequence| {
                // NOTE: PROC 2.0.0 draft, "History model", rule 5: the event carries the whole tombstone, so a reader rebuilds it from that event on.
                let reason = Some(Box::new(reason.clone()));
                let (change, cleared) = (Some(Box::new(change)), Some(cleared));
                if open {
                    ExecutionEvent::from(TaskTransitionEvent {
                        sequence,
                        time: time.clone(),
                        source: EventSource::System,
                        actor: None,
                        reason,
                        comment: None,
                        authorisation: None,
                        target: Some(id.into()),
                        change,
                        cleared,
                        transition: TaskTransition::Abandon,
                        proposal: None,
                    })
                } else {
                    ExecutionEvent::from(RecordEvent {
                        sequence,
                        time: time.clone(),
                        source: EventSource::System,
                        actor: None,
                        reason,
                        comment: None,
                        authorisation: None,
                        target: Some(id.into()),
                        change,
                        cleared,
                    })
                }
            },
        )
        .await?;
        let left_at = open.then_some(head.seq);
        sqlx::query("SELECT tombstone_member($1, $2::jsonb, $3, $4)")
            .bind(id)
            .bind(tombstone)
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
#[derive(serde::Serialize)]
struct Tombstone<'a> {
    #[serde(rename = "_type")]
    kind: &'static str,
    uid: HierObjectId,
    plan_execution: HierObjectId,
    item_id: &'a str,
    execution_number: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<HierObjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_of: Option<HierObjectId>,
    discretionary: bool,
    state: &'a TaskState,
    end_time: &'a Iso8601DateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    business_status: Option<DvCodedText>,
}

/// The attributes a task execution may hold beside its place.
const TASK_ATTRIBUTES: [&str; 19] = [
    "iteration",
    "parent",
    "retry_of",
    "focus",
    "ehr_id",
    "available_time",
    "earliest_start",
    "due_time",
    "start_time",
    "owner",
    "business_status",
    "priority",
    "priority_pinned",
    "correlation_id",
    "dispatch_refusal",
    "entries",
    "reported_entries",
    "decision_result",
    "started_execution",
];

/// The attributes a group execution may hold beside its place.
const GROUP_ATTRIBUTES: [&str; 11] = [
    "iteration",
    "parent",
    "retry_of",
    "focus",
    "ehr_id",
    "available_time",
    "earliest_start",
    "due_time",
    "start_time",
    "chosen_branch",
    "added_items",
];

/// The change and the cleared attributes of the event that turns a member
/// into `tombstone`: every attribute it keeps, and every other one its
/// class may hold made absent.
#[expect(
    clippy::disallowed_types,
    reason = "EXECUTION_EVENT.change is the draft's Any, the tombstone's canonical JSON"
)]
fn replacing(
    tombstone: &str,
    is_group: bool,
) -> Result<(serde_json::Value, Vec<String>), ErasureError> {
    let change: serde_json::Value = serde_json::from_str(tombstone)?;
    let attributes: &[&str] = if is_group {
        &GROUP_ATTRIBUTES
    } else {
        &TASK_ATTRIBUTES
    };
    let cleared = attributes
        .iter()
        .filter(|name| change.get(**name).is_none())
        .map(|name| (*name).to_owned())
        .collect();
    Ok((change, cleared))
}

/// The tombstone of a member as a stored record, checked to read back as
/// an item execution.
fn tombstone(
    (id, plan_execution, is_group): (Uuid, Uuid, bool),
    (item_id, number, parent, retry_of): (&str, i32, Option<Uuid>, Option<Uuid>),
    to: &TaskState,
    time: &Iso8601DateTime,
) -> Result<String, ErasureError> {
    let (kind, business_status) = if is_group {
        ("GROUP_EXECUTION", None)
    } else {
        ("TASK_EXECUTION", Some(erased()?))
    };
    let text = serde_json::to_string(&Tombstone {
        kind,
        uid: id.into(),
        plan_execution: plan_execution.into(),
        item_id,
        execution_number: number,
        parent: parent.map(Into::into),
        retry_of: retry_of.map(Into::into),
        discretionary: false,
        state: to,
        end_time: time,
        business_status,
    })?;
    serde_json::from_str::<ItemExecution>(&text)?;
    Ok(text)
}
