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
//! journal replay is complete. Each step writes its access record through
//! the access record lane, naming who took it and why beside its signed
//! journal entry; the record's place is reserved before the step, so a step
//! whose record has no place is refused with nothing stored. No
//! specification governs this: our own design.

use std::sync::Arc;

use ferrotask_store::halt::{Change, HaltError, Halts, Scope, in_force, set};
use ferrotask_store::journal::JournalError;
use ferrotask_store::journal::lift::{LiftError, Lifted, lift_safe_mode};
use ferrotask_store::journal::replay::Keyring;
use ferrotask_store::store::Store;

use ehds_logging::record::Outcome;

use crate::audit::AccessLog;
use crate::audit::step::{self, Step};
use crate::journal::Lane;
use crate::settings::rights::Person;
use ferrotask_operator_api::settings::rights::Role;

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
    /// Safe mode cannot be lifted while the sink is lost, forks or does not
    /// verify, or while an erasure it names is not in force in the store
    /// (`409`); the text says what to run.
    #[error(transparent)]
    Journal(LiftError),
    /// The sink cannot be written, which takes a halt only (`503`).
    #[error("the journal sink cannot be written; only a halt is taken")]
    SinkUnavailable,
    /// The step's access record has no place, so the step is not taken
    /// (`503`).
    #[error("the halt step's access record could not be stored")]
    Unrecorded(#[source] crate::audit::Unrecorded),
    /// The store did not commit.
    #[error("the halt step could not be committed")]
    Store(#[source] HaltError),
}

impl Refusal {
    /// Returns the outcome an access record writes this refusal as.
    const fn outcome(&self) -> Outcome {
        match self {
            Self::Forbidden
            | Self::NoReason
            | Self::ReplayPending
            | Self::HeadsMissing
            | Self::EpochPending
            | Self::Journal(_) => Outcome::MinorFailure,
            Self::SafeMode | Self::SinkUnavailable | Self::Unrecorded(_) | Self::Store(_) => {
                Outcome::SeriousFailure
            }
        }
    }
}

/// The halt service of one replica.
#[derive(Clone)]
pub struct HaltService {
    store: Store,
    lane: Arc<Lane>,
    certificates: Arc<Keyring>,
    access: AccessLog,
}

impl std::fmt::Debug for HaltService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HaltService").finish_non_exhaustive()
    }
}

/// Returns how an access record names `scope`: `global`, or the artefact's
/// content hash in hexadecimal.
fn scope_label(scope: Scope) -> String {
    match scope {
        Scope::Global => String::from("global"),
        Scope::Artefact(hash) => hex::encode(hash),
    }
}

/// Whether `person` may set or release a switch or lift safe mode.
fn may_halt(person: &Person) -> bool {
    person.holds(Role::ClinicalApprover) || person.holds(Role::Administrator)
}

impl HaltService {
    /// Creates the service over `store`, journalling through the lane of
    /// `journal`, whose sink a lift verifies under its certificates, and
    /// recording each step in `access`.
    #[must_use]
    pub fn new(store: Store, journal: (Arc<Lane>, Arc<Keyring>), access: AccessLog) -> Self {
        let (lane, certificates) = journal;
        Self {
            store,
            lane,
            certificates,
            access,
        }
    }

    /// Sets the switch `scope` for `person`, recording `reason`.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for another role,
    /// [`Refusal::NoReason`] for an empty reason, [`Refusal::SafeMode`]
    /// when the store entered safe mode on this step,
    /// [`Refusal::Unrecorded`] when the step's access record has no place,
    /// and [`Refusal::Store`] when the commit fails.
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
        let place = step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)?;
        let label = scope_label(scope);
        let taken = if halted {
            Step::Halt(&label)
        } else {
            Step::Release(&label)
        };
        let changed = self.changed(person, scope, halted, reason).await;
        let outcome = changed
            .as_ref()
            .map_or_else(Refusal::outcome, |_| Outcome::Success);
        step::settle(
            place,
            step::access(taken, step::operator(person, Some(reason)), outcome),
        )
        .await;
        changed
    }

    async fn changed(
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
        Ok(appended.seq)
    }

    /// Lifts safe mode for `person` when the sink is read whole and every
    /// erasure in it is in force in the store.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for another role,
    /// [`Refusal::ReplayPending`] before the replay is complete,
    /// [`Refusal::HeadsMissing`] while the store lacks a chain head of the
    /// newest published checkpoint, [`Refusal::EpochPending`] before the
    /// restore epoch, [`Refusal::Journal`] while the sink or an erasure stands
    /// in the way, [`Refusal::SinkUnavailable`] when the
    /// sink cannot be read, [`Refusal::SafeMode`] outside safe mode,
    /// [`Refusal::Unrecorded`] when the step's access record has no place,
    /// and [`Refusal::Store`] when the commit fails.
    pub async fn lift_safe_mode(&self, person: &Person) -> Result<i64, Refusal> {
        let place = step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)?;
        let lifted = self.lifted(person).await;
        let outcome = lifted
            .as_ref()
            .map_or_else(Refusal::outcome, |_| Outcome::Success);
        step::settle(
            place,
            step::access(Step::Lift, step::operator(person, None), outcome),
        )
        .await;
        lifted
    }

    async fn lifted(&self, person: &Person) -> Result<i64, Refusal> {
        if !may_halt(person) {
            return Err(Refusal::Forbidden);
        }
        let lifted = lift_safe_mode(
            self.store.pool(),
            self.lane.sink(),
            &self.certificates,
            self.lane.signer(),
            person.subject(),
        )
        .await;
        match lifted {
            Ok(Lifted { seq, highest }) => {
                self.lane.lifted(highest);
                Ok(seq)
            }
            Err(LiftError::Journal(error)) => Err(self.refused(HaltError::Journal(error)).await),
            Err(LiftError::Sink(_unread)) => {
                self.lane.sink_unread();
                Err(Refusal::SinkUnavailable)
            }
            Err(refused) => Err(Refusal::Journal(refused)),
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
