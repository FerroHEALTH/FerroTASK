// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The re-evaluation of deployed decision modules for their `score` outputs
//! under FerroTASK's service identity (`docs/architecture.md` sections
//! 10.1, 10.3 and 11.3).
//!
//! A module is evaluated again for an EHR only on new inputs: a change or a
//! poll that touches one of its data requirements for that EHR, or a new
//! task execution of that EHR, each a durable mark of the store
//! (`ferrotask_store::reevaluation`). [`Reevaluator::drain`] takes the marks
//! on each scheduler tick and evaluates every marked module that has a
//! `score` output, reading the CDR under the service identity alone. A
//! present value goes through [`Scores::prepare`], which runs the run-time
//! checks of section 10.3 in its own transaction. A value the checks refuse
//! goes to a person as a proposal, its automation refusal code (CDS 3.0.0
//! draft master13, or FerroTASK's own for a halt, the switch or the CDR's
//! declaration) recorded as a message of the result. A result with a score
//! committed or proposed, or a card or an action, is kept as the sealed
//! decision record of its `uid`, and each score that passes is
//! written as a commit point beside it, under the key of its cause
//! ([`crate::cause`]), whose act joins that record's chain
//! as its `UNATTENDED_ACT_RECORD` once the CDR holds it (master03). An act
//! is held whenever the evaluation read an input absent, unknown or from a
//! draft composition (`A-INPUTS`). A score whose cause made the newest one
//! of its module and output is made already, and nothing is written for it. A mark whose evaluation fails stays for
//! the next tick. No specification governs the triggers and the drain: our
//! own design.

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cds::evaluate::Evaluation;
use ferrotask_cds::evaluate::retrieve::Basis;
use ferrotask_cds::service::emits;
use ferrotask_engine::cdr::EhrId;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::commit::score::{Due, iteration};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::reevaluation::{self, Mark};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use uuid::Uuid;

use crate::audit::cdr::Recorded;
use crate::authority::{Authority, Unmet};
use crate::cause::Cause;
use crate::commit::Composed;
use crate::hooks::catalog::{Deployed, StoreCatalog};
use crate::hooks::evaluate::{Ask, evaluate};
use crate::hooks::terminology::Terminologies;
use crate::score::{POINT, Prepared, Scores, Scoring};
use crate::settings::snapshot::SettingsCache;
use ferrotask_operator_api::settings::schema::Locale;

/// The most marks one drain takes, so a backlog never starves the tick.
pub const MARKS_PER_DRAIN: i64 = 16;

/// A drain that could not run; the marks it held stay for the next tick.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReevaluateError {
    /// The store refused a statement.
    #[error("a re-evaluation statement failed")]
    Store(#[from] sqlx::Error),
    /// The deployed modules could not be read.
    #[error(transparent)]
    Catalog(#[from] crate::hooks::catalog::CatalogError),
}

/// What one drain did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drained {
    /// The modules evaluated.
    pub evaluated: usize,
    /// The values sent to a person instead.
    pub proposed: usize,
    /// The scores written as commit points, for the commit lane.
    pub intended: usize,
    /// The marks left for the next tick, their evaluation having failed.
    pub left: usize,
    /// Whether the drain took a full batch and evaluated at least one
    /// mark of it, so more marks may wait.
    pub full: bool,
}

/// The re-evaluation of one replica.
pub struct Reevaluator {
    store: Store,
    settings: Arc<SettingsCache>,
    catalog: Arc<StoreCatalog>,
    cdr: Recorded<ItsRestCdr>,
    client_id: String,
    kek: Arc<Kek>,
    scores: Scores,
    terminologies: Terminologies,
    tzdb_version: String,
}

