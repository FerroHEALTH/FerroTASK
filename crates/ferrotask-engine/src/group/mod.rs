// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task groups, choices and discretionary items of the PROC 2.0.0 draft.
//!
//! The module is pure: it reads the generated `TASK_GROUP`, `CHOICE_GROUP`
//! and `DISCRETIONARY_ITEM` of `openehr_proc::draft::proc_2_0` and the
//! states of their members, and returns what the executor applies.
//! [`aggregate`] is "Aggregate state" for sequential, parallel and choice
//! groups, with the members a group's end closes. [`choice`] chooses a
//! branch by the group's `choice_kind`, checks a performer's choice and
//! override, and says whether the engine's choice takes effect at once or
//! is proposed. [`discretionary`] admits a performer's addition of a
//! discretionary item and writes its `STRUCTURE_EVENT`.
//!
//! The executor applies a choice through `ferrotask_store::choice`, which
//! records the branch on the group's scope under its row version and
//! leaves the unchosen branches' scopes in one transaction.

pub mod aggregate;
pub mod choice;
pub mod discretionary;
pub mod guards;

/// The classification of a condition's outcome (PROC 2.0.0 draft, "The
/// expression profile").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    /// The value is `True`.
    True,
    /// The value is `False`.
    False,
    /// The condition fails because data is not recorded: the value is
    /// `absent` or `unknown`, a variable it reads is `absent` and none is
    /// `unknown`.
    AbsentDriven,
    /// Any other value: the condition fails because data could not be
    /// determined.
    Unknown,
}
