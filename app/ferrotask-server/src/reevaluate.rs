// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The re-evaluation of deployed decision modules for their A2b outputs
//! under FerroTASK's service identity (`docs/architecture.md` sections
//! 10.1, 10.3 and 11.3).
//!
//! A module is evaluated again for an EHR only on new inputs: a change or a
//! poll that touches one of its data requirements for that EHR, or a new
//! task execution of that EHR, each a durable mark of the store
//! (`ferrotask_store::reevaluation`). [`Reevaluator::drain`] takes the marks
//! on each scheduler tick and evaluates every marked module that has a
//! `worklist_priority` output, reading the CDR under the service identity
//! alone. A present value goes through [`Priorities::apply`], which runs the
//! run-time checks of section 10.3 in its own transaction. A value the
//! checks refuse goes to a person as a proposal, its automation refusal
//! code (CDS 3.0.0 draft master13, or FerroTASK's own for a halt, the
//! switch or the CDR's declaration) recorded as a message of the result.
//! The result is kept as the sealed decision record of its `uid`, and each
//! act that ran joins that record's chain as its `UNATTENDED_ACT_RECORD`
//! (master03). An act is held whenever the evaluation read an input absent,
//! unknown or from a draft composition (`A-INPUTS`). A mark whose
//! evaluation fails stays for the next tick. No specification governs the
//! triggers and the drain: our own design.

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::evaluate::Evaluation;
use ferrotask_engine::cdr::EhrId;
use ferrotask_engine::worklist::Priority;
use ferrotask_store::decision::{self, NewRecord, UNATTENDED_ACT};
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::reevaluation::{self, Mark};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::result::evaluation_message::EvaluationMessage;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::unattended_act_kind::UnattendedActKind;
use openehr_cds::draft::cds_3_0::result::unattended_act_record::UnattendedActRecord;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use uuid::Uuid;

use crate::audit::cdr::Recorded;
use crate::commit::Composed;
use crate::hooks::catalog::{Deployed, StoreCatalog};
use crate::hooks::evaluate::{Ask, evaluate};
use crate::hooks::terminology::Terminologies;
use crate::priority::{Act, Outcome, Priorities, Unmet};
use crate::score::{Prepared, Scores, Scoring};
use crate::settings::schema::Locale;
use crate::settings::snapshot::SettingsCache;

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
    /// The acts that ran.
    pub applied: usize,
    /// The values sent to a person instead.
    pub proposed: usize,
    /// The scores written as commit points, for the commit lane.
    pub intended: usize,
    /// The marks left for the next tick, their evaluation having failed.
    pub left: usize,
}