impl std::fmt::Debug for Reevaluator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reevaluator")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// What a [`Reevaluator`] is built from.
pub struct Parts {
    /// The store, as the application role.
    pub store: Store,
    /// The runtime settings.
    pub settings: Arc<SettingsCache>,
    /// The deployed modules.
    pub catalog: Arc<StoreCatalog>,
    /// The CDR port of the service identity, every call recorded.
    pub cdr: Recorded<ItsRestCdr>,
    /// The service identity's client id, who acts.
    pub client_id: String,
    /// The key-encryption key every subject key is wrapped under.
    pub kek: Arc<Kek>,
    /// The run-time checks of an unattended score.
    pub authority: Authority,
    /// The IANA time zone database version every result names.
    pub tzdb_version: String,
}

impl std::fmt::Debug for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parts").finish_non_exhaustive()
    }
}

impl Reevaluator {
    /// Returns the re-evaluation over `parts`.
    #[must_use]
    pub fn new(parts: Parts) -> Self {
        let scores = Scores::new(parts.store.clone(), parts.authority, &parts.client_id);
        Self {
            store: parts.store,
            settings: parts.settings,
            catalog: parts.catalog,
            cdr: parts.cdr,
            client_id: parts.client_id,
            kek: parts.kek,
            scores,
            terminologies: Terminologies::default(),
            tzdb_version: parts.tzdb_version,
        }
    }

    /// Takes up to [`MARKS_PER_DRAIN`] marks and evaluates each marked
    /// module with a `score` output for the mark's EHR, at
    /// `now`.
    ///
    /// # Errors
    ///
    /// Returns [`ReevaluateError`] when the marks or the deployed modules
    /// cannot be read; a mark whose own evaluation fails is logged and stays.
    pub async fn drain(&self, now: &jiff::ZonedDateTime) -> Result<Drained, ReevaluateError> {
        let mut drained = Drained::default();
        let mut tx = self.store.pool().begin().await?;
        let marks = reevaluation::take(&mut tx, MARKS_PER_DRAIN).await?;
        if marks.is_empty() {
            return Ok(drained);
        }
        let deployed = self.catalog.deployed().await?;
        for mark in &marks {
            match self.mark(&mut tx, mark, &deployed, now, &mut drained).await {
                Ok(()) => reevaluation::done(&mut tx, mark.id).await?,
                Err(failure) => {
                    tracing::warn!(reason = %failure, "a re-evaluation failed; its mark stays for the next tick");
                    drained.left = drained.left.saturating_add(1);
                }
            }
        }
        drained.full = drained.left < marks.len()
            && i64::try_from(marks.len()).is_ok_and(|taken| taken >= MARKS_PER_DRAIN);
        tx.commit().await?;
        Ok(drained)
    }

    /// Evaluates the modules `mark` names for its EHR.
    async fn mark(
        &self,
        tx: &mut sqlx::PgConnection,
        mark: &Mark,
        deployed: &[Deployed],
        now: &jiff::ZonedDateTime,
        drained: &mut Drained,
    ) -> Result<(), Failed> {
        let Some((key, ehr)) = subject::with_ehr(&mut *tx, mark.key_id, &self.kek)
            .await
            .map_err(|error| Failed::Store(Box::new(error)))?
        else {
            return Ok(());
        };
        let ehr = EhrId::new(ehr);
        let snapshot = self
            .settings
            .current()
            .map_err(|error| Failed::Store(Box::new(error)))?;
        for module in deployed.iter().filter(|module| {
            mark.artefact_hash
                .as_deref()
                .is_none_or(|hash| hash == module.module.content_hash().as_slice())
                && has_score(module)
        }) {
            let evaluation = evaluate(
                Ask {
                    module: &module.module,
                    parameters: &module.parameters,
                    snapshot: &snapshot,
                    ehr: Some(&ehr),
                    requested_by: self.client_id.clone(),
                    hook: None,
                    terminologies: &self.terminologies,
                    engine: (
                        &format!("ferrotask {}", env!("CARGO_PKG_VERSION")),
                        &self.tzdb_version,
                    ),
                },
                &self.cdr,
            )
            .await
            .map_err(|failure| Failed::Evaluation(Box::new(failure)))?;
            drained.evaluated = drained.evaluated.saturating_add(1);
            let on = On {
                key: &key,
                ehr: &ehr,
                locale: &snapshot.groups().locale,
                now,
            };
            self.act(module, &on, evaluation, drained).await?;
        }
        Ok(())
    }

