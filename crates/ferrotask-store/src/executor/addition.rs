// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `add_discretionary_item` on a group execution, in one transaction.
//!
//! PROC 2.0.0 draft, "Discretionary items", through
//! [`ferrotask_engine::group::discretionary`] (`docs/architecture.md`
//! section 7.2).

use super::{ExecutorError, minter, reached_items};

use ferrotask_engine::condition::outcome;
use ferrotask_engine::execution::Act;
use ferrotask_engine::group::discretionary::{self, Requester};
use ferrotask_engine::history::{self as event_history, EventRefusal};
use ferrotask_engine::lifecycle::{self, Enclosing};
use ferrotask_engine::phase::{self, Place, Reached};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::scope::{self};
use crate::seal::SubjectKey;
use crate::transition::Recording;
use crate::unit::Unit;

/// An `add_discretionary_item` on one group execution.
#[derive(Debug, Clone)]
pub struct Addition<'a> {
    /// The group execution.
    pub group: Uuid,
    /// The ordering of the group's definition.
    pub ordering: &'a GroupOrdering,
    /// The offer.
    pub offer: &'a DiscretionaryItem,
    /// The row version of the group's scope the caller read.
    pub scope_version: i64,
    /// Who asks.
    pub requester: Requester<'a>,
    /// The performer's act, whose caller is the event's actor.
    pub act: Act<'a>,
}

/// Adds a discretionary item to a group execution and stores the
/// `RECORD_EVENT` of the group's `added_items` with its actor (PROC 2.0.0
/// draft, `DISCRETIONARY_ITEM`; "History model", rule 5).
///
/// The item joins the group after its existing members: a parallel group
/// reaches it at once, and so does a sequential group whose members have
/// all ended; otherwise it is reached when the members before it end. Its
/// execution is created only when it is reached (rule E2), marked
/// `discretionary`.
///
/// # Errors
///
/// Returns [`ExecutorError::NotAGroup`] for an item execution that is no
/// group, [`ExecutorError::Addition`] for an addition the offer refuses,
/// and another [`ExecutorError`] when a read or write fails.
pub async fn add_discretionary(
    pool: &PgPool,
    addition: Addition<'_>,
    recording: Recording<'_>,
) -> Result<i64, ExecutorError> {
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, addition.group, key).await?;
    let ItemExecution::GroupExecution(group) = &stored.record else {
        return Err(ExecutorError::NotAGroup);
    };
    let enclosing = if lifecycle::outcome(&group.state)
        .map_err(ExecutorError::State)?
        .is_terminal()
    {
        Enclosing::Ended
    } else {
        Enclosing::Open
    };
    let item_id = discretionary::item_id(&addition.offer.item).to_owned();
    let earlier = group
        .added_items
        .iter()
        .flatten()
        .filter(|added| **added == item_id)
        .count();
    let group_scope = scope::live_of(&mut tx, stored.execution_id, addition.group)
        .await?
        .ok_or(ExecutionError::Inconsistent)?;
    scope::touch(&mut tx, group_scope.id, addition.scope_version).await?;
    let applicability = match addition.offer.applicability.as_deref() {
        Some(expression) => {
            let state = Unit::new(&mut tx).state(stored.execution_id, key).await?;
            let values = execution::values(&mut tx, stored.execution_id, key).await?;
            let visible = crate::timing::read_by(&state, Some(&group.uid), &values);
            Some(
                outcome::evaluate(&state.definition, expression, &visible)
                    .map_err(|error| ExecutorError::Applicability(Box::new(error)))?,
            )
        }
        None => None,
    };
    discretionary::admit(
        addition.offer,
        enclosing,
        applicability,
        &addition.requester,
        u32::try_from(earlier).unwrap_or(u32::MAX),
    )?;
    let mut grown = group.as_ref().clone();
    grown.added_items.get_or_insert_with(Vec::new).push(item_id);
    let mut events = vec![event_history::changed(
        addition.act.header(),
        &stored.record,
        &ItemExecution::from(grown.clone()),
    )?];
    let reaches_now = *addition.ordering == GroupOrdering::Parallel
        || members_ended(&mut tx, stored.execution_id, addition.group, key).await?;
    let mut reached = Reached::default();
    if reaches_now {
        let task_definitions = crate::timing::refined_by(&mut tx, &addition.offer.item).await?;
        let mut mint = minter()?;
        reached = phase::reach(
            &addition.offer.item,
            &task_definitions,
            Place {
                plan_execution: &grown.plan_execution,
                parent: Some(&grown.uid),
            },
            &addition.act,
            &mut mint,
        );
        mark_discretionary(&mut reached)?;
    }
    let items = reached_items(&reached);
    let grown = ItemExecution::from(grown);
    let mut writes = vec![Write::Changed {
        record: &grown,
        row_version: stored.row_version,
    }];
    writes.extend(items.iter().map(Write::New));
    events.extend(reached.events);
    let back = i64::try_from(events.len().saturating_sub(1)).unwrap_or(i64::MAX);
    let head = execution::write(
        &mut tx,
        stored.execution_id,
        &Change {
            items: writes,
            ..Change::default()
        },
        events,
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(head.seq.saturating_sub(back))
}

/// Whether every member execution of the group `group` has ended.
async fn members_ended(
    tx: &mut PgConnection,
    execution_id: Uuid,
    group: Uuid,
    key: Option<&SubjectKey>,
) -> Result<bool, ExecutorError> {
    let group = HierObjectId::from(group);
    for stored in execution::items(tx, execution_id, key).await? {
        let (parent, state) = match &stored.record {
            ItemExecution::GroupExecution(item) => (item.parent.as_ref(), &item.state),
            ItemExecution::TaskExecution(item) => (item.parent.as_ref(), &item.state),
        };
        if parent == Some(&group)
            && !lifecycle::outcome(state)
                .map_err(ExecutorError::State)?
                .is_terminal()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Marks the root of a reach, the added item, as added by a performer: its
/// record and its creation event.
fn mark_discretionary(reached: &mut Reached) -> Result<(), EventRefusal> {
    let Some(root) = reached
        .events
        .first()
        .and_then(|event| event_history::read::target(event.event()).cloned())
    else {
        return Ok(());
    };
    let marked = reached
        .groups
        .iter_mut()
        .filter(|group| group.uid == root)
        .map(|group| {
            group.discretionary = true;
            ItemExecution::GroupExecution(Box::new(group.clone()))
        })
        .chain(
            reached
                .tasks
                .iter_mut()
                .filter(|task| task.uid == root)
                .map(|task| {
                    task.discretionary = true;
                    ItemExecution::TaskExecution(Box::new(task.clone()))
                }),
        )
        .collect::<Vec<_>>();
    for record in &marked {
        for event in &mut reached.events {
            event.amend(record, &["discretionary"])?;
        }
    }
    Ok(())
}
