// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! After a restore, the tasks the CDR shows done in the lost window.
//!
//! `docs/architecture.md` section 25.1, step 4: the commits read since the
//! restore point, handed to [`ferrotask_store::done::record`], which records
//! each open task of a held execution as completed. No specification
//! governs this: FerroTASK's own design.

use ferrotask_cdr::commit::lost::{self, LostError};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_store::done::{self, Done, DoneError, Recovered};
use ferrotask_store::seal::Kek;
use ferrotask_store::store::Store;
use jiff::Timestamp;

/// A recovery of done tasks that failed; the next tick tries again.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecordDoneError {
    /// The CDR could not be asked for the lost window's commits.
    #[error(transparent)]
    Lost(#[from] LostError),
    /// The store did not record them.
    #[error(transparent)]
    Done(#[from] DoneError),
}

/// Records as completed every open task of a held execution the CDR shows
/// done since `since`, and returns those recorded.
///
/// # Errors
///
/// Returns [`RecordDoneError`] when the CDR or the store refuses; what was
/// recorded before it stays recorded.
pub async fn record_done<P>(
    store: &Store,
    cdr: &P,
    kek: &Kek,
    since: Timestamp,
) -> Result<Vec<Done>, RecordDoneError>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    let commits: Vec<Recovered> = lost::commits(cdr, since)
        .await?
        .into_iter()
        .filter_map(|commit| {
            // NOTE: crates/ferrotask-store/migrations/0003_runtime.sql: an execution number is an integer, so a key whose iteration exceeds it names no task the store holds.
            // NOTE: docs/architecture.md section 9.4: the key of a score names its cause and no execution.
            let execution = commit.key.execution()?;
            Some(Recovered {
                execution,
                item_id: commit.key.path().to_owned(),
                execution_number: i32::try_from(commit.key.iteration()).ok()?,
                version: commit.version.as_str().to_owned(),
                entry_class: commit.entry_class,
            })
        })
        .collect();
    Ok(done::record(store.pool(), kek, &commits).await?)
}
