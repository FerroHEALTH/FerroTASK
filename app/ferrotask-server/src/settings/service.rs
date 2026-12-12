// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The settings service: each step validated, held to its rights, and
//! committed with its signed journal entry.
//!
//! Each proposal, approval, refusal and withdrawal is one transaction (`docs/architecture.md`
//! sections 8.5 and 25.11).
//!
//! A write names the group, the settings version it replaces and the new
//! value. An invalid value is refused with every failing field path before
//! anything is stored, and a stale version is refused. A change of an
//! at-once class takes effect on the proposer's act; any other waits for
//! its approver, who is never the proposer, and an approval validates the
//! value again against the settings current at that moment. Each step,
//! taken or refused, writes its access record through the access record
//! lane, naming the person, the group and the step and no setting value;
//! the record's place is reserved before the step, so a step whose record
//! has no place is refused before it commits. No specification governs
//! this: our own design.

use std::sync::Arc;

use ehds_logging::record::Outcome;
use ferrotask_store::settings::{
    NewRow, Row, SettingsError, State, current_in, insert, lock, proposal_in,
};
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

use crate::audit::AccessLog;
use crate::audit::step::{self, SettingStep, Step};
use crate::declaration::CdrDeclaration;
use crate::journal::Lane;
use crate::priority::Priorities;
use crate::settings::rights::{Class, Person, classify};
use crate::settings::validate::{Context, FieldError, Invalid, parse, typed};
use crate::settings::{Group, GroupValue, Refused, SCHEMA_VERSION, judge};

/// What a committed step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Committed {
    /// The value is the group's current one from this settings version.
    Approved {
        /// The row id, the new settings version.
        version: i64,
    },
    /// The value waits for its approver.
    Proposed {
        /// The proposal's id.
        proposal: i64,
    },
    /// The proposal is refused.
    Refused,
    /// The proposal is withdrawn.
    Withdrawn,
}

/// A step the service refuses; nothing was stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The value breaks the schema (`422`).
    #[error(transparent)]
    Invalid(#[from] Invalid),
    /// The write names a version that is not the group's current one
    /// (`412`).
    #[error("the {group} settings are at version {current}, not the version the write names")]
    Stale {
        /// The group.
        group: Group,
        /// The current version.
        current: i64,
    },
    /// The person may not take this step for this class of change.
    #[error("the step is not one this person may take for a {0:?} change")]
    Forbidden(Class),
    /// No open proposal has this id.
    #[error("no open proposal has this id")]
    NoProposal,
    /// The store did not commit; nothing was stored.
    #[error("the settings change could not be committed")]
    Store(#[from] SettingsError),
    /// A stored row does not read as its schema.
    #[error("a stored {group} settings row does not read as its schema")]
    Unreadable {
        /// The group.
        group: Group,
        /// The field that does not read.
        #[source]
        field: FieldError,
    },
    /// A stored row is in a schema version this build does not know.
    #[error(
        "a stored {group} settings row is at schema version {version}, which this build does not know"
    )]
    UnknownSchema {
        /// The group.
        group: Group,
        /// The stored schema version.
        version: i32,
    },
    /// A stored row names a group this build does not know.
    #[error("a stored settings row names the group {name:?}, which this build does not know")]
    UnknownGroup {
        /// The stored group name.
        name: String,
    },
    /// The group has no settings yet; `ferrotask migrate` seeds them.
    #[error("the {0} settings are not seeded; run ferrotask migrate")]
    Unseeded(Group),
    /// The step could not be encoded.
    #[error("the settings step could not be encoded")]
    Encode(#[from] serde_json::Error),
    /// The store is in safe mode, or entered it because its cluster
    /// identity changed (`503`).
    #[error("the store is in safe mode; no settings change is taken")]
    SafeMode,
    /// The sink cannot be written, so no settings change is taken (`503`).
    #[error("the journal sink cannot be written; no settings change is taken")]
    SinkUnavailable,
    /// The step's access record has no place, so the step is not taken
    /// (`503`).
    #[error("the settings step's access record could not be stored")]
    Unrecorded(#[source] crate::audit::Unrecorded),
}

impl Refusal {
    /// Returns the outcome an access record writes this refusal as: a
    /// refusal the request carries is minor, a failure of FerroTASK's own
    /// serious.
    const fn outcome(&self) -> Outcome {
        match self {
            Self::Invalid(_)
            | Self::Stale { .. }
            | Self::Forbidden(_)
            | Self::NoProposal
            | Self::UnknownGroup { .. } => Outcome::MinorFailure,
            Self::Store(_)
            | Self::Unreadable { .. }
            | Self::UnknownSchema { .. }
            | Self::Unseeded(_)
            | Self::Encode(_)
            | Self::SafeMode
            | Self::SinkUnavailable
            | Self::Unrecorded(_) => Outcome::SeriousFailure,
        }
    }
}

/// The settings service of one replica.
#[derive(Clone)]
pub struct SettingsService {
    store: Store,
    lane: Arc<Lane>,
    administrator_claim: String,
    declaration: CdrDeclaration,
    access: AccessLog,
    priorities: Option<Priorities>,
}

impl std::fmt::Debug for SettingsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsService").finish_non_exhaustive()
    }
}

