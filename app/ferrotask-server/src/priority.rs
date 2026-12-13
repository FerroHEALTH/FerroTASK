// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The A2b worklist priority of `docs/architecture.md` sections 10.1 to
//! 10.3: the unattended act that sets it, its revert once its authorisation
//! ends, and a clinician's reset and pin clear.
//!
//! [`Priorities::apply`] runs the run-time checks of section 10.3 in the
//! act's own transaction (the grant on the program, the switch read there,
//! the CDR's declaration, the halts, both ceilings and every input read
//! present) and sets the output's code on the subject's open tasks only
//! when they all pass; otherwise nothing changes and the conditions that
//! failed are returned, for the evaluation's decision record to name as an
//! A2a proposal. [`Priorities::sweep`] judges every applied value against
//! the same conditions and reverts, in its own transaction, each one whose
//! authorisation a withdrawal, a lapse, a retirement, a halt, a lowered
//! ceiling, the switch turned off or a lost declaration has ended. It runs
//! after each such change and on every scheduler tick, so a missed run
//! leaves a value for one tick at most. No specification governs this: our
//! own design under owner decision 9.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use ferrotask_engine::automation::class::A2bAction;
use ferrotask_engine::automation::run::{
    Deployment, GrantStanding, RevertCause, Standing, revert_cause,
};
use ferrotask_engine::worklist::Priority;
use ferrotask_store::artefact::{self, ApprovalState, ArtefactError, HeldGrant};
use ferrotask_store::contest::{self, ContestError, Reverts};
use ferrotask_store::halt::{self, HaltError};
use ferrotask_store::priority::{self, Applying, LiveValue, PriorityError, Reverted, Reverting};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::settings::{self as stored_settings, SettingsError};
use ferrotask_store::store::Store;
use jiff::ZonedDateTime;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_rm::v1_2::common::generic::party_identified::{PartyIdentified, PartyIdentifiedData};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::declaration::{CdrDeclaration, Declaration};
use crate::settings::schema::Automation;

/// The data category an A2b priority's events follow.
pub const DATA_CATEGORY: &str = "default";

/// A priority step that was not taken; its transaction committed nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceError {
    /// The store refused a read or write.
    #[error(transparent)]
    Priority(#[from] PriorityError),
    /// The artefact's approval or grant could not be read.
    #[error(transparent)]
    Artefact(#[from] ArtefactError),
    /// The halts in force could not be read.
    #[error(transparent)]
    Halt(#[from] HaltError),
    /// The `automation` setting could not be read.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// A contested value could not be reverted.
    #[error(transparent)]
    Contest(#[from] ContestError),
    /// A stored setting, module or deployment does not read.
    #[error("a stored setting, module or deployment does not read")]
    Json(#[from] serde_json::Error),
    /// A statement or the transaction failed.
    #[error("a priority statement failed")]
    Store(#[from] sqlx::Error),
}

/// Why an unattended act was not applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unmet {
    /// No grant on the program names `worklist_priority`.
    Grant,
    /// The artefact is retired.
    Retired,
    /// The artefact or every artefact is halted.
    Halted,
    /// The module's or the deployment's ceiling is below
    /// `unattended_derived`, or no deployment serves the artefact.
    Ceiling,
    /// The deployment switch is off.
    Switch,
    /// The CDR has not declared that it binds a system caller.
    Declaration,
    /// An input or data requirement was not read present.
    Inputs,
}

/// One unattended act to make: a present `worklist_priority` value of one
/// evaluation for one subject.
#[derive(Clone, Copy)]
pub struct Act<'a> {
    /// The subject's key.
    pub subject: &'a SubjectKey,
    /// The output's code.
    pub code: Priority,
    /// The module's content hash.
    pub artefact_hash: &'a [u8; 32],
    /// The OPT hashes of the program the evaluation ran.
    pub template_hashes: &'a [[u8; 32]],
    /// The evaluation's decision record.
    pub decision_record: &'a str,
    /// Whether every input and data requirement was read present and none
    /// unknown (CDS 3.0.0 draft master13, `A-INPUTS`).
    pub inputs_present: bool,
    /// The instant of the act.
    pub now: &'a ZonedDateTime,
}

impl std::fmt::Debug for Act<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Act")
            .field("code", &self.code)
            .field("inputs_present", &self.inputs_present)
            .finish_non_exhaustive()
    }
}

/// What an unattended act did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It ran under the grant and set the priority of these tasks.
    Applied {
        /// The grant.
        grant_id: i64,
        /// The grant's approver.
        approver: String,
        /// The tasks whose priority it set.
        tasks: Vec<Uuid>,
    },
    /// It changed nothing: these conditions failed, and the derived value
    /// goes to a person as a proposal.
    Proposed(Vec<Unmet>),
}

