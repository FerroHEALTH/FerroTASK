// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt service: the per-artefact and global halt switches of a recall
//! and the lift of safe mode (`docs/architecture.md` sections 25.1 and
//! 25.10).
//!
//! The customer's clinical approver or administrator sets and releases a
//! switch, each step one transaction with its signed journal entry, and it
//! takes effect at once on every replica, since every evaluation reads the
//! switches in its own transaction. The same roles lift safe mode once its
//! journal replay is complete. No specification governs this: our own
//! design.

use std::sync::Arc;

use ferrotask_store::halt::{Change, HaltError, Halts, Scope, in_force, set};
use ferrotask_store::journal::{JournalError, lift_safe_mode};
use ferrotask_store::store::Store;

use crate::journal::Lane;
use crate::priority::Priorities;
use crate::settings::rights::{Person, Role};

/// A halt step the service refuses; nothing was stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// Only a clinical approver or an administrator sets, releases or lifts
    /// (`403`).
    #[error("only a clinical approver or an administrator may take this step")]
    Forbidden,
    /// A step needs its reason.
    #[error("a halt step records why it is taken")]
    NoReason,
    /// The store is in safe mode, which takes a halt and the lift only, or
    /// entered it on this step (`503`).
    #[error("the store is in safe mode; only a halt or the lift is taken")]
    SafeMode,
    /// Safe mode cannot be lifted before its journal replay is complete
    /// (`409`).
    #[error("the journal replay of safe mode is not complete")]
    ReplayPending,
    /// Safe mode cannot be lifted while the store lacks a chain head of the
    /// newest published checkpoint (`409`).
    #[error("the store lacks a chain head of the newest published checkpoint")]
    HeadsMissing,
    /// Safe mode entered on a restore lifts only after the signer has
    /// written its restore epoch with `ferrotask restore-anchor` (`409`).
    #[error("the restore epoch is not written yet")]
    EpochPending,
    /// The sink cannot be written, which takes a halt only (`503`).
    #[error("the journal sink cannot be written; only a halt is taken")]
    SinkUnavailable,
    /// The store did not commit.
    #[error("the halt step could not be committed")]
    Store(#[source] HaltError),
}

/// The halt service of one replica.
#[derive(Clone)]
pub struct HaltService {
    store: Store,
    lane: Arc<Lane>,
    priorities: Option<Priorities>,
}

impl std::fmt::Debug for HaltService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HaltService").finish_non_exhaustive()
    }
}

/// Whether `person` may set or release a switch or lift safe mode.
fn may_halt(person: &Person) -> bool {
    person.holds(Role::ClinicalApprover) || person.holds(Role::Administrator)
}

impl HaltService {
    /// Creates the service over `store`, journalling through `lane`.
    #[must_use]
    pub const fn new(store: Store, lane: Arc<Lane>) -> Self {
        Self {
            store,
            lane,
            priorities: None,
        }
    }

    /// The service with every halt also reverting each A2b priority it
    /// ended, through `priorities` (`docs/architecture.md` section 10.1).
    #[must_use]
    pub fn with_priorities(mut self, priorities: Priorities) -> Self {
        self.priorities = Some(priorities);
        self
    }

    /// Sets the switch `scope` for `person`, recording `reason`.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for another role,
    /// [`Refusal::NoReason`] for an empty reason, [`Refusal::SafeMode`]
    /// when the store entered safe mode on this step, and
    /// [`Refusal::Store`] when the commit fails.
    pub async fn halt(&self, person: &Person, scope: Scope, reason: &str) -> Result<i64, Refusal> {
        self.change(person, scope, true, reason).await
    }

    /// Releases the switch `scope` for `person`, recording `reason`.
    ///
    /// # Errors
    ///
    /// As [`HaltService::halt`], and [`Refusal::SafeMode`] or
    /// [`Refusal::SinkUnavailable`] in safe mode or during a sink outage,
    /// which take no release.
    pub async fn release(
        &self,
        person: &Person,
        scope: Scope,
        reason: &str,
    ) -> Result<i64, Refusal> {
        self.change(person, scope, false, reason).await
    }

    async fn change(
        &self,
        person: &Person,
        scope: Scope,
        halted: bool,
        reason: &str,
    ) -> Result<i64, Refusal> {
        if !may_halt(person) {
            return Err(Refusal::Forbidden);
        }
        if reason.trim().is_empty() {
            return Err(Refusal::NoReason);
        }
        let mut tx = self
            .store
            .pool()
            .begin()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        let written = set(
            &mut tx,
            self.lane.signer(),
            self.lane.view(),
            Change {
                scope,
                halted,
                set_by: person.subject(),
                reason,
            },
        )
        .await;
        let appended = match written {
            Ok(appended) => appended,
            Err(error) => {
                drop(tx);
                return Err(self.refused(error).await);
            }
        };
        tx.commit()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        self.lane.committed();
        if let (true, Some(priorities)) = (halted, &self.priorities) {
            priorities.after_change().await;
        }
        Ok(appended.seq)
    }

    /// Lifts safe mode for `person` once its journal replay is complete.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for another role,
    /// [`Refusal::ReplayPending`] before the replay is complete,
    /// [`Refusal::HeadsMissing`] while the store lacks a chain head of the
    /// newest published checkpoint, [`Refusal::EpochPending`] before the
    /// restore epoch, [`Refusal::SinkUnavailable`] when the
    /// sink cannot be read, [`Refusal::SafeMode`] outside safe mode, and
    /// [`Refusal::Store`] when the commit fails.
    pub async fn lift_safe_mode(&self, person: &Person) -> Result<i64, Refusal> {
        if !may_halt(person) {
            return Err(Refusal::Forbidden);
        }
        let newest = match self.lane.newest_head().await {
            Ok(newest) => newest,
            Err(_unread) => return Err(Refusal::SinkUnavailable),
        };
        let lifted = lift_safe_mode(
            self.store.pool(),
            self.lane.signer(),
            self.lane.view(),
            person.subject(),
            newest.as_ref(),
        )
        .await;
        match lifted {
            Ok(seq) => {
                self.lane.committed();
                Ok(seq)
            }
            Err(error) => Err(self.refused(HaltError::Journal(error)).await),
        }
    }

    /// Returns the halts in force, read in a transaction of its own.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Store`] when the read fails.
    pub async fn in_force(&self) -> Result<Halts, Refusal> {
        let mut connection = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        in_force(&mut connection).await.map_err(Refusal::Store)
    }

    /// Judges a failed step once its transaction is rolled back: a restore
    /// the append found enters safe mode (section 8.5, "The check").
    async fn refused(&self, error: HaltError) -> Refusal {
        match error {
            HaltError::Journal(JournalError::SafeMode) => Refusal::SafeMode,
            HaltError::Journal(JournalError::ReplayPending) => Refusal::ReplayPending,
            HaltError::Journal(JournalError::HeadsMissing(_)) => Refusal::HeadsMissing,
            HaltError::Journal(JournalError::EpochPending) => Refusal::EpochPending,
            HaltError::Journal(JournalError::SinkUnavailable) => Refusal::SinkUnavailable,
            HaltError::Journal(error) if error.is_restore() => {
                match self.lane.enter_safe_mode().await {
                    Ok(_) => Refusal::SafeMode,
                    Err(entry) => Refusal::Store(HaltError::Journal(entry)),
                }
            }
            other => Refusal::Store(other),
        }
    }
}