/// The journal entry of one settings step.
#[derive(serde::Serialize)]
struct Entry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    step: &'static str,
    group: &'static str,
    schema_version: i32,
    replaces: Option<i64>,
    proposal: Option<i64>,
    proposer: &'a str,
    approver: Option<&'a str>,
    refuser: Option<&'a str>,
    value: &'a RawValue,
}

impl SettingsService {
    /// Creates the service over `store`, journalling through `lane` and
    /// recording each step in `access`.
    ///
    /// `administrator_claim` is the bootstrap claim no runtime role may
    /// share, and `declaration` the replica's view of the CDR's declaration
    /// of section 11.3, read at each validation, against whose missing
    /// declaration turning `unattended_clinical` on is refused.
    #[must_use]
    pub fn new(
        store: Store,
        lane: Arc<Lane>,
        administrator_claim: impl Into<String>,
        declaration: CdrDeclaration,
        access: AccessLog,
    ) -> Self {
        Self {
            store,
            lane,
            administrator_claim: administrator_claim.into(),
            declaration,
            access,
            priorities: None,
        }
    }

    /// The service with every approved change also reverting each A2b
    /// priority whose authorisation the change ended, through `priorities`
    /// (`docs/architecture.md` section 10.1).
    #[must_use]
    pub fn with_priorities(mut self, priorities: Priorities) -> Self {
        self.priorities = Some(priorities);
        self
    }

    /// Reverts what a committed change ended.
    async fn swept(&self) {
        if let Some(priorities) = &self.priorities {
            priorities.after_change().await;
        }
    }

    /// Reserves the place of a step's record before the step.
    async fn reserve(&self) -> Result<crate::audit::Place, Refusal> {
        step::reserve(&self.access)
            .await
            .map_err(Refusal::Unrecorded)
    }

    /// Stores in `place` the record of `person`'s `taken` step on its
    /// group and proposal, which ended as `ended`.
    async fn record(
        place: crate::audit::Place,
        person: &Person,
        taken: (SettingStep, Option<Group>, Option<i64>),
        ended: &Result<Committed, Refusal>,
    ) {
        let (asked, group, proposal) = taken;
        let outcome = match ended {
            Ok(_) => Outcome::Success,
            Err(refusal) => refusal.outcome(),
        };
        let access = step::access(
            Step::Setting {
                step: asked,
                group: group.map(Group::name),
                proposal,
            },
            step::operator(person, None),
            outcome,
        );
        step::settle(place, access).await;
    }

    async fn refused(&self, error: SettingsError) -> Refusal {
        match judge(&self.lane, error).await {
            Refused::SafeMode => Refusal::SafeMode,
            Refused::SinkUnavailable => Refusal::SinkUnavailable,
            Refused::Other(error) => Refusal::Store(error),
        }
    }