    /// Prepares the score commits of one evaluation and keeps its result as
    /// its decision record when a score is committed or goes to a person, or
    /// the result emits a card or an action (CDS 3.0.0 draft master10, "Kept
    /// results and decision records").
    async fn act(
        &self,
        module: &Deployed,
        on: &On<'_>,
        evaluation: Evaluation,
        drained: &mut Drained,
    ) -> Result<(), Failed> {
        let mut result = evaluation.result;
        let proposed = drained.proposed;
        let points = self
            .score(
                module,
                on,
                &mut result,
                (&evaluation.basis, evaluation.inputs_present),
                drained,
            )
            .await?;
        if points.is_empty() && drained.proposed == proposed && !emits(&result) {
            return Ok(());
        }
        self.keep(on.key, module, &result, &points).await
    }

    /// Prepares the commit of each `score` output of `module` (CDS 3.0.0
    /// draft master03), recording each refusal with `result`.
    async fn score(
        &self,
        module: &Deployed,
        on: &On<'_>,
        result: &mut EvaluationResult,
        (basis, inputs_present): (&Basis, bool),
        drained: &mut Drained,
    ) -> Result<Vec<Composed>, Failed> {
        let hash = module.module.content_hash();
        let named = module.module.module().id.value.as_str();
        let mut points = Vec::new();
        let mut found = None;
        for output in module
            .module
            .module()
            .outputs
            .iter()
            .flatten()
            .filter(|output| output.action_class == Some(ActionClass::Score))
        {
            let Some(written) = present(result, &output.name) else {
                refuse(
                    result,
                    &output.name,
                    "A-VALUE",
                    "the output's value is absent or unknown",
                );
                drained.proposed = drained.proposed.saturating_add(1);
                continue;
            };
            let cause = match found.take() {
                Some(cause) => cause,
                None => Cause::of(basis, (named, &hash), on.ehr, &self.cdr)
                    .await
                    .map_err(|error| Failed::Cause(Box::new(error)))?,
            };
            let id = cause
                .id(on.key, &hash, &output.name, &written)
                .map_err(|error| Failed::Cause(Box::new(error)))?;
            let caused_at = cause.newest();
            found = Some(cause);
            let Some(iteration) = iteration(
                self.store.pool(),
                Due {
                    key_id: on.key.key_id(),
                    module: &hash,
                    output: &output.name,
                    cause: id,
                },
            )
            .await
            .map_err(|error| Failed::Store(Box::new(error)))?
            else {
                continue;
            };
            let key = CommitKey::new(id, output.name.as_str(), POINT, iteration)
                .map_err(|error| Failed::Cause(Box::new(error)))?;
            let prepared = self
                .scores
                .prepare(&Scoring {
                    module,
                    output,
                    written: &written,
                    key: &key,
                    caused_at,
                    result,
                    ehr: on.ehr,
                    inputs_present,
                    locale: on.locale,
                    now: on.now,
                })
                .await
                .map_err(|error| Failed::Store(Box::new(error)))?;
            match prepared {
                Prepared::Point(point) => {
                    drained.intended = drained.intended.saturating_add(1);
                    points.push(*point);
                }
                Prepared::Refused(refusals) => {
                    drained.proposed = drained.proposed.saturating_add(1);
                    for (code, detail) in refusals {
                        refuse(result, &output.name, code, detail);
                    }
                }
            }
        }
        Ok(points)
    }

