// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The store against PostgreSQL 19, or 18 under `FERROTASK_E2E_POSTGRES=18`,
//! in a container pinned by digest, served
//! over TLS 1.3 alone. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod advance;
#[cfg(test)]
mod algorithms;
#[cfg(test)]
mod allocation;
#[cfg(test)]
mod anchor;
#[cfg(test)]
mod appointments;
#[cfg(test)]
mod approvals;
#[cfg(test)]
mod cds_jti;
#[cfg(test)]
mod change_set;
#[cfg(test)]
mod choice;
#[cfg(test)]
mod commit;
#[cfg(test)]
mod conditions;
#[cfg(test)]
mod constraints;
#[cfg(test)]
mod contest;
#[cfg(test)]
mod control;
#[cfg(test)]
mod decision;
#[cfg(test)]
mod deferral;
#[cfg(test)]
mod deployment;
#[cfg(test)]
mod done;
#[cfg(test)]
mod erased_members;
#[cfg(test)]
mod erasure;
#[cfg(test)]
mod erasure_beside;
#[cfg(test)]
mod event_choice;
#[cfg(test)]
mod events;
#[cfg(test)]
mod execution;
#[cfg(test)]
mod executor;
#[cfg(test)]
mod feed;
#[cfg(test)]
mod grants;
#[cfg(test)]
mod halt;
#[cfg(test)]
mod history;
#[cfg(test)]
mod journal;
#[cfg(test)]
mod journal_sink;
#[cfg(test)]
mod lapse;
#[cfg(test)]
mod migrate;
#[cfg(test)]
mod moves;
#[cfg(test)]
mod operator_reads;
#[cfg(test)]
mod populate;
#[cfg(test)]
mod privacy;
#[cfg(test)]
mod proc_history;
#[cfg(test)]
mod reach;
#[cfg(test)]
mod reconcile;
#[cfg(test)]
mod records;
#[cfg(test)]
mod reevaluation_marks;
#[cfg(test)]
mod replay_control;
#[cfg(test)]
mod reread;
#[cfg(test)]
mod restore;
#[cfg(test)]
mod retention;
#[cfg(test)]
mod roles;
#[cfg(test)]
mod scopes;
#[cfg(test)]
mod scores;
#[cfg(test)]
mod signed_frames;
#[cfg(test)]
mod sink;
#[cfg(test)]
mod standby;
#[cfg(test)]
mod statements;
#[cfg(test)]
mod subject_keys;
#[cfg(test)]
mod support;
#[cfg(test)]
mod task_ops;
#[cfg(test)]
mod timer_batch;
#[cfg(test)]
mod timers;
#[cfg(test)]
mod timing;
#[cfg(test)]
mod tp_cases;
#[cfg(test)]
mod transport;
#[cfg(test)]
mod upload;
#[cfg(test)]
mod versions;
#[cfg(test)]
mod watches;
#[cfg(test)]
mod worklist;
