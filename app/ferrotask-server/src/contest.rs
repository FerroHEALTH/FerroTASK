// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The contest service: GDPR Art 22(3) contests of A2b outputs and the
//! reviewing role's outcomes (`docs/architecture.md` section 10.2).
//!
//! The controller's privacy officer records a data subject's statement
//! against one output of one decision record and marks it contested; a
//! contested priority is reverted and pinned in the same transaction
//! ([`ferrotask_store::contest::contest`]). The reviewing role reads the
//! contests awaiting review with their statements and records each
//! outcome. Every step is one transaction with its signed journal entry,
//! and each writes its access record through the access record lane, its
//! place reserved before the step, so a step whose record has no place is
//! refused with nothing stored. Which role takes which step is FerroTASK's
//! own design: the privacy officer answers the data subject's requests
//! (section 8.5), and section 10.2 names the reviewing role.

use std::sync::Arc;

use ehds_logging::record::Outcome as Logged;
use ferrotask_store::contest::{
    self, ContestError, Contested, Contesting, OpenContest, Outcome, Output, Reviewing,
};
use ferrotask_store::journal::JournalError;
use ferrotask_store::seal::Kek;
use ferrotask_store::store::Store;
use jiff::ZonedDateTime;
use openehr_rm::v1_2::common::generic::party_identified::{PartyIdentified, PartyIdentifiedData};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::audit::AccessLog;
use crate::audit::step::{self, Step};
use crate::journal::Lane;
use crate::priority::DATA_CATEGORY;
use crate::settings::rights::{Person, Role};

/// A contest step that was refused or failed; nothing was stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The person does not hold the role the step needs.
    #[error("the person does not hold the role this contest step needs")]
    Forbidden,
    /// A contest records the data subject's statement.
    #[error("a contest records the data subject's statement")]
    NoStatement,
    /// An outcome records the reviewer's reason.
    #[error("a reviewer's outcome records its reason")]
    NoReason,
    /// The store is in safe mode.
    #[error("the store is in safe mode; no contest step is taken")]
    SafeMode,
    /// The journal sink cannot be written.
    #[error("the journal sink cannot be written; no contest step is taken")]
    SinkUnavailable,
    /// The step's access record could not be stored.
    #[error("the contest step's access record could not be stored")]
    Unrecorded(#[source] crate::audit::Unrecorded),
    /// The store refused the step: an unknown decision or contest, an
    /// erased subject, a decision that set no priority, an output contested
    /// already, a contest reviewed already or an outcome its output does
    /// not admit, or a failed read or write.
    #[error("the contest step was refused by the store")]
    Store(#[source] ContestError),
}

impl Refusal {
    const fn logged(&self) -> Logged {
        match self {
            Self::Forbidden
            | Self::NoStatement
            | Self::NoReason
            | Self::Store(
                ContestError::UnknownDecision
                | ContestError::Erased
                | ContestError::NoPriority
                | ContestError::Contested
                | ContestError::UnknownContest
                | ContestError::Reviewed
                | ContestError::Unfitting { .. },
            ) => Logged::MinorFailure,
            Self::SafeMode | Self::SinkUnavailable | Self::Unrecorded(_) | Self::Store(_) => {
                Logged::SeriousFailure
            }
        }
    }
}

impl From<ContestError> for Refusal {
    fn from(error: ContestError) -> Self {
        match error {
            ContestError::Journal(JournalError::SafeMode) => Self::SafeMode,
            ContestError::Journal(JournalError::SinkUnavailable) => Self::SinkUnavailable,
            other => Self::Store(other),
        }
    }
}

/// The contest service of one replica.
#[derive(Clone)]
pub struct Contests {
    store: Store,
    kek: Arc<Kek>,
    lane: Arc<Lane>,
    access: AccessLog,
    service: PartyProxy,
}

impl std::fmt::Debug for Contests {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Contests").finish_non_exhaustive()
    }
}

impl Contests {
    /// The service over `store`, sealing under subject keys wrapped under
    /// `kek`, journalling through `lane`, recording each step in `access`,
    /// and reverting a contested priority as the service identity
    /// `client_id`.
    #[must_use]
    pub fn new(
        store: Store,
        kek: Arc<Kek>,
        lane: Arc<Lane>,
        access: AccessLog,
        client_id: &str,
    ) -> Self {
        let service = PartyProxy::from(PartyIdentified::from(PartyIdentifiedData {
            external_ref: None,
            name: Some(client_id.to_owned()),
            identifiers: None,
        }));
        Self {
            store,
            kek,
            lane,
            access,
            service,
        }
    }

