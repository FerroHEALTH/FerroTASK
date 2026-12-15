// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Runtime settings: every operational setting, one row per group in the
//! store.
//!
//! Every replica reads them; each write is validated, journalled and takes
//! effect without a restart (`docs/architecture.md` section 25.11, owner decision
//! 16).
//!
//! The groups, their typed schema and its version are
//! `ferrotask_operator_api::settings`, which the console compiles against
//! too. [`validate`] refuses a value with every failing field path,
//! [`rights`] decides who may propose and approve each change, [`service`]
//! commits each step through the journal outbox, [`snapshot`] is the
//! immutable view every request reads, [`migrate`] seeds the defaults and
//! migrates stored rows, and [`document`] reads a settings document for an
//! offline check. No specification governs configuration: our own design.

pub mod document;
pub mod migrate;
pub mod rights;
pub mod service;
pub mod snapshot;
pub mod validate;

use ferrotask_store::journal::JournalError;
use ferrotask_store::settings::SettingsError;

use crate::journal::Lane;

/// What a settings write the store refused means for the change.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The store is in safe mode, or entered it on this write.
    SafeMode,
    /// The sink cannot be written.
    SinkUnavailable,
    /// Any other failure.
    Other(SettingsError),
}

/// Judges the failed write `error` once its transaction is rolled back: a
/// restore the append found enters safe mode (`docs/architecture.md`
/// section 8.5, "The check").
pub(crate) async fn judge(lane: &Lane, error: SettingsError) -> Refused {
    match error {
        SettingsError::Journal(JournalError::SafeMode | JournalError::ReplayPending) => {
            Refused::SafeMode
        }
        SettingsError::Journal(JournalError::SinkUnavailable) => Refused::SinkUnavailable,
        SettingsError::Journal(error) if error.is_restore() => match lane.enter_safe_mode().await {
            Ok(_) => Refused::SafeMode,
            Err(entry) => Refused::Other(SettingsError::Journal(entry)),
        },
        other => Refused::Other(other),
    }
}
