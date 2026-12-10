// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The earliest instant a task plan can have a task to do, which decides
//! whether the runtime window holds one of its tasks (TP §8.2.1).
//!
//! A task plan opens with its activation unless a wait on plan time holds
//! its first work back: a `wait_spec` whose every event is a
//! `TIMELINE_MOMENT` or a `CALENDAR_EVENT` holds an item until the earliest
//! of them, and a parallel group or a choice group opens with its earliest
//! member. Any other event can arrive at any time, so an item that waits on
//! one opens at once. Reading the earliest event errs towards an open task
//! plan, which then waits for its claim. No specification governs this:
//! FerroTASK's own design (`docs/architecture.md` section 7.7).

use jiff::Timestamp;
use openehr_proc::v1_7::task_planning::definition::plan_event::PlanEvent;
use openehr_proc::v1_7::task_planning::definition::task_wait::TaskWait;

use crate::plan::instance::{DeploymentTerms, PlanError};
use crate::plan::node::Node;
use crate::plan::timeline::{Origins, TimelineError, calendar_instant, resolve};

/// Returns the instant the item `node`, reached at `start`, first has a
/// task to do, counting its timeline moments from `origins`.
pub(crate) fn opening(
    node: Node<'_>,
    start: Timestamp,
    origins: &Origins,
    terms: &DeploymentTerms,
) -> Result<Timestamp, PlanError> {
    let (repeat, wait) = node.timing();
    let origins = match repeat {
        Some(_) => Origins {
            inner_repeat: Some(start),
            outer_repeat: origins.outer_repeat.or(Some(start)),
            ..*origins
        },
        None => *origins,
    };
    let start = match wait {
        Some(wait) => gate(wait, &origins, terms)?.map_or(start, |held| held.max(start)),
        None => start,
    };
    let members = node.members();
    if node.starts_members_together() {
        let mut earliest: Option<Timestamp> = None;
        for member in members {
            let at = opening(member, start, &origins, terms)?;
            earliest = Some(earliest.map_or(at, |so_far| so_far.min(at)));
        }
        return Ok(earliest.unwrap_or(start));
    }
    match members.into_iter().next() {
        Some(first) => opening(first, start, &origins, terms),
        None => Ok(start),
    }
}

/// Returns the earliest plan-time event `wait` waits on when it waits on
/// nothing else.
fn gate(
    wait: &TaskWait,
    origins: &Origins,
    terms: &DeploymentTerms,
) -> Result<Option<Timestamp>, PlanError> {
    let mut earliest: Option<Timestamp> = None;
    for event in wait.events.iter().flatten() {
        let at = match event {
            PlanEvent::TimelineMoment(moment) => {
                match resolve(moment, origins, &terms.zone, &terms.customary) {
                    Ok(at) => at,
                    Err(TimelineError::OriginUnknown { .. }) => return Ok(None),
                    Err(source) => {
                        return Err(PlanError::Timeline {
                            path: "a task plan's first wait".to_owned(),
                            source,
                        });
                    }
                }
            }
            PlanEvent::CalendarEvent(event) => calendar_instant(&event.time.value, &terms.zone)
                .map_err(|source| PlanError::CalendarTime {
                    path: "a task plan's first wait".to_owned(),
                    source,
                })?,
            PlanEvent::ManualNotification(_)
            | PlanEvent::StateTrigger(_)
            | PlanEvent::SystemNotification(_)
            | PlanEvent::TaskTransition(_)
            | PlanEvent::TimerEvent(_) => return Ok(None),
        };
        earliest = Some(earliest.map_or(at, |so_far| so_far.min(at)));
    }
    Ok(earliest)
}