    /// Records, for `person`, the data subject's `statement` against the
    /// `output` of the decision record `decision` at `now`, and marks it
    /// contested.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who is no privacy
    /// officer, [`Refusal::NoStatement`] for an empty statement, and
    /// another [`Refusal`] when the store or the journal refuses the step.
    pub async fn contest(
        &self,
        person: &Person,
        decision: Uuid,
        output: Output,
        statement: &str,
        now: &ZonedDateTime,
    ) -> Result<Contested, Refusal> {
        let place = step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)?;
        let contested = self
            .contested(person, decision, output, statement, now)
            .await;
        let label = decision.to_string();
        settle(place, Step::Contest(&label), person, contested.as_ref()).await;
        contested
    }

    async fn contested(
        &self,
        person: &Person,
        decision: Uuid,
        output: Output,
        statement: &str,
        now: &ZonedDateTime,
    ) -> Result<Contested, Refusal> {
        if !person.holds(Role::PrivacyOfficer) {
            return Err(Refusal::Forbidden);
        }
        if statement.trim().is_empty() {
            return Err(Refusal::NoStatement);
        }
        let mut tx = self.begin().await?;
        let contested = contest::contest(
            &mut tx,
            &self.kek,
            self.lane.signer(),
            self.lane.view(),
            &Contesting {
                decision_record: decision,
                output,
                statement,
                by: person.subject(),
                now,
                service: &self.service,
                data_category: DATA_CATEGORY,
            },
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        self.lane.committed();
        Ok(contested)
    }

    /// Records, for `person`, the reviewer's `outcome` on the contest
    /// `contest` with its `reason`, and returns its journal sequence.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who does not hold the
    /// reviewing role, [`Refusal::NoReason`] for an empty reason, and
    /// another [`Refusal`] when the store or the journal refuses the step.
    pub async fn review(
        &self,
        person: &Person,
        contest: Uuid,
        outcome: &Outcome,
        reason: &str,
    ) -> Result<i64, Refusal> {
        let place = step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)?;
        let reviewed = self.reviewed(person, contest, outcome, reason).await;
        let label = contest.to_string();
        settle(
            place,
            Step::ContestOutcome(&label),
            person,
            reviewed.as_ref(),
        )
        .await;
        reviewed
    }

    async fn reviewed(
        &self,
        person: &Person,
        contest: Uuid,
        outcome: &Outcome,
        reason: &str,
    ) -> Result<i64, Refusal> {
        if !person.holds(Role::Reviewer) {
            return Err(Refusal::Forbidden);
        }
        if reason.trim().is_empty() {
            return Err(Refusal::NoReason);
        }
        let mut tx = self.begin().await?;
        let appended = contest::review(
            &mut tx,
            &self.kek,
            self.lane.signer(),
            self.lane.view(),
            &Reviewing {
                contest,
                outcome,
                reviewer: person.subject(),
                reason,
            },
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        self.lane.committed();
        Ok(appended.seq)
    }

    /// Returns, for `person`, the reviewing role's worklist: every contest
    /// awaiting its outcome, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who does not hold the
    /// reviewing role, and another [`Refusal`] when the read fails.
    pub async fn open(&self, person: &Person) -> Result<Vec<OpenContest>, Refusal> {
        let place = step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)?;
        let read = async {
            if !person.holds(Role::Reviewer) {
                return Err(Refusal::Forbidden);
            }
            let mut conn = self
                .store
                .pool()
                .acquire()
                .await
                .map_err(|error| Refusal::Store(error.into()))?;
            Ok(contest::open_contests(&mut conn).await?)
        }
        .await;
        settle(place, Step::OpenContests, person, read.as_ref()).await;
        read
    }

    /// Returns, for `person`, the statement of the contest `contest`;
    /// `None` once an erasure shredded it with its subject's key.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who does not hold the
    /// reviewing role, and another [`Refusal`] for an unknown contest or a
    /// failed read.
    pub async fn statement(
        &self,
        person: &Person,
        contest: Uuid,
    ) -> Result<Option<Zeroizing<String>>, Refusal> {
        let place = step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)?;
        let read = async {
            if !person.holds(Role::Reviewer) {
                return Err(Refusal::Forbidden);
            }
            let mut conn = self
                .store
                .pool()
                .acquire()
                .await
                .map_err(|error| Refusal::Store(error.into()))?;
            Ok(contest::statement(&mut conn, &self.kek, contest).await?)
        }
        .await;
        let label = contest.to_string();
        settle(place, Step::ContestStatement(&label), person, read.as_ref()).await;
        read
    }

    async fn begin(&self) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, Refusal> {
        self.store
            .pool()
            .begin()
            .await
            .map_err(|error| Refusal::Store(error.into()))
    }
}

/// Stores the access record of `person`'s `taken` step, which ended as
/// `ended`, in `place`.
async fn settle<T>(
    place: crate::audit::Place,
    taken: Step<'_>,
    person: &Person,
    ended: Result<&T, &Refusal>,
) {
    let logged = ended.map_or_else(Refusal::logged, |_| Logged::Success);
    step::settle(
        place,
        step::access(taken, step::operator(person, None), logged),
    )
    .await;
}