    /// Keeps `result` sealed under `key` and writes each score's commit
    /// point, in one transaction.
    async fn keep(
        &self,
        key: &SubjectKey,
        module: &Deployed,
        result: &EvaluationResult,
        points: &[Composed],
    ) -> Result<(), Failed> {
        let store = |error: Box<dyn std::error::Error + Send + Sync>| Failed::Store(error);
        let uid = Uuid::parse_str(result.uid.value()).map_err(|error| store(Box::new(error)))?;
        let body = crate::evaluation::canonical(result).map_err(|error| store(Box::new(error)))?;
        let mut tx = self
            .store
            .pool()
            .begin()
            .await
            .map_err(|error| store(Box::new(error)))?;
        decision::write(
            &mut tx,
            key,
            &NewRecord {
                uid,
                artefact_kind: ArtefactKind::Cds,
                data_category: &module.deployment.category(),
                body: &body,
            },
        )
        .await
        .map_err(|error| store(Box::new(error)))?;
        for point in points {
            ferrotask_store::commit::record(&mut tx, key, &point.point())
                .await
                .map_err(|error| store(Box::new(error)))?;
        }
        tx.commit().await.map_err(|error| store(Box::new(error)))?;
        Ok(())
    }
}

/// Why one mark's evaluation failed.
#[derive(Debug, thiserror::Error)]
enum Failed {
    /// The store refused a read or write.
    #[error("the store refused a re-evaluation step")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// What the score rests on was not found.
    #[error("the cause of a score was not found")]
    Cause(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The evaluation failed.
    #[error("the evaluation failed")]
    Evaluation(#[source] Box<crate::hooks::answer::Failure>),
}

/// Where one evaluation acts: the subject, its EHR, the locale and the
/// instant.
struct On<'a> {
    key: &'a SubjectKey,
    ehr: &'a EhrId,
    locale: &'a Locale,
    now: &'a jiff::ZonedDateTime,
}

/// The written value of `output` in `result` when it is present, as its
/// canonical JSON (master10, `OUTPUT_VALUE.value`).
fn present(result: &EvaluationResult, output: &str) -> Option<String> {
    let value = result
        .outputs
        .iter()
        .flatten()
        .find(|value| value.name == output)
        .filter(|value| value.state == ValueState::Present)?
        .value
        .as_deref()?;
    // NOTE: a value with no canonical form is no present value, which the act refuses with A-VALUE.
    String::from_utf8(ferrotask_tp::canonical::jcs_data(value).ok()?).ok()
}

/// Whether `module` has an output of class `score`.
fn has_score(module: &Deployed) -> bool {
    module
        .module
        .module()
        .outputs
        .iter()
        .flatten()
        .any(|output| output.action_class == Some(ActionClass::Score))
}

/// The code and text of a run-time check that failed: master13's where one
/// names it, else FerroTASK's own.
pub(crate) const fn refusal(unmet: Unmet) -> (&'static str, &'static str) {
    match unmet {
        Unmet::Grant => ("A-NO-GRANT", "no grant on the program names the output"),
        Unmet::Ceiling => (
            "A-CEILING",
            "the module's or the deployment's ceiling is proposal",
        ),
        Unmet::Inputs => (
            "A-INPUTS",
            "an input or data requirement was not read present, or was read from a draft",
        ),
        Unmet::Retired => ("ferrotask-retired", "the artefact is retired"),
        Unmet::Halted => (
            "ferrotask-halted",
            "the artefact or every artefact is halted",
        ),
        Unmet::Switch => (
            "ferrotask-switch",
            "the deployment's unattended switch is off",
        ),
        Unmet::Declaration => (
            "ferrotask-declaration",
            "the CDR has not declared that it binds a system caller",
        ),
    }
}

/// Records the refusal `code` of `output` with `result` (master13: "record
/// the code with the result").
fn refuse(result: &mut EvaluationResult, output: &str, code: &str, detail: &str) {
    result
        .messages
        .get_or_insert_with(Vec::new)
        .push(EvaluationMessage {
            severity: MessageSeverity::Information,
            code: code.to_owned(),
            subject: Some(output.to_owned()),
            detail: Some(detail.to_owned()),
        });
}
