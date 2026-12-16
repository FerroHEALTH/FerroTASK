// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `replace_execution` in the store.
//!
//! The replaced execution ends and its replacement is written in the same
//! transaction (PROC 2.0.0 draft, "Ending an execution"). No specification
//! governs the store: our own design.

use super::{Change, ExecutionError, create, uuid, write};

use ferrotask_engine::history::{self, Pending};
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::deployment::Deployed;
use crate::history::Head;
use crate::seal::SubjectKey;
use crate::transition::Recording;

/// A `replace_execution`: the old execution as [`ferrotask_engine::execution::replace`]
/// ends it, and the new one on a newer version of its definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Replacement<'a> {
    /// The content hash of the new definition version.
    pub artefact: &'a [u8; 32],
    /// What the old execution's end changes; its work plan execution is
    /// `abandoned` with `replaced_by` naming the new one.
    pub old: Change<'a>,
    /// The holds the old execution's end opens on a person's started tasks.
    pub holds: &'a [Hold],
    /// The old execution's events.
    pub old_events: Vec<Pending>,
    /// The new execution, `planned` with `replaces` naming the old one.
    pub new: &'a WorkPlanExecution,
    /// The new execution's events, its creation first.
    pub new_events: Vec<Pending>,
    /// The parameter values the new execution starts with.
    pub new_values: &'a [ContextValue],
    /// The deployment of the new definition version it is created through.
    pub deployed: &'a Deployed,
}

/// Stores a replacement inside `tx`, each execution naming the other.
///
/// The old execution ends abandoned naming the new one, and the new one is
/// created for the same subject on a newer version of the old one's
/// definition naming the old one; each history names the other (rule E16).
/// It returns the old execution's history head.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for an old execution the store does
/// not hold, [`ExecutionError::Ended`] for one that has ended,
/// [`ExecutionError::Replacement`] when the two records or their events do
/// not name each other, the new subject differs or the key is not the old
/// one's,
/// [`ExecutionError::NotANewVersion`] when the artefact is no other version
/// of the old one's, and the [`ExecutionError`] of [`write()`] or [`create`].
pub async fn replace(
    tx: &mut PgConnection,
    replacement: Replacement<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutionError> {
    let Some((old, _)) = replacement.old.work_plan else {
        return Err(ExecutionError::Replacement);
    };
    let old_id = uuid(&old.uid)?;
    let new_id = uuid(&replacement.new.uid)?;
    let names_each_other = old.status == ExecutionStatus::Abandoned
        && old.replaced_by.as_ref().map(uuid).transpose()? == Some(new_id)
        && replacement.new.replaces.as_ref().map(uuid).transpose()? == Some(old_id)
        && old.subject == replacement.new.subject
        && old.ehr_id == replacement.new.ehr_id
        && events_name(&replacement.old_events, old_id, new_id)
        && events_name(&replacement.new_events, new_id, old_id);
    if !names_each_other {
        return Err(ExecutionError::Replacement);
    }
    let running: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT status, key_id FROM work_plan_execution WHERE execution_id = $1 FOR UPDATE",
    )
    .bind(old_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (status, key_id) = running.ok_or(ExecutionError::Unknown)?;
    if crate::erasure::ENDED.contains(&status.as_str()) {
        return Err(ExecutionError::Ended(status));
    }
    if key_id != recording.subject.map(SubjectKey::key_id) {
        return Err(ExecutionError::Replacement);
    }
    let new_version: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM work_plan_execution e, artefact old, artefact new \
         WHERE e.execution_id = $1 AND old.content_hash = e.artefact_hash \
         AND new.content_hash = $2 AND new.content_hash <> old.content_hash \
         AND new.kind = 'tp' AND old.kind = 'tp' \
         AND regexp_replace(new.declared_id, '\\.v[0-9]+\\.[0-9]+\\.[0-9]+.*$', '') \
           = regexp_replace(old.declared_id, '\\.v[0-9]+\\.[0-9]+\\.[0-9]+.*$', ''))",
    )
    .bind(old_id)
    .bind(replacement.artefact.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    // NOTE: PROC 2.0.0 draft, "Running executions and new definition versions": a newer version shares the identifier up to its version part.
    if !new_version {
        return Err(ExecutionError::NotANewVersion);
    }
    // NOTE: the new execution goes first, since the old one's replaced_by references it.
    let mut new_events = replacement.new_events.into_iter();
    let first: Vec<Pending> = new_events.by_ref().take(1).collect();
    create(
        tx,
        replacement.artefact,
        replacement.new,
        first,
        replacement.deployed,
        recording,
    )
    .await?;
    let values: Vec<Pending> = new_events.collect();
    if !values.is_empty() {
        write(
            tx,
            new_id,
            &Change {
                values: replacement.new_values.iter().collect(),
                ..Change::default()
            },
            values,
            recording,
        )
        .await?;
    }
    for hold in replacement.holds {
        crate::moves::insert_hold(tx, old_id, hold)
            .await
            .map_err(|error| ExecutionError::Hold(Box::new(error)))?;
    }
    let head = write(
        tx,
        old_id,
        &replacement.old,
        replacement.old_events,
        recording,
    )
    .await?;
    Ok(head)
}

/// Whether `events` hold a change of `execution` naming `other`: its end in
/// `replaced_by`, or its creation in `replaces`.
fn events_name(events: &[Pending], execution: Uuid, other: Uuid) -> bool {
    let other = other.to_string();
    events.iter().any(|pending| {
        let event = pending.event();
        history::read::target(event).is_some_and(|target| uuid(target).ok() == Some(execution))
            && history::read::change(event).is_some_and(|change| {
                ["replaced_by", "replaces"].iter().any(|name| {
                    change
                        .get(*name)
                        .and_then(|id| id.get("value"))
                        .and_then(|value| value.as_str())
                        == Some(other.as_str())
                })
            })
    })
}