/// What a sweep reverted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    /// The acts reverted, by cause.
    pub reverted: BTreeMap<RevertCause, usize>,
    /// The tasks among them that got their prior priority back.
    pub set_back: usize,
}

/// The A2b worklist priority service of one replica.
#[derive(Clone)]
pub struct Priorities {
    store: Store,
    kek: Arc<Kek>,
    service: PartyProxy,
    declaration: CdrDeclaration,
}

impl std::fmt::Debug for Priorities {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Priorities").finish_non_exhaustive()
    }
}

/// The module's intended use as its canonical bytes state it.
#[derive(serde::Deserialize)]
struct ModuleUse {
    intended_use: ModuleCeiling,
}

/// The module's ceiling (CDS 3.0.0 draft master03, `INTENDED_USE`).
#[derive(serde::Deserialize)]
struct ModuleCeiling {
    automation_ceiling: AutomationCeiling,
}

/// The deployment's ceiling for the module it serves; `proposal` when its
/// settings name none (CDS 3.0.0 draft master03).
#[derive(serde::Deserialize)]
struct DeploymentCeiling {
    #[serde(default)]
    automation_ceiling: Option<AutomationCeiling>,
}

/// What the run-time checks read of one artefact, in one transaction.
#[derive(Debug, Clone, Copy)]
struct Facts {
    grant: GrantStanding,
    halted: bool,
    ceilings: bool,
}

impl Priorities {
    /// The service over `store`, opening sealed task records with subject
    /// keys wrapped under `kek`, acting as the service identity `client_id`
    /// and reading the CDR's declaration from `declaration`.
    #[must_use]
    pub fn new(store: Store, kek: Arc<Kek>, client_id: &str, declaration: CdrDeclaration) -> Self {
        let service = PartyProxy::from(PartyIdentified::from(PartyIdentifiedData {
            external_ref: None,
            name: Some(client_id.to_owned()),
            identifiers: None,
        }));
        Self {
            store,
            kek,
            service,
            declaration,
        }
    }

    /// Reads, inside `conn`, where the grant `grant_id` on the program of
    /// `artefact` against `templates` stands, whether the artefact is
    /// halted, and whether both ceilings are `unattended_derived` for a
    /// deployment that serves it.
    async fn facts(
        conn: &mut PgConnection,
        (artefact, templates): (&[u8; 32], &[[u8; 32]]),
        action: A2bAction,
        grant_id: Option<i64>,
    ) -> Result<Facts, ServiceError> {
        let grant = match artefact::state(&mut *conn, artefact).await? {
            ApprovalState::Retired => GrantStanding::Retired,
            ApprovalState::Draft => GrantStanding::Lapsed,
            ApprovalState::Approved => {
                match artefact::grant(&mut *conn, artefact, templates).await? {
                    Some(held)
                        if held
                            .actions
                            .iter()
                            .any(|named| named.as_str() == action.class().as_str())
                            && grant_id.is_none_or(|id| id == held.id) =>
                    {
                        GrantStanding::Held
                    }
                    _ => match grant_id {
                        Some(id) if artefact::withdrawn(&mut *conn, id).await? => {
                            GrantStanding::Withdrawn
                        }
                        _ => GrantStanding::Lapsed,
                    },
                }
            }
        };
        let halted = halt::in_force(&mut *conn).await?.halts(artefact);
        let canonical: Vec<u8> =
            sqlx::query_scalar("SELECT canonical FROM artefact WHERE content_hash = $1")
                .bind(artefact.as_slice())
                .fetch_one(&mut *conn)
                .await?;
        let module = serde_json::from_slice::<ModuleUse>(&canonical)?.intended_use;
        let deployed: Vec<String> = sqlx::query_scalar(
            "SELECT settings::text FROM (SELECT DISTINCT ON (deployment_id) artefact_hash, settings \
               FROM deployment ORDER BY deployment_id, version DESC) current \
             WHERE artefact_hash = $1",
        )
        .bind(artefact.as_slice())
        .fetch_all(&mut *conn)
        .await?;
        let mut deployment_ceiling = false;
        for settings in &deployed {
            let read: DeploymentCeiling = serde_json::from_str(settings)?;
            deployment_ceiling |=
                read.automation_ceiling == Some(AutomationCeiling::UnattendedDerived);
        }
        Ok(Facts {
            grant: if deployed.is_empty() && grant == GrantStanding::Held {
                GrantStanding::Lapsed
            } else {
                grant
            },
            halted,
            ceilings: module.automation_ceiling == AutomationCeiling::UnattendedDerived
                && deployment_ceiling,
        })
    }

