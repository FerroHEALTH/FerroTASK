// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The unattended commit of an A2b `score` output (`docs/architecture.md`
//! sections 9.4, 10.1 and 10.3; CDS 3.0.0 draft master03, "Automation
//! ceiling and action classes", and master09, `OUTPUT_TARGET`).
//!
//! [`Scores::prepare`] runs the run-time checks of section 10.3 for one
//! present `score` value, then builds the composition its target names through the approved OPT, with
//! the module in `guideline_id` and the key of its cause
//! ([`crate::cause`]) in `workflow_id`, and re-checks its entries by action class and RM class
//! (`automation::commit`, `Mode::Score`). A value that passes is a commit
//! point keyed to the decision record, carrying the act's
//! `UNATTENDED_ACT_RECORD` (master10), which the commit lane completes with
//! the committed version and appends to that record's chain once the CDR
//! holds the composition. A value that fails names each refusal code, for
//! the result to record. The territory, language and composer of the
//! composition and the key's shape are our own design.

use std::collections::BTreeMap;

use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument, Origin, entry_classes};
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_engine::automation::class::{A2bAction, RmClass};
use ferrotask_engine::automation::commit::{self, Change, Commit, Committer, Entry, Mode};
use ferrotask_engine::automation::run::{
    A2bVerdict, Deployment, InputState, StoredGrant, authorise_stored,
};
use ferrotask_engine::cdr::{EhrId, EngineAudit};
use ferrotask_store::artefact;
use ferrotask_store::store::Store;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::output::output_definition::OutputDefinition;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::unattended_act_record::UnattendedActRecord;
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::authority::{Authority, Unmet};
use crate::commit::{Composed, Scored};
use crate::hooks::catalog::Deployed;
use ferrotask_operator_api::settings::schema::Locale;

/// The commit point name of an unattended score.
pub const POINT: &str = "score";

