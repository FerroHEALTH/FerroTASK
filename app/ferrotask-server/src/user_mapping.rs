// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The user mapping service: the administrators' steps on the CDS Hooks
//! `user_mapping` table (`docs/architecture.md` sections 11.1 and 11.3).
//!
//! One administrator proposes a mapping or a change of one, and a second
//! administrator, who is not the proposer, approves it before it takes
//! effect, so no single person maps an EPD user to a CDR subject alone.
//! Retiring a mapping takes effect at once. Each step is one transaction
//! with its signed journal entry, the audit record of the step. An approval
//! or a retirement drops the exchanged CDR tokens held for the subject the
//! mapping named, so a token minted under the old mapping never serves a
//! call under the new one (section 11.2). No specification governs this:
//! our own design.

use std::sync::Arc;

use ferrotask_cdr::onward::CdrOnward;
use ferrotask_store::journal::JournalError;
use ferrotask_store::store::Store;
use ferrotask_store::user_mapping::{self, MappingError, Proposal, Row};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::journal::Lane;
use crate::settings::rights::Person;
use ferrotask_operator_api::settings::rights::Role;

/// A mapping step the service refuses; nothing was stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// Only an administrator takes a mapping step (`403`).
    #[error("only an administrator may take a user mapping step")]
    Forbidden,
    /// The proposer of a change approves it (`403`).
    #[error("the proposer of a user mapping cannot approve it")]
    OwnProposal,
    /// A field is empty (`422`).
    #[error("a user mapping names a client, a user and a CDR subject")]
    Incomplete,
    /// No mapping has the id (`404`).
    #[error("no user mapping has this id")]
    Unknown,
    /// Another live mapping names the client and user, the mapping has no
    /// pending proposal, or it is retired (`409`).
    #[error("the user mapping step conflicts with its current state")]
    Conflict(#[source] MappingError),
    /// The store is in safe mode, or the sink cannot be written (`503`).
    #[error("the journal takes no user mapping step now")]
    Unavailable(#[source] MappingError),
    /// The store did not commit.
    #[error("the user mapping step could not be committed")]
    Store(#[source] MappingError),
}

/// The user mapping service of one replica.
#[derive(Clone)]
pub struct UserMappings {
    store: Store,
    lane: Arc<Lane>,
    onward: Option<CdrOnward>,
}

impl std::fmt::Debug for UserMappings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserMappings").finish_non_exhaustive()
    }
}

impl UserMappings {
    /// Creates the service over `store`, journalling through `lane`, and
    /// dropping the tokens `onward` holds for a remapped subject.
    #[must_use]
    pub const fn new(store: Store, lane: Arc<Lane>, onward: Option<CdrOnward>) -> Self {
        Self {
            store,
            lane,
            onward,
        }
    }

    /// Proposes `proposal` for `person`, the proposer whatever it names.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who is no administrator,
    /// [`Refusal::Incomplete`] for an empty field, [`Refusal::Unknown`],
    /// [`Refusal::Conflict`], [`Refusal::Unavailable`] and
    /// [`Refusal::Store`].
    pub async fn propose(
        &self,
        person: &Person,
        mapping_id: Option<Uuid>,
        client_iss: &str,
        user_id: &str,
        cdr_subject: &str,
    ) -> Result<Row, Refusal> {
        administrator(person)?;
        if [client_iss, user_id, cdr_subject]
            .iter()
            .any(|field| field.trim().is_empty())
        {
            return Err(Refusal::Incomplete);
        }
        let proposal = Proposal {
            mapping_id,
            client_iss,
            user_id,
            cdr_subject,
            set_by: person.subject(),
        };
        let mut tx = self.begin().await?;
        let written =
            user_mapping::propose(&mut tx, self.lane.signer(), self.lane.view(), proposal).await;
        self.finish(tx, written).await
    }

    /// Approves the pending proposal of `mapping_id` for `person`, a second
    /// administrator, and drops the tokens held for the subject it replaces.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who is no administrator,
    /// [`Refusal::OwnProposal`] for the proposer, [`Refusal::Unknown`],
    /// [`Refusal::Conflict`] when no proposal is pending,
    /// [`Refusal::Unavailable`] and [`Refusal::Store`].
    pub async fn approve(&self, person: &Person, mapping_id: Uuid) -> Result<Row, Refusal> {
        administrator(person)?;
        let before = self.in_force(mapping_id).await?;
        let mut tx = self.begin().await?;
        let written = user_mapping::approve(
            &mut tx,
            self.lane.signer(),
            self.lane.view(),
            mapping_id,
            person.subject(),
        )
        .await;
        let approved = self.finish(tx, written).await?;
        self.forget(before.as_deref());
        Ok(approved)
    }

