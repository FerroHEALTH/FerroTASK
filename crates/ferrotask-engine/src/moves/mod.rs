// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Engine moves that wait for a person: the `PROPOSAL` and the `HOLD` of
//! the PROC 2.0.0 draft ("Engine moves, confirmation and the never-list",
//! "Interruption of underway work").
//!
//! The module is pure. [`confirmation`] says whether a move derived from
//! patient data takes effect at once or is proposed, and refuses at load a
//! `confirmation = none` the deployment does not allow. [`proposal`] makes,
//! confirms, rejects and withdraws a `PROPOSAL`, and [`hold`] opens a
//! `HOLD` on a person's started task and ends it by acknowledgement, expiry
//! or release. Each step returns the updated record, the `STRUCTURE_EVENT`
//! that records it, and the lifecycle move it applies, checked against
//! [`crate::lifecycle`]. The executor writes the record and its events
//! through `ferrotask_store::moves` in one transaction.

use jiff::ZonedDateTime;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

use crate::lifecycle::Cause;

pub mod confirmation;
pub mod hold;
pub mod proposal;

/// Where a step sits in the execution's history: its sequence number and
/// the instant it takes effect.
#[derive(Debug, Clone, Copy)]
pub struct Stamp<'a> {
    /// The event's position in the work plan execution's history.
    pub sequence: i64,
    /// When the step takes effect, in the deployment's zone.
    pub now: &'a ZonedDateTime,
}

impl Stamp<'_> {
    /// Returns the instant as the history records it.
    #[must_use]
    pub fn time(&self) -> Iso8601DateTime {
        Iso8601DateTime {
            value: self.now.timestamp().to_string(),
        }
    }
}

/// A lifecycle move a step applies to a task execution, as
/// [`crate::lifecycle::transition`] admitted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    /// The verb.
    pub verb: TaskTransition,
    /// The state the task enters.
    pub to: TaskState,
    /// The cause the table admitted it for.
    pub cause: Cause,
}