/// A score step that could not be taken; nothing is stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ScoreError {
    /// A run-time check could not be read.
    #[error(transparent)]
    Checks(#[from] crate::authority::ServiceError),
    /// The approved classes could not be read.
    #[error(transparent)]
    Artefact(#[from] artefact::ArtefactError),
    /// A statement failed.
    #[error("a score statement failed")]
    Store(#[from] sqlx::Error),
    /// The act record or the point could not be encoded.
    #[error("a score's act record or point could not be encoded")]
    Encode(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// One present `score` value to commit.
pub struct Scoring<'a> {
    /// The deployed module.
    pub module: &'a Deployed,
    /// The output.
    pub output: &'a OutputDefinition,
    /// Its written value (`OUTPUT_VALUE.value`, master10).
    pub written: &'a str,
    /// Its commit key, of the cause that gave the value.
    pub key: &'a CommitKey,
    /// When the newest version of that cause was committed, `None` when
    /// that is not known.
    pub caused_at: Option<jiff::Timestamp>,
    /// The evaluation's result.
    pub result: &'a EvaluationResult,
    /// The subject's EHR.
    pub ehr: &'a EhrId,
    /// Whether every input was read present (master13, `A-INPUTS`).
    pub inputs_present: bool,
    /// The deployment's locale.
    pub locale: &'a Locale,
    /// The instant of the act.
    pub now: &'a ZonedDateTime,
}

impl std::fmt::Debug for Scoring<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scoring")
            .field("output", &self.output.name)
            .finish_non_exhaustive()
    }
}

/// What a present `score` value became.
#[derive(Debug)]
pub enum Prepared {
    /// A commit point to write with the decision record, carrying its act
    /// record.
    Point(Box<Composed>),
    /// No commit: each refusal code and its text.
    Refused(Vec<(&'static str, &'static str)>),
}

/// The unattended `score` commit of one replica.
#[derive(Clone)]
pub struct Scores {
    store: Store,
    authority: Authority,
    client_id: String,
}

impl std::fmt::Debug for Scores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scores")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

impl Scores {
    /// The service over `store`, checking through `authority`, acting as
    /// the service identity `client_id`.
    #[must_use]
    pub fn new(store: Store, authority: Authority, client_id: &str) -> Self {
        Self {
            store,
            authority,
            client_id: client_id.to_owned(),
        }
    }

    /// Checks one present `score` value and builds its commit point.
    ///
    /// # Errors
    ///
    /// Returns [`ScoreError`] when a check, the approved classes or the
    /// template cannot be read.
    pub async fn prepare(&self, scoring: &Scoring<'_>) -> Result<Prepared, ScoreError> {
        let artefact_hash = scoring.module.module.content_hash();
        let checked = match self.checks(scoring, &artefact_hash).await? {
            Ok(checked) => checked,
            Err(refused) => return Ok(refused),
        };
        let Checked {
            authorised,
            grant,
            approved,
            template,
            path,
        } = checked;
        let Some(flat) = flat(&template, scoring, &self.client_id, &path) else {
            return Ok(refused(TARGET));
        };
        let decision = Uuid::parse_str(scoring.result.uid.value())
            .map_err(|error| ScoreError::Encode(Box::new(error)))?;
        let origin = Origin::Module {
            id: scoring.module.module.module().id.value.clone(),
            hash: artefact_hash,
        };
        let Ok(composition) =
            template.compose(&flat, scoring.key, &origin, scoring.now.timestamp())
        else {
            return Ok(refused(COMPOSITION));
        };
        let entries: Vec<Entry> = entry_classes(&composition)
            .into_iter()
            .map(|class| Entry {
                output: scoring.output.name.clone(),
                rm_class: RmClass::from_rm_name(class),
            })
            .collect();
        let classes: BTreeMap<String, ActionClass> = approved
            .into_iter()
            .filter_map(|(output, class)| {
                // NOTE: a class this build does not name is no approved class, which the re-check refuses.
                serde_json::from_value(serde_json::Value::String(class))
                    .ok()
                    .map(|class| (output, class))
            })
            .collect();
        if commit::check(&Commit {
            mode: Mode::Score(authorised),
            committer: Committer::Service,
            change: Change::Create,
            entries: &entries,
            approved: &classes,
        })
        .is_err()
        {
            return Ok(refused(RECHECK));
        }
        let act = self.act(scoring, grant.id, grant.approver)?;
        let audit = EngineAudit::new(scoring.output.name.as_str(), hex::encode(artefact_hash));
        let composed = Composed::scored(&Scored {
            decision,
            act: &act,
            artefact_hash: &artefact_hash,
            caused_at: scoring.caused_at,
            key: scoring.key,
            template_id: template.template_id(),
            ehr: scoring.ehr,
            composition: &composition,
            audit: &audit,
        })
        .map_err(|error| ScoreError::Encode(Box::new(error)))?;
        Ok(Prepared::Point(Box::new(composed)))
    }

    /// Runs the run-time checks of one `score` value and reads what its
    /// commit is built and re-checked with; a refusal when a check fails.
    async fn checks(
        &self,
        scoring: &Scoring<'_>,
        artefact_hash: &[u8; 32],
    ) -> Result<Result<Checked, Prepared>, ScoreError> {
        let mut tx = self.store.pool().begin().await?;
        let grant = match self
            .authority
            .standing(
                &mut tx,
                (artefact_hash, &scoring.module.template_hashes),
                &scoring.output.name,
                scoring.inputs_present,
            )
            .await?
        {
            Ok(grant) => grant,
            Err(unmet) => {
                return Ok(Err(Prepared::Refused(
                    unmet.into_iter().map(crate::reevaluate::refusal).collect(),
                )));
            }
        };
        let grant_id = grant.id.to_string();
        // NOTE: docs/architecture.md section 10.3: only the engine makes the proof an A2b commit needs.
        let verdict = authorise_stored(
            A2bAction::Score,
            Some(StoredGrant {
                id: &grant_id,
                actions: &grant.actions,
                approver: &grant.approver,
            }),
            Deployment {
                unattended_clinical: true,
                cdr_binds_system_caller: true,
            },
            &BTreeMap::from([("inputs".to_owned(), InputState::Present)]),
        );
        let A2bVerdict::Apply(authorised) = verdict else {
            return Ok(Err(Prepared::Refused(vec![crate::reevaluate::refusal(
                Unmet::Grant,
            )])));
        };
        let approved = artefact::action_classes(&mut tx, artefact_hash).await?;
        let (Some(template_id), Some(target_path)) = (
            scoring.output.target_template_id.as_ref(),
            scoring.output.target_path.as_ref(),
        ) else {
            return Ok(Err(refused(TARGET)));
        };
        let hashes: Vec<&[u8]> = scoring
            .module
            .template_hashes
            .iter()
            .map(<[u8; 32]>::as_slice)
            .collect();
        let opt: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT content FROM template WHERE template_id = $1 AND content_hash = ANY($2)",
        )
        .bind(template_id)
        .bind(hashes)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        let Some(template) = opt
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|xml| CommitTemplate::from_opt14(&xml).ok())
        else {
            return Ok(Err(refused(TARGET)));
        };
        Ok(Ok(Checked {
            authorised,
            grant,
            approved,
            template,
            path: target_path.clone(),
        }))
    }

    /// The act as the commit point keeps it until the CDR holds its
    /// composition.
    fn act(
        &self,
        scoring: &Scoring<'_>,
        grant_id: i64,
        approver: String,
    ) -> Result<Vec<u8>, ScoreError> {
        let encode = |error: Box<dyn std::error::Error + Send + Sync>| ScoreError::Encode(error);
        let pending = PendingAct {
            uid: HierObjectId::new(Uuid::now_v7().to_string()).map_err(|e| encode(Box::new(e)))?,
            subject: scoring.result.subject.clone(),
            result: scoring.result.uid.clone(),
            output: scoring.output.name.clone(),
            authorisation: format!("ferrotask.eu::automation_grant.{grant_id}"),
            authorised_by: approver,
            module_digest: scoring.result.module_digest.clone(),
            value: RawValue::from_string(scoring.written.to_owned())
                .map_err(|e| encode(Box::new(e)))?,
            time: Iso8601DateTime {
                value: scoring.now.timestamp().to_string(),
            },
            actor: self.client_id.clone(),
        };
        serde_json::to_vec(&pending).map_err(|e| encode(Box::new(e)))
    }
}