    /// Retires `mapping_id` for `person`, at once, and drops the tokens
    /// held for the subject it named.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who is no administrator,
    /// [`Refusal::Unknown`], [`Refusal::Conflict`] for a retired mapping,
    /// [`Refusal::Unavailable`] and [`Refusal::Store`].
    pub async fn retire(&self, person: &Person, mapping_id: Uuid) -> Result<Row, Refusal> {
        administrator(person)?;
        let before = self.in_force(mapping_id).await?;
        let mut tx = self.begin().await?;
        let written = user_mapping::retire(
            &mut tx,
            self.lane.signer(),
            self.lane.view(),
            mapping_id,
            person.subject(),
        )
        .await;
        let retired = self.finish(tx, written).await?;
        self.forget(before.as_deref());
        Ok(retired)
    }

    /// Returns the newest row of every mapping, for an administrator.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Forbidden`] for a person who is no administrator
    /// and [`Refusal::Store`] when the read fails.
    pub async fn list(&self, person: &Person) -> Result<Vec<Row>, Refusal> {
        administrator(person)?;
        let mut connection = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        user_mapping::list(&mut connection)
            .await
            .map_err(Refusal::Store)
    }

    /// Returns the CDR subject in force for `client_iss` and `user_id`.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Store`] when the read fails.
    pub async fn subject(
        &self,
        client_iss: &str,
        user_id: &str,
    ) -> Result<Option<String>, Refusal> {
        let mut connection = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        user_mapping::subject(&mut connection, client_iss, user_id)
            .await
            .map_err(Refusal::Store)
    }

    /// Returns the subject the newest approved row of `mapping_id` names.
    async fn in_force(&self, mapping_id: Uuid) -> Result<Option<String>, Refusal> {
        let mut connection = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        let row = user_mapping::list(&mut connection)
            .await
            .map_err(Refusal::Store)?
            .into_iter()
            .find(|row| row.mapping_id == mapping_id)
            .ok_or(Refusal::Unknown)?;
        user_mapping::subject(&mut connection, &row.client_iss, &row.user_id)
            .await
            .map_err(Refusal::Store)
    }

    /// Drops the tokens held for `subject`, the subject a step replaced.
    fn forget(&self, subject: Option<&str>) {
        if let (Some(onward), Some(subject)) = (&self.onward, subject) {
            onward.forget(subject);
        }
    }

    /// Opens a step's transaction.
    async fn begin(&self) -> Result<Transaction<'static, Postgres>, Refusal> {
        self.store
            .pool()
            .begin()
            .await
            .map_err(|error| Refusal::Store(error.into()))
    }

    /// Commits `tx` once `written` holds, or judges its refusal.
    async fn finish(
        &self,
        tx: Transaction<'static, Postgres>,
        written: Result<Row, MappingError>,
    ) -> Result<Row, Refusal> {
        let row = match written {
            Ok(row) => row,
            Err(error) => {
                drop(tx);
                return Err(self.refused(error).await);
            }
        };
        tx.commit()
            .await
            .map_err(|error| Refusal::Store(error.into()))?;
        self.lane.committed();
        Ok(row)
    }

    /// Judges a failed step once its transaction is rolled back: a restore
    /// the append found enters safe mode (section 8.5, "The check").
    async fn refused(&self, error: MappingError) -> Refusal {
        match error {
            MappingError::Unknown => Refusal::Unknown,
            MappingError::OwnProposal => Refusal::OwnProposal,
            MappingError::Taken | MappingError::NoProposal | MappingError::Retired => {
                Refusal::Conflict(error)
            }
            MappingError::Journal(JournalError::SafeMode | JournalError::SinkUnavailable) => {
                Refusal::Unavailable(error)
            }
            MappingError::Journal(journal) if journal.is_restore() => {
                match self.lane.enter_safe_mode().await {
                    Ok(_) => Refusal::Unavailable(MappingError::Journal(JournalError::SafeMode)),
                    Err(entry) => Refusal::Store(MappingError::Journal(entry)),
                }
            }
            other => Refusal::Store(other),
        }
    }
}

/// Refuses `person` unless they are an administrator (section 11.3).
fn administrator(person: &Person) -> Result<(), Refusal> {
    if person.holds(Role::Administrator) {
        Ok(())
    } else {
        Err(Refusal::Forbidden)
    }
}
