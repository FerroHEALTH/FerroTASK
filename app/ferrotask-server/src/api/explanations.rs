// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision record route, `GET /decision_record/{uid}`: one decision
//! record by reference, under the caller's access (`docs/architecture.md`
//! section 11.4; CDS 3.0.0 draft, "REST binding (ITS)").
//!
//! The answer explains "the procedure and principles actually applied"
//! (GDPR Art 15(1)(h), Art 22, as the CJEU reads it in C-203/22): the
//! module and its digest, the engine and its time zone database, the
//! instant, each input by its composition version, entry position and
//! digest, each requirement's state and exclusions counted by reason, the
//! applicability, rule and table outcomes, the outputs by name and state,
//! the actions and cards, and the terminology versions asked. It carries
//! references and no values: no parameter or supplied input value, no
//! output value, no anchor time and no message text, so the EPD resolves
//! every value under its own access control. A record whose EHR the caller
//! does not read answers `404` as an unknown one does, and an id from the
//! lost window of a restore answers `410` with the restore point (section
//! 8.5). Refusals carry the `openehr_cds` codes.

use axum::Json;
use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use ferrotask_store::decision;
use ferrotask_store::history::{self, DECISION_RECORD};
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::result::condition_outcome::ConditionOutcome;
use openehr_cds::draft::cds_3_0::result::emitted_item::EmittedItem;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_cds::draft::cds_3_0::result::exclusion_record::ExclusionRecord;
use openehr_cds::draft::cds_3_0::result::message_severity::MessageSeverity;
use openehr_cds::draft::cds_3_0::result::requirement_state::RequirementState;
use openehr_cds::draft::cds_3_0::result::rule_outcome::RuleOutcome;
use openehr_cds::draft::cds_3_0::result::table_outcome::TableOutcome;
use openehr_cds::draft::cds_3_0::result::terminology_answer::TerminologyAnswer;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use serde::Serialize;

use crate::api::error::{ApiError, cds};
use crate::api::{Principal, Shared, not_found, uid};

/// One input, by reference.
#[derive(Debug, Serialize)]
struct Input {
    requirement: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    version_uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_index: Option<i32>,
    entry_position: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_position: Option<i32>,
    digest: ContentDigest,
}

/// One output, by name and state.
#[derive(Debug, Serialize)]
struct Output {
    name: String,
    state: ValueState,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasons: Option<Vec<String>>,
}

/// One message, by severity and code.
#[derive(Debug, Serialize)]
struct Message {
    severity: MessageSeverity,
    code: String,
}

/// The explanation of one decision record.
#[derive(Debug, Serialize)]
struct Explanation {
    decision_id: String,
    module: String,
    module_digest: ContentDigest,
    engine: String,
    tzdb_version: String,
    instant: String,
    time_zone: String,
    status: EvaluationStatus,
    ehr_id: String,
    requested_by: String,
    clinical_use: bool,
    parameters: Vec<String>,
    supplied_inputs: Vec<String>,
    inputs: Vec<Input>,
    exclusions: Vec<ExclusionRecord>,
    requirement_states: Vec<RequirementState>,
    unmet_requirements: Vec<String>,
    applicability: Vec<ConditionOutcome>,
    rule_outcomes: Vec<RuleOutcome>,
    table_outcomes: Vec<TableOutcome>,
    outputs: Vec<Output>,
    actions: Vec<EmittedItem>,
    cards: Vec<EmittedItem>,
    terminology: Vec<TerminologyAnswer>,
    messages: Vec<Message>,
}

impl From<EvaluationResult> for Explanation {
    fn from(result: EvaluationResult) -> Self {
        let names = |values: Option<Vec<_>>| {
            values
                .unwrap_or_default()
                .into_iter()
                .map(
                    |named: openehr_cds::draft::cds_3_0::result::named_value::NamedValue| {
                        named.name
                    },
                )
                .collect()
        };
        Self {
            decision_id: result.uid.value().to_owned(),
            module: result.module.value,
            module_digest: result.module_digest,
            engine: result.engine,
            tzdb_version: result.tzdb_version,
            instant: result.instant.value,
            time_zone: result.time_zone,
            status: result.status,
            ehr_id: result.subject.value().to_owned(),
            requested_by: result.requested_by,
            clinical_use: result.clinical_use,
            parameters: names(result.parameters),
            supplied_inputs: names(result.supplied_inputs),
            inputs: result
                .inputs
                .unwrap_or_default()
                .into_iter()
                .map(|input| Input {
                    requirement: input.requirement,
                    version_uid: input.version_uid.map(|uid| uid.value().to_owned()),
                    draft_index: input.draft_index,
                    entry_position: input.entry_position,
                    event_position: input.event_position,
                    digest: input.digest,
                })
                .collect(),
            exclusions: result.exclusions.unwrap_or_default(),
            requirement_states: result.requirement_states.unwrap_or_default(),
            unmet_requirements: result.unmet_requirements.unwrap_or_default(),
            applicability: result.applicability.unwrap_or_default(),
            rule_outcomes: result.rule_outcomes.unwrap_or_default(),
            table_outcomes: result.table_outcomes.unwrap_or_default(),
            outputs: result
                .outputs
                .unwrap_or_default()
                .into_iter()
                .map(|output| Output {
                    name: output.name,
                    state: output.state,
                    reasons: output.reasons,
                })
                .collect(),
            actions: result.actions.unwrap_or_default(),
            cards: result.cards.unwrap_or_default(),
            terminology: result.terminology.unwrap_or_default(),
            messages: result
                .messages
                .unwrap_or_default()
                .into_iter()
                .map(|message| Message {
                    severity: message.severity,
                    code: message.code,
                })
                .collect(),
        }
    }
}

