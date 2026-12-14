// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's integration suite: the automation policy classifies and
//! refuses as section 10 sets, the core links no runtime, database or
//! HTTP crate, TP conditions compile and evaluate through `openehr-lang`
//! with the grammar's operator precedence, the
//! quantity comparisons convert by UCUM, and
//! a Task Planning system call agrees with the signature its system
//! publishes, a data requirement compiles to its one AQL query and its
//! retrieve steps run on the returned rows, the EL check of the CDS
//! and PROC drafts refuses each construct, name and form the drafts refuse,
//! and every lifecycle move and every history event class is recorded as
//! the PROC 2.0.0 draft's history model says.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod advance;
#[cfg(test)]
mod allocation;
#[cfg(test)]
mod arm;
#[cfg(test)]
mod armed;
#[cfg(test)]
mod arming;
#[cfg(test)]
mod automation;
#[cfg(test)]
mod boundary;
#[cfg(test)]
mod bulk;
#[cfg(test)]
mod condition;
#[cfg(test)]
mod control;
#[cfg(test)]
mod decision_call;
#[cfg(test)]
mod deployment;
#[cfg(test)]
mod dispatch;
#[cfg(test)]
mod dispatch_arguments;
#[cfg(test)]
mod dispatch_record;
#[cfg(test)]
mod events;
#[cfg(test)]
mod execution;
#[cfg(test)]
mod exit;
#[cfg(test)]
mod expression;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod focus;
#[cfg(test)]
mod group;
#[cfg(test)]
mod history;
#[cfg(test)]
mod lifecycle;
#[cfg(test)]
mod moves;
#[cfg(test)]
mod patient;
#[cfg(test)]
mod perform;
#[cfg(test)]
mod phase;
#[cfg(test)]
mod populate;
#[cfg(test)]
mod precedence;
#[cfg(test)]
mod priority;
#[cfg(test)]
mod quantity;
#[cfg(test)]
mod repeat;
#[cfg(test)]
mod reread;
#[cfg(test)]
mod retrieve;
#[cfg(test)]
mod sequential;
#[cfg(test)]
mod system_call;
#[cfg(test)]
mod worklist;