    fn context(&self) -> Context<'_> {
        Context {
            administrator_claim: &self.administrator_claim,
            cdr_declaration: self.declaration.state(),
        }
    }

    /// Proposes `json` as the value of `group` in place of the version
    /// `if_match`; an at-once class takes effect at once.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::Invalid`] with every failing field,
    /// [`Refusal::Stale`] for an older version, [`Refusal::Forbidden`] when
    /// the person may not propose this class, [`Refusal::SafeMode`] in safe
    /// mode or when the store's cluster identity changed, and
    /// [`Refusal::Store`] when the commit fails.
    pub async fn propose(
        &self,
        person: &Person,
        group: Group,
        if_match: i64,
        json: &str,
    ) -> Result<Committed, Refusal> {
        let place = self.reserve().await?;
        let proposed = self.proposed(person, group, if_match, json).await;
        let proposal = match &proposed {
            Ok(Committed::Proposed { proposal }) => Some(*proposal),
            _ => None,
        };
        Self::record(
            place,
            person,
            (SettingStep::Propose, Some(group), proposal),
            &proposed,
        )
        .await;
        proposed
    }

    /// Takes the proposal [`SettingsService::propose`] records.
    async fn proposed(
        &self,
        person: &Person,
        group: Group,
        if_match: i64,
        json: &str,
    ) -> Result<Committed, Refusal> {
        let value = parse(group, json, &self.context())?;
        let mut tx = self
            .store
            .pool()
            .begin()
            .await
            .map_err(SettingsError::from)?;
        lock(&mut tx).await?;
        let current = current_row(&mut tx, group).await?;
        if current.id != if_match {
            return Err(Refusal::Stale {
                group,
                current: current.id,
            });
        }
        let class = classify(&stored(group, &current)?, &value);
        if !class.may_propose(person) {
            return Err(Refusal::Forbidden(class));
        }
        let raw = RawValue::from_string(value.to_json()?)?;
        let at_once = class.at_once();
        let (state, approver, step) = if at_once {
            (State::Approved, Some(person.subject()), "approved")
        } else {
            (State::Proposed, None, "proposed")
        };
        let entry = Entry {
            kind: "setting",
            step,
            group: group.name(),
            schema_version: SCHEMA_VERSION,
            replaces: Some(current.id),
            proposal: None,
            proposer: person.subject(),
            approver,
            refuser: None,
            value: &raw,
        };
        let inserted = insert(
            &mut tx,
            NewRow {
                group: group.name(),
                schema_version: SCHEMA_VERSION,
                value: &raw,
                state,
                replaces: Some(current.id),
                proposal: None,
                proposer: person.subject(),
                approver,
                refuser: None,
            },
            &RawValue::from_string(serde_json::to_string(&entry)?)?,
            self.lane.signer(),
            self.lane.view(),
        )
        .await;
        let (id, _appended) = match inserted {
            Ok(written) => written,
            Err(error) => {
                drop(tx);
                return Err(self.refused(error).await);
            }
        };
        tx.commit().await.map_err(SettingsError::from)?;
        self.lane.committed();
        self.swept().await;
        Ok(if at_once {
            Committed::Approved { version: id }
        } else {
            Committed::Proposed { proposal: id }
        })
    }

    /// Approves the open proposal `proposal`, after validating it again
    /// against the settings current now.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::NoProposal`], [`Refusal::Stale`] when the group
    /// changed since the proposal, [`Refusal::Invalid`] when the value no
    /// longer validates, [`Refusal::Forbidden`] for the proposer or a
    /// person outside the class's approvers, and [`Refusal::Store`].
    pub async fn approve(&self, person: &Person, proposal: i64) -> Result<Committed, Refusal> {
        self.decide(person, proposal, State::Approved).await
    }

    /// Refuses the open proposal `proposal`.
    ///
    /// # Errors
    ///
    /// As [`SettingsService::approve`], with no validation.
    pub async fn refuse(&self, person: &Person, proposal: i64) -> Result<Committed, Refusal> {
        self.decide(person, proposal, State::Refused).await
    }

    /// Withdraws the open proposal `proposal`; only its proposer may.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::NoProposal`], [`Refusal::Forbidden`] for anyone
    /// but the proposer, and [`Refusal::Store`].
    pub async fn withdraw(&self, person: &Person, proposal: i64) -> Result<Committed, Refusal> {
        self.decide(person, proposal, State::Withdrawn).await
    }

    async fn decide(
        &self,
        person: &Person,
        proposal: i64,
        state: State,
    ) -> Result<Committed, Refusal> {
        let place = self.reserve().await?;
        let mut group = None;
        let decided = self.decided(person, proposal, state, &mut group).await;
        let asked = match state {
            State::Approved => SettingStep::Approve,
            State::Refused => SettingStep::Refuse,
            State::Withdrawn | State::Proposed => SettingStep::Withdraw,
        };
        Self::record(place, person, (asked, group, Some(proposal)), &decided).await;
        decided
    }

    /// Decides `proposal`, naming in `named` its group once read.
    async fn decided(
        &self,
        person: &Person,
        proposal: i64,
        state: State,
        named: &mut Option<Group>,
    ) -> Result<Committed, Refusal> {
        let mut tx = self
            .store
            .pool()
            .begin()
            .await
            .map_err(SettingsError::from)?;
        lock(&mut tx).await?;
        let Some((open, false)) = proposal_in(&mut tx, proposal).await? else {
            return Err(Refusal::NoProposal);
        };
        if open.state != State::Proposed {
            return Err(Refusal::NoProposal);
        }
        let group = Group::named(&open.group).ok_or_else(|| Refusal::UnknownGroup {
            name: open.group.clone(),
        })?;
        *named = Some(group);
        let current = current_row(&mut tx, group).await?;
        let value = stored(group, &open)?;
        let class = classify(&stored(group, &current)?, &value);
        match state {
            State::Withdrawn => {
                if person.subject() != open.proposer {
                    return Err(Refusal::Forbidden(class));
                }
            }
            State::Approved => {
                if !class.may_approve(person, &open.proposer) {
                    return Err(Refusal::Forbidden(class));
                }
                if open.replaces != Some(current.id) {
                    return Err(Refusal::Stale {
                        group,
                        current: current.id,
                    });
                }
                crate::settings::validate::validate(&value, &self.context())?;
            }
            State::Refused | State::Proposed => {
                if !class.may_approve(person, &open.proposer) {
                    return Err(Refusal::Forbidden(class));
                }
            }
        }
        let raw = RawValue::from_string(open.value.clone())?;
        let approver = (state == State::Approved).then(|| person.subject());
        let refuser = (state == State::Refused).then(|| person.subject());
        let entry = Entry {
            kind: "setting",
            step: state.name(),
            group: group.name(),
            schema_version: open.schema_version,
            replaces: open.replaces,
            proposal: Some(proposal),
            proposer: &open.proposer,
            approver,
            refuser,
            value: &raw,
        };
        let inserted = insert(
            &mut tx,
            NewRow {
                group: group.name(),
                schema_version: open.schema_version,
                value: &raw,
                state,
                replaces: open.replaces,
                proposal: Some(proposal),
                proposer: &open.proposer,
                approver,
                refuser,
            },
            &RawValue::from_string(serde_json::to_string(&entry)?)?,
            self.lane.signer(),
            self.lane.view(),
        )
        .await;
        let (id, _appended) = match inserted {
            Ok(written) => written,
            Err(error) => {
                drop(tx);
                return Err(self.refused(error).await);
            }
        };
        tx.commit().await.map_err(SettingsError::from)?;
        self.lane.committed();
        self.swept().await;
        Ok(match state {
            State::Approved => Committed::Approved { version: id },
            State::Refused => Committed::Refused,
            State::Withdrawn | State::Proposed => Committed::Withdrawn,
        })
    }
}

async fn current_row(tx: &mut sqlx::PgConnection, group: Group) -> Result<Row, Refusal> {
    current_in(tx, group.name())
        .await?
        .ok_or(Refusal::Unseeded(group))
}

fn stored(group: Group, row: &Row) -> Result<GroupValue, Refusal> {
    if row.schema_version != SCHEMA_VERSION {
        return Err(Refusal::UnknownSchema {
            group,
            version: row.schema_version,
        });
    }
    typed(group, &row.value).map_err(|field| Refusal::Unreadable { group, field })
}
