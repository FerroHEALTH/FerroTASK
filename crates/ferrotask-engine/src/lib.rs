// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK engine core.
//!
//! The core does no I/O and reads no clock of its own: every source of time
//! and data is a port the caller injects. [`clock`] is the clock port.
//! [`condition`] compiles and evaluates
//! Task Planning conditions through `openehr-lang`'s EL, and [`expression`] is
//! the EL check of the CDS 3.0.0 and PROC 2.0.0 drafts, and [`quantity`]
//! compares two quantities, across units by UCUM. [`artefact`] is the key
//! an approval and a grant cover. [`system_call`] holds the signature a Task Planning
//! `SYSTEM_CALL` takes from the system it names, and refuses a call that
//! disagrees with it. [`automation`] is the automation policy every
//! artefact path calls, [`change`] is what changed on the CDR with the
//! port of its change feed, [`cdr`] is the CDR port every read
//! and commit goes through, [`backoff`] the bounded backoff with jitter of
//! a retried call, [`halt`] the halt switches every evaluation
//! is refused under, [`lifecycle`] the PROC 2.0.0 task lifecycle as one
//! closed transition table, [`allocation`] the claim, release, assign and
//! reassign operations beside it, [`group`] its task groups, choices
//! and discretionary items, [`execution`] the operations that retry a
//! task execution and end or replace a work plan execution, [`control`]
//! those that suspend, resume or mark one in error, [`exit`] the
//! exits that end an item's scope, [`moves`] the
//! proposals and holds of the engine moves that wait for a person, and
//! [`history`] the events of the draft's history model, built from the
//! moves that cause them, [`phase`] the creation, activation and
//! termination of an execution, [`focus`] the focus and patient's EHR an
//! item execution is created with, [`repeat`] the instances of a parallel
//! repeat, [`patient`] the one EHR a task's
//! entries and commits belong to, [`arm`] the timers a reached item
//! arms with what each does when it fires, and [`populate`] the read of an
//! external variable through its query or system call, and [`worklist`]
//! the worklist a caller sees with the draft's order.
//!
//! This crate is planned to hold the Task Planning materialiser and
//! executor; each joins with the issue that builds
//! it. It depends on no async runtime, database client or HTTP crate.

pub mod advance;
pub mod allocation;
pub mod arm;
pub mod artefact;
pub mod automation;
pub mod backoff;
pub mod bulk;
pub mod cdr;
pub mod change;
pub mod clock;
pub mod condition;
pub mod control;
pub mod dispatch;
pub mod execution;
pub mod exit;
pub mod expression;
pub mod focus;
pub mod governance;
pub mod group;
pub mod halt;
pub mod history;
pub mod items;
pub mod lifecycle;
pub mod moves;
pub mod patient;
pub mod perform;
pub mod phase;
pub mod populate;
pub mod priority;
pub mod quantity;
pub mod repeat;
pub mod retrieve;
pub mod system_call;
pub mod temporal;
pub mod worklist;