/// The decision record `decision_id` by reference.
///
/// # Errors
///
/// [`cds::REQUEST`] for an id that is no UUID, [`cds::NOT_FOUND`] for no
/// such record or one whose EHR the caller does not read,
/// [`cds::LOST_IN_RESTORE`] for an id from a restore's lost window,
/// [`cds::CDR`] and [`cds::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    explain(&api, &principal, &text)
        .await
        .map_err(ApiError::in_cds)
}

/// The explanation of the decision record `text` names.
async fn explain(api: &Shared, principal: &Principal, text: &str) -> Result<Response, ApiError> {
    let decision_id = uid(text)?;
    let rows = history::rows(api.store.pool(), decision_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let Some(row) = rows.iter().find(|row| row.event_kind == DECISION_RECORD) else {
        let lost = decision::lost_in_restore(api.store.pool(), decision_id)
            .await
            .map_err(|error| ApiError::store(&error))?;
        return Err(match lost {
            Some(restore_point) => ApiError::new(
                cds::LOST_IN_RESTORE,
                format!("record lost in restore at {restore_point}"),
            )
            .restore_point(restore_point),
            None => not_found(),
        });
    };
    let (Some(key_id), Some(algorithm)) = (row.key_id, row.seal_algorithm.as_deref()) else {
        return Err(ApiError::new(
            cds::UNAVAILABLE,
            "a decision record is sealed under no key",
        ));
    };
    let key = api.readable_key(principal, key_id).await?;
    let body = key
        .open(history::BODY_COLUMN, algorithm, &row.body)
        .map_err(|error| ApiError::store(&error))?;
    let result: EvaluationResult =
        serde_json::from_slice(&body).map_err(|error| ApiError::store(&error))?;
    principal.authorise(&result.module.value, Some(result.subject.value()))?;
    Ok(Json(Explanation::from(result)).into_response())
}

/// An evaluation result whose every value is a marker an explanation never
/// answers.
#[cfg(test)]
const RESULT: &str = r#"{
  "_type": "EVALUATION_RESULT",
  "uid": {"_type": "HIER_OBJECT_ID", "value": "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f0081"},
  "module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
  "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "aa"},
  "requested_by": "nurse",
  "clinical_use": true,
  "subject": {"_type": "HIER_OBJECT_ID", "value": "7d44b88c-4199-4bad-97dc-d78268e01398"},
  "instant": {"_type": "Iso8601_date_time", "value": "2026-12-12T09:00:00Z"},
  "time_zone": "Europe/Amsterdam",
  "tzdb_version": "2026a",
  "engine": "ferrotask 0.0.5",
  "status": "completed",
  "parameters": [{"_type": "NAMED_VALUE", "name": "threshold", "value": "VALUE-PARAMETER"}],
  "supplied_inputs": [{"_type": "NAMED_VALUE", "name": "lactate", "value": "VALUE-SUPPLIED"}],
  "inputs": [{
    "_type": "INPUT_RECORD",
    "requirement": "lactate",
    "version_uid": {"_type": "OBJECT_VERSION_ID", "value": "8849182c-82ad-4088-a07f-48ead4180515::ferroehr::1"},
    "entry_position": 1,
    "anchor_time": "VALUE-ANCHOR",
    "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "bb"}
  }],
  "exclusions": [{"_type": "EXCLUSION_RECORD", "requirement": "lactate", "reason": "stale", "count": 1}],
  "outputs": [{"_type": "OUTPUT_VALUE", "name": "score", "state": "present", "value": "VALUE-OUTPUT"}],
  "messages": [{"_type": "EVALUATION_MESSAGE", "severity": "warning", "code": "W-1", "subject": "VALUE-SUBJECT", "detail": "VALUE-DETAIL"}]
}"#;

#[cfg(test)]
mod tests {
    use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;

    use super::{Explanation, RESULT};

    #[test]
    fn an_explanation_carries_references_and_no_value() {
        let result: EvaluationResult = serde_json::from_str(RESULT).unwrap();
        let explained = serde_json::to_string(&Explanation::from(result)).unwrap();
        assert!(!explained.contains("VALUE-"), "{explained}");
        for reference in [
            "8849182c-82ad-4088-a07f-48ead4180515::ferroehr::1",
            "\"threshold\"",
            "\"lactate\"",
            "\"stale\"",
            "\"score\"",
            "W-1",
            "org.example::sepsis_screen.v1.2.0",
        ] {
            assert!(explained.contains(reference), "{reference}: {explained}");
        }
    }
}