    /// Reads the `automation` setting's switch inside `conn`.
    async fn switch(conn: &mut PgConnection) -> Result<bool, ServiceError> {
        Ok(
            match stored_settings::current_in(conn, "automation").await? {
                Some(row) => serde_json::from_str::<Automation>(&row.value)?.unattended_clinical,
                None => false,
            },
        )
    }

    /// Runs the checks of section 10.3 for an unattended act of `action` on
    /// the program `program` inside `tx`: the grant on the program, the
    /// switch read there, the CDR's declaration, the halts, both ceilings
    /// and every input read present. Returns the grant when every check
    /// passes, and otherwise every condition that failed.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when a read fails.
    pub async fn standing(
        &self,
        tx: &mut PgConnection,
        action: A2bAction,
        program: (&[u8; 32], &[[u8; 32]]),
        inputs_present: bool,
    ) -> Result<Result<HeldGrant, Vec<Unmet>>, ServiceError> {
        let facts = Self::facts(&mut *tx, program, action, None).await?;
        let switch = Self::switch(&mut *tx).await?;
        let mut unmet = Vec::new();
        match facts.grant {
            GrantStanding::Held => {}
            GrantStanding::Retired => unmet.push(Unmet::Retired),
            GrantStanding::Withdrawn | GrantStanding::Lapsed => unmet.push(Unmet::Grant),
        }
        if facts.halted {
            unmet.push(Unmet::Halted);
        }
        if !facts.ceilings {
            unmet.push(Unmet::Ceiling);
        }
        if !switch {
            unmet.push(Unmet::Switch);
        }
        if !self.declaration.binds_system_caller() {
            unmet.push(Unmet::Declaration);
        }
        if !inputs_present {
            unmet.push(Unmet::Inputs);
        }
        let grant = artefact::grant(&mut *tx, program.0, program.1).await?;
        match (grant, unmet.is_empty()) {
            (Some(grant), true) => Ok(Ok(grant)),
            _ => Ok(Err(unmet)),
        }
    }