/// The re-evaluation of one replica.
pub struct Reevaluator {
    store: Store,
    settings: Arc<SettingsCache>,
    catalog: Arc<StoreCatalog>,
    cdr: Recorded<ItsRestCdr>,
    client_id: String,
    kek: Arc<Kek>,
    priorities: Priorities,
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
    /// The A2b worklist priority service.
    pub priorities: Priorities,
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
        let scores = Scores::new(
            parts.store.clone(),
            parts.priorities.clone(),
            &parts.client_id,
        );
        Self {
            store: parts.store,
            settings: parts.settings,
            catalog: parts.catalog,
            cdr: parts.cdr,
            client_id: parts.client_id,
            kek: parts.kek,
            priorities: parts.priorities,
            scores,
            terminologies: Terminologies::default(),
            tzdb_version: parts.tzdb_version,
        }
    }

    /// Takes up to [`MARKS_PER_DRAIN`] marks and evaluates each marked
    /// module with a `worklist_priority` output for the mark's EHR, at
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
            match self.mark(mark, &deployed, now, &mut drained).await {
                Ok(()) => reevaluation::done(&mut tx, mark.id).await?,
                Err(failure) => {
                    tracing::warn!(reason = %failure, "a re-evaluation failed; its mark stays for the next tick");
                    drained.left = drained.left.saturating_add(1);
                }
            }
        }
        tx.commit().await?;
        Ok(drained)
    }

    /// Evaluates the modules `mark` names for its EHR.
    async fn mark(
        &self,
        mark: &Mark,
        deployed: &[Deployed],
        now: &jiff::ZonedDateTime,
        drained: &mut Drained,
    ) -> Result<(), Failed> {
        let Some((key, ehr)) = subject::with_ehr(self.store.pool(), mark.key_id, &self.kek)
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
                && !a2b_outputs(module).is_empty()
        }) {
            let evaluation = evaluate(
                Ask {
                    module: &module.module,
                    parameters: &module.settings.parameters,
                    snapshot: &snapshot,
                    ehr: Some(&ehr),
                    requested_by: self.client_id.clone(),
                    request_id: None,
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

    /// Makes the acts of one evaluation, keeps its result as its decision
    /// record and appends each act that ran to that record's chain.
    async fn act(
        &self,
        module: &Deployed,
        on: &On<'_>,
        evaluation: Evaluation,
        drained: &mut Drained,
    ) -> Result<(), Failed> {
        let (key, now) = (on.key, on.now);
        let mut result = evaluation.result;
        let uid = result.uid.value().to_owned();
        let artefact_hash = module.module.content_hash();
        let mut acts = Vec::new();
        let points = self
            .score(module, on, &mut result, evaluation.inputs_present, drained)
            .await?;
        for output in priority_outputs(module) {
            let value = present(&result, &output);
            let Some((written, code)) = value.and_then(|written| {
                let code = priority_of(module, &written)?;
                Some((written, code))
            }) else {
                refuse(
                    &mut result,
                    &output,
                    "A-VALUE",
                    "the output's value is absent or unknown",
                );
                drained.proposed = drained.proposed.saturating_add(1);
                continue;
            };
            let outcome = self
                .priorities
                .apply(&Act {
                    subject: key,
                    code,
                    artefact_hash: &artefact_hash,
                    template_hashes: &module.template_hashes,
                    decision_record: &uid,
                    inputs_present: evaluation.inputs_present,
                    now,
                })
                .await
                .map_err(|error| Failed::Store(Box::new(error)))?;
            match outcome {
                Outcome::Applied {
                    grant_id,
                    approver,
                    tasks,
                } => {
                    drained.applied = drained.applied.saturating_add(1);
                    acts.push(self.record(
                        &result,
                        Applied {
                            output: &output,
                            written: &written,
                            grant_id,
                            approver,
                            tasks: &tasks,
                        },
                        now,
                    )?);
                }
                Outcome::Proposed(unmet) => {
                    drained.proposed = drained.proposed.saturating_add(1);
                    for one in unmet {
                        let (code, detail) = refusal(one);
                        refuse(&mut result, &output, code, detail);
                    }
                }
            }
        }
        self.keep(key, module, &result, (&acts, &points)).await
    }

    /// Prepares the commit of each `score` output of `module` (CDS 3.0.0
    /// draft master03), recording each refusal with `result`.
    async fn score(
        &self,
        module: &Deployed,
        on: &On<'_>,
        result: &mut EvaluationResult,
        inputs_present: bool,
        drained: &mut Drained,
    ) -> Result<Vec<Composed>, Failed> {
        let mut points = Vec::new();
        for output in module
            .module
            .module()
            .outputs
            .iter()
            .flatten()
            .filter(|output| output.action_class == ActionClass::Score)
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
            let prepared = self
                .scores
                .prepare(&Scoring {
                    module,
                    output,
                    written: &written,
                    result,
                    subject: on.key,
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

    /// The `UNATTENDED_ACT_RECORD` of the `worklist_priority` act
    /// `applied` (master10).
    fn record(
        &self,
        result: &EvaluationResult,
        applied: Applied<'_>,
        now: &jiff::ZonedDateTime,
    ) -> Result<UnattendedActRecord, Failed> {
        let grant = HierObjectId::new(format!(
            "ferrotask.eu::automation_grant.{}",
            applied.grant_id
        ))
        .map_err(|error| Failed::Store(Box::new(error)))?;
        Ok(UnattendedActRecord {
            result: result.uid.clone(),
            output: applied.output.to_owned(),
            kind: UnattendedActKind::Apply,
            grant,
            approver: applied.approver,
            module_digest: result.module_digest.clone(),
            value: applied.written.to_owned(),
            committed_version: None,
            worklist_items: Some(applied.tasks.iter().map(Uuid::to_string).collect()),
            time: Iso8601DateTime {
                value: now.timestamp().to_string(),
            },
            actor: self.client_id.clone(),
        })
    }

    /// Keeps `result` sealed under `key`, appends each act of `acts` to its
    /// chain and writes each score's commit point, in one transaction.
    async fn keep(
        &self,
        key: &SubjectKey,
        module: &Deployed,
        result: &EvaluationResult,
        (acts, points): (&[UnattendedActRecord], &[Composed]),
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
                data_category: &module.settings.data_category,
                body: &body,
            },
        )
        .await
        .map_err(|error| store(Box::new(error)))?;
        for act in acts {
            let body = canonical_act(act).map_err(store)?;
            decision::append(&mut tx, uid, UNATTENDED_ACT, &body, &self.kek)
                .await
                .map_err(|error| store(Box::new(error)))?;
        }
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

/// The written value of `output` in `result` when it is present.
fn present(result: &EvaluationResult, output: &str) -> Option<String> {
    result
        .outputs
        .iter()
        .flatten()
        .find(|value| value.name == output)
        .filter(|value| value.state == ValueState::Present)
        .and_then(|value| value.value.clone())
}

/// The names of `module`'s A2b outputs, of class `score` or
/// `worklist_priority`.
fn a2b_outputs(module: &Deployed) -> Vec<String> {
    module
        .module
        .module()
        .outputs
        .iter()
        .flatten()
        .filter(|output| {
            matches!(
                output.action_class,
                ActionClass::Score | ActionClass::WorklistPriority
            )
        })
        .map(|output| output.name.clone())
        .collect()
}

/// The names of `module`'s `worklist_priority` outputs.
fn priority_outputs(module: &Deployed) -> Vec<String> {
    module
        .module
        .module()
        .outputs
        .iter()
        .flatten()
        .filter(|output| output.action_class == ActionClass::WorklistPriority)
        .map(|output| output.name.clone())
        .collect()
}

/// The `task priority` the written value `written` of one of `module`'s
/// `worklist_priority` outputs names; `None` for any other value.
fn priority_of(module: &Deployed, written: &str) -> Option<Priority> {
    // NOTE: CDS 3.0.0 draft master09 Priority_class: a value outside the task priority group is no priority.
    let code =
        ferrotask_cds::priority::task_priority(&module.module.module().terminology, written)?;
    Priority::from_code(code)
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

/// One act that ran.
struct Applied<'a> {
    output: &'a str,
    written: &'a str,
    grant_id: i64,
    approver: String,
    tasks: &'a [Uuid],
}

/// Returns the RFC 8785 bytes of `act`.
#[expect(
    clippy::disallowed_types,
    reason = "an act record's JSON form is the seam its canonical bytes are taken over"
)]
pub(crate) fn canonical_act(
    act: &UnattendedActRecord,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let value: serde_json::Value = serde_json::to_value(act)?;
    Ok(ferrotask_cds::canonical::jcs_data(&value)?)
}