/// An unattended `score` act before the CDR holds its composition: its
/// `UNATTENDED_ACT_RECORD` but the committed version, which the commit lane
/// adds (CDS 3.0.0 draft master10).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PendingAct {
    /// The record's identifier.
    pub uid: HierObjectId,
    /// The EHR committed to.
    pub subject: HierObjectId,
    /// The evaluation result whose output is committed.
    pub result: HierObjectId,
    /// The output's name.
    pub output: String,
    /// The grant the act runs under.
    pub authorisation: String,
    /// The person who approved that grant.
    pub authorised_by: String,
    /// The digest of the module acted for.
    pub module_digest: ContentDigest,
    /// The value committed, its canonical JSON.
    pub value: Box<RawValue>,
    /// When the act happened.
    pub time: Iso8601DateTime,
    /// The system identity that acts.
    pub actor: String,
}

impl std::fmt::Debug for PendingAct {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingAct")
            .field("output", &self.output)
            .finish_non_exhaustive()
    }
}

impl PendingAct {
    /// Returns the act's record, naming `version` as the version committed.
    ///
    /// # Errors
    ///
    /// Returns the failure to read the value.
    #[expect(
        clippy::disallowed_types,
        reason = "UNATTENDED_ACT_RECORD.value is Any, which the generated record holds as JSON"
    )]
    pub fn committed(
        self,
        version: ObjectVersionId,
    ) -> Result<UnattendedActRecord, serde_json::Error> {
        Ok(UnattendedActRecord {
            uid: self.uid,
            subject: self.subject,
            result: self.result,
            output: self.output,
            authorisation: self.authorisation,
            authorised_by: self.authorised_by,
            module_digest: self.module_digest,
            value: serde_json::from_str::<serde_json::Value>(self.value.get())?,
            committed_version: version,
            time: self.time,
            actor: self.actor,
        })
    }
}

/// The refusal of a target that names no node of an approved OPT, or a
/// value its node cannot take; FerroTASK's own code.
const TARGET: (&str, &str) = (
    "ferrotask-target",
    "the output's target names no node of an approved template that takes its value, or the locale names no language or territory",
);

/// The refusal of a composition the RM instance check refuses.
const COMPOSITION: (&str, &str) = (
    "ferrotask-composition",
    "the composition the output's target builds is refused before the CDR sees it",
);

/// The refusal of the commit point's re-check of the entries.
const RECHECK: (&str, &str) = (
    "ferrotask-commit-check",
    "an entry of the composition is of a class or RM class the score commit does not admit",
);

/// What the checks of one `score` value passed with.
struct Checked {
    authorised: ferrotask_engine::automation::run::Authorised,
    grant: artefact::HeldGrant,
    approved: BTreeMap<String, String>,
    template: CommitTemplate,
    path: String,
}