    /// Makes one unattended act: in one transaction it runs the checks of
    /// section 10.3 and, when every one passes, sets the code on the
    /// subject's open tasks that no reset or contest pins.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when a read or write fails; nothing is
    /// stored.
    pub async fn apply(&self, act: &Act<'_>) -> Result<Outcome, ServiceError> {
        let mut tx = self.store.pool().begin().await?;
        let grant = match self
            .standing(
                &mut tx,
                A2bAction::WorklistPriority,
                (act.artefact_hash, act.template_hashes),
                act.inputs_present,
            )
            .await?
        {
            Ok(grant) => grant,
            Err(unmet) => return Ok(Outcome::Proposed(unmet)),
        };
        let tasks = priority::apply(
            &mut tx,
            &Applying {
                subject: act.subject,
                code: act.code,
                artefact_hash: act.artefact_hash,
                grant_id: grant.id,
                template_hashes: act.template_hashes,
                decision_record: act.decision_record,
                now: act.now,
                service: &self.service,
                data_category: DATA_CATEGORY,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(Outcome::Applied {
            grant_id: grant.id,
            approver: grant.approver,
            tasks,
        })
    }

    /// Reverts every applied value whose authorisation has ended, each act
    /// in its own transaction, at `now`, then every value of a contested
    /// decision still in place, as after a journal replay applied the
    /// contest again.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] for the first act that could not be judged
    /// or reverted; the acts reverted before it stay reverted.
    pub async fn sweep(&self, now: &ZonedDateTime) -> Result<Swept, ServiceError> {
        let mut tx = self.store.pool().begin().await?;
        let values = priority::live_values(&mut tx).await?;
        let switch = Self::switch(&mut tx).await?;
        let mut ended: BTreeMap<Program<'_>, bool> = BTreeMap::new();
        for value in &values {
            if let Entry::Vacant(slot) = ended.entry(Program::of(value)) {
                let cause = self.cause(&mut tx, *slot.key(), switch).await?;
                slot.insert(cause.is_some());
            }
        }
        tx.commit().await?;
        let mut swept = Swept::default();
        for value in &values {
            if ended.get(&Program::of(value)) != Some(&true) {
                continue;
            }
            // NOTE: no specification governs this: our own design; the revert's own transaction judges the program again, so a standing restored since the read reverts nothing.
            let mut tx = self.store.pool().begin().await?;
            let switch = Self::switch(&mut tx).await?;
            let Some(cause) = self.cause(&mut tx, Program::of(value), switch).await? else {
                continue;
            };
            if self.revert(&mut tx, value, cause, now).await? == Reverted::SetBack {
                swept.set_back = swept.set_back.saturating_add(1);
            }
            tx.commit().await?;
            let count = swept.reverted.entry(cause).or_default();
            *count = count.saturating_add(1);
        }
        let mut tx = self.store.pool().begin().await?;
        let set_back = contest::revert_contested(
            &mut tx,
            &self.kek,
            None,
            &Reverts {
                now,
                service: &self.service,
                data_category: DATA_CATEGORY,
            },
        )
        .await?;
        tx.commit().await?;
        if !set_back.is_empty() {
            let count = swept.reverted.entry(RevertCause::Contest).or_default();
            *count = count.saturating_add(set_back.len());
            swept.set_back = swept.set_back.saturating_add(set_back.len());
        }
        Ok(swept)
    }

    /// Sweeps at the database clock's instant after a change that may end
    /// an authorisation committed; a failure is logged, and the next
    /// scheduler tick sweeps again.
    pub async fn after_change(&self) {
        let now: Result<i64, sqlx::Error> =
            sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
                .fetch_one(self.store.pool())
                .await;
        let now = match now.map(jiff::Timestamp::from_microsecond) {
            Ok(Ok(now)) => now.to_zoned_datetime(jiff::tz::TimeZone::UTC),
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "the database clock read no instant; the next tick sweeps");
                return;
            }
            Err(error) => {
                tracing::warn!(error = %error, "the database clock could not be read; the next tick sweeps");
                return;
            }
        };
        if let Err(error) = self.sweep(&now).await {
            tracing::warn!(error = %error, "the A2b priority sweep after a change failed; the next tick sweeps");
        }
    }

    /// Why the authorisation of a value applied under `program` has ended,
    /// read inside `conn` with the `automation` switch at `switch`; `None`
    /// while every condition of section 10.1 still holds.
    async fn cause(
        &self,
        conn: &mut PgConnection,
        program: Program<'_>,
        switch: bool,
    ) -> Result<Option<RevertCause>, ServiceError> {
        let facts = Self::facts(
            &mut *conn,
            (program.artefact_hash, program.template_hashes),
            A2bAction::WorklistPriority,
            Some(program.grant_id),
        )
        .await?;
        Ok(revert_cause(Standing {
            grant: facts.grant,
            halted: facts.halted,
            ceilings: facts.ceilings,
            deployment: Deployment {
                unattended_clinical: switch,
                // NOTE: docs/architecture.md section 10.1: a lost declaration reverts at the check that finds it missing.
                cdr_binds_system_caller: self.declaration.state() != Declaration::Undeclared,
            },
        }))
    }

    async fn revert(
        &self,
        tx: &mut PgConnection,
        value: &LiveValue,
        cause: RevertCause,
        now: &ZonedDateTime,
    ) -> Result<Reverted, ServiceError> {
        Ok(priority::revert(
            tx,
            &self.kek,
            &Reverting {
                value,
                cause,
                now,
                service: &self.service,
                data_category: DATA_CATEGORY,
            },
        )
        .await?)
    }
}

/// The program and grant a live value was applied under: every value of one
/// program stands or falls together, so a sweep judges each program once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Program<'a> {
    artefact_hash: &'a [u8; 32],
    template_hashes: &'a [[u8; 32]],
    grant_id: i64,
}

impl<'a> Program<'a> {
    fn of(value: &'a LiveValue) -> Self {
        Self {
            artefact_hash: &value.artefact_hash,
            template_hashes: &value.template_hashes,
            grant_id: value.grant_id,
        }
    }
}
