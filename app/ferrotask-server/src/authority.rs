// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run-time checks of an unattended `score` commit
//! (`docs/architecture.md` sections 10.1 to 10.3).
//!
//! [`Authority::standing`] reads, in the act's own transaction, the grant
//! on the program, the switch, the CDR's declaration, the halts, both
//! ceilings and whether every input was read present, and returns the
//! grant when every check passes and every condition that failed
//! otherwise, for the evaluation's result to name. No specification
//! governs this: our own design under owner decision 9.

use ferrotask_store::artefact::{self, ApprovalState, ArtefactError, HeldGrant};
use ferrotask_store::halt::{self, HaltError};
use ferrotask_store::settings::{self as stored_settings, SettingsError};
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use sqlx::PgConnection;

use crate::declaration::CdrDeclaration;
use ferrotask_operator_api::settings::schema::Automation;

/// A check that could not be read; its transaction commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceError {
    /// The artefact's approval or grant could not be read.
    #[error(transparent)]
    Artefact(#[from] ArtefactError),
    /// The halts in force could not be read.
    #[error(transparent)]
    Halt(#[from] HaltError),
    /// The `automation` setting could not be read.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// A stored setting, module or deployment does not read.
    #[error("a stored setting, module or deployment does not read")]
    Json(#[from] serde_json::Error),
    /// A statement failed.
    #[error("an authorisation statement failed")]
    Store(#[from] sqlx::Error),
}

/// Why an unattended commit was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unmet {
    /// No grant on the program names `score`.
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

/// The run-time checks of one replica.
#[derive(Clone)]
pub struct Authority {
    declaration: CdrDeclaration,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authority").finish_non_exhaustive()
    }
}

/// The module's ceiling as its canonical bytes state it; `proposal` when
/// absent (CDS 3.0.0 draft master03, `DECISION_MODULE.automation_ceiling`).
#[derive(serde::Deserialize)]
struct ModuleCeiling {
    #[serde(default)]
    automation_ceiling: Option<AutomationCeiling>,
}

/// The deployment's ceiling for the module it serves; `proposal` when its
/// settings name none (CDS 3.0.0 draft master03).
#[derive(serde::Deserialize)]
struct DeploymentCeiling {
    #[serde(default)]
    automation_ceiling: Option<AutomationCeiling>,
}

impl Authority {
    /// The checks, reading the CDR's declaration from `declaration`.
    #[must_use]
    pub fn new(declaration: CdrDeclaration) -> Self {
        Self { declaration }
    }

    /// Runs the checks of section 10.3 for an unattended `score` commit of
    /// the output `output` on the program `program` inside `tx`. Returns
    /// the grant that covers the output when every check passes, and
    /// otherwise every condition that failed.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when a read fails.
    pub async fn standing(
        &self,
        tx: &mut PgConnection,
        (artefact, templates): (&[u8; 32], &[[u8; 32]]),
        output: &str,
        inputs_present: bool,
    ) -> Result<Result<HeldGrant, Vec<Unmet>>, ServiceError> {
        let mut unmet = Vec::new();
        let grant = match artefact::state(&mut *tx, artefact).await? {
            ApprovalState::Retired => {
                unmet.push(Unmet::Retired);
                None
            }
            ApprovalState::Draft => None,
            ApprovalState::Approved => artefact::grant(&mut *tx, artefact, templates, Some(output))
                .await?
                .filter(|held| held.actions.iter().any(|named| named == "score")),
        };
        let deployed = deployment_ceilings(&mut *tx, artefact).await?;
        if !unmet.contains(&Unmet::Retired) && (grant.is_none() || deployed.is_none()) {
            unmet.push(Unmet::Grant);
        }
        if halt::in_force(&mut *tx).await?.halts(artefact) {
            unmet.push(Unmet::Halted);
        }
        let canonical: Vec<u8> =
            sqlx::query_scalar("SELECT canonical FROM artefact WHERE content_hash = $1")
                .bind(artefact.as_slice())
                .fetch_one(&mut *tx)
                .await?;
        let module = serde_json::from_slice::<ModuleCeiling>(&canonical)?;
        if module.automation_ceiling != Some(AutomationCeiling::UnattendedDerived)
            || deployed != Some(true)
        {
            unmet.push(Unmet::Ceiling);
        }
        let switch = match stored_settings::current_in(&mut *tx, "automation").await? {
            Some(row) => serde_json::from_str::<Automation>(&row.value)?.unattended_clinical,
            None => false,
        };
        if !switch {
            unmet.push(Unmet::Switch);
        }
        if !self.declaration.binds_system_caller() {
            unmet.push(Unmet::Declaration);
        }
        if !inputs_present {
            unmet.push(Unmet::Inputs);
        }
        match grant {
            Some(grant) if unmet.is_empty() => Ok(Ok(grant)),
            _ => Ok(Err(unmet)),
        }
    }
}

/// Whether a current deployment of `artefact` sets the ceiling
/// `unattended_derived`; `None` when no deployment serves it.
async fn deployment_ceilings(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<Option<bool>, ServiceError> {
    let deployed: Vec<String> = sqlx::query_scalar(
        "SELECT settings::text FROM (SELECT DISTINCT ON (deployment_id) artefact_hash, settings, \
           withdrawn FROM deployment ORDER BY deployment_id, version DESC) current \
         WHERE artefact_hash = $1 AND NOT withdrawn",
    )
    .bind(artefact.as_slice())
    .fetch_all(&mut *conn)
    .await?;
    if deployed.is_empty() {
        return Ok(None);
    }
    let mut derived = false;
    for settings in &deployed {
        let read: DeploymentCeiling = serde_json::from_str(settings)?;
        derived |= read.automation_ceiling == Some(AutomationCeiling::UnattendedDerived);
    }
    Ok(Some(derived))
}