/// A refusal of one code.
fn refused(code: (&'static str, &'static str)) -> Prepared {
    Prepared::Refused(vec![code])
}

/// The FLAT document of `scoring`'s value at the composition path `path`
/// of `template`, with the composition's category, language, territory
/// and composer; `None` when the path names no node, the node cannot take
/// the value, or the locale names no language or territory.
fn flat(
    template: &CommitTemplate,
    scoring: &Scoring<'_>,
    composer: &str,
    path: &str,
) -> Option<FlatDocument> {
    let target = template.target(path)?;
    let language = scoring
        .locale
        .default_language
        .as_deref()?
        .split('-')
        .next()?
        .to_owned();
    let territory = scoring.locale.territory.clone()?;
    let mut flat = template.category();
    flat.insert("ctx/language".to_owned(), language.into());
    flat.insert("ctx/territory".to_owned(), territory.into());
    flat.insert("ctx/composer_name".to_owned(), composer.into());
    for (suffix, value) in value(&scoring.output.r#type, &target.rm_type, scoring.written)? {
        flat.insert(format!("{}{suffix}", target.flat), value);
    }
    Some(flat)
}

/// The FLAT fields, by suffix, of the written value `written` of an output
/// of type `output_type` at a node of RM type `rm_type` (master09,
/// `OUTPUT_TARGET.path`); `None` for a value the node cannot take.
#[expect(
    clippy::disallowed_types,
    reason = "a FLAT value is JSON, the Simplified Formats seam"
)]
fn value(
    output_type: &str,
    rm_type: &str,
    written: &str,
) -> Option<Vec<(&'static str, serde_json::Value)>> {
    use serde_json::Value;
    Some(match (output_type, rm_type) {
        ("Integer" | "Integer64", "DV_COUNT") => {
            vec![("", Value::from(written.parse::<i64>().ok()?))]
        }
        ("Boolean", "DV_BOOLEAN") => vec![(
            "",
            Value::Bool(match written {
                "True" => true,
                "False" => false,
                _ => return None,
            }),
        )],
        ("String", "DV_TEXT") => vec![("", Value::String(serde_json::from_str(written).ok()?))],
        (kind, node) if kind == node => {
            let rm: Value = serde_json::from_str(written).ok()?;
            match node {
                "DV_COUNT" => vec![("", rm.get("magnitude")?.clone())],
                "DV_TEXT" | "DV_BOOLEAN" => vec![("", rm.get("value")?.clone())],
                "DV_QUANTITY" => vec![
                    ("|magnitude", rm.get("magnitude")?.clone()),
                    ("|unit", rm.get("units")?.clone()),
                ],
                "DV_CODED_TEXT" => vec![
                    ("|value", rm.get("value")?.clone()),
                    (
                        "|code",
                        rm.get("defining_code")?.get("code_string")?.clone(),
                    ),
                    (
                        "|terminology",
                        rm.get("defining_code")?
                            .get("terminology_id")?
                            .get("value")?
                            .clone(),
                    ),
                ],
                _ => return None,
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::value;

    #[test]
    fn a_primitive_value_is_written_into_its_data_value() {
        assert_eq!(
            Some(vec![("", serde_json::json!(3))]),
            value("Integer", "DV_COUNT", "3")
        );
        assert_eq!(
            Some(vec![("", serde_json::json!(true))]),
            value("Boolean", "DV_BOOLEAN", "True")
        );
        assert_eq!(
            Some(vec![("", serde_json::json!("two notes"))]),
            value("String", "DV_TEXT", "\"two notes\"")
        );
        assert_eq!(
            None,
            value("Integer", "DV_TEXT", "3"),
            "a node of another type"
        );
        assert_eq!(
            None,
            value("Real", "DV_QUANTITY", "3.5"),
            "no primitive form"
        );
    }

    #[test]
    fn an_rm_value_of_the_nodes_type_is_written_by_its_attributes() {
        let quantity = r#"{"_type":"DV_QUANTITY","magnitude":4.5,"units":"kg"}"#;
        assert_eq!(
            Some(vec![
                ("|magnitude", serde_json::json!(4.5)),
                ("|unit", serde_json::json!("kg"))
            ]),
            value("DV_QUANTITY", "DV_QUANTITY", quantity)
        );
        assert_eq!(None, value("DV_QUANTITY", "DV_COUNT", quantity));
    }
}
