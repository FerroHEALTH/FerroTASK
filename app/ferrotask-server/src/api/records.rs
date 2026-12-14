// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision record route and the explanation view of a result.
//!
//! CDS 3.0.0 draft master10, `DECISION_RECORD`; master14, "Resources" and
//! "The evaluation request"; `docs/architecture.md` section 11.4.
//!
//! A decision record names its result and repeats none of it: the result's
//! `uid`, its subject and module, the `CARD_FEEDBACK` people gave on its
//! cards by either transport (rule C8) and the `UNATTENDED_ACT_RECORD` of
//! each output acted on without a person, all read from the result's chain.
//! A record whose EHR the caller does not read answers `404` as an unknown
//! one does, and an id from the lost window of a restore answers `410` with
//! the restore point (section 8.5). The explanation view answers a result
//! without its parameters, supplied inputs, output values and anchor times.

use axum::extract::Path;
use axum::response::Response;
use ferrotask_store::decision::{self, CDS_FEEDBACK, UNATTENDED_ACT};
use ferrotask_store::history::{self, DECISION_RECORD};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::card_feedback::CardFeedback;
use openehr_cds::draft::cds_3_0::result::decision_record::DecisionRecord;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::unattended_act_record::UnattendedActRecord;

use crate::api::error::{ApiError, cds};
use crate::api::{Principal, Shared, binding, not_found, uid};

/// The explanation view of `result` (master14, "The evaluation request").
///
/// The result without `parameters`, `supplied_inputs` and each output's
/// `value`, and without each input's `anchor_time`, a value of the EHR the
/// view answers by reference (FerroTASK's own reading of GDPR Art 15(1)(h)).
#[must_use]
pub fn explanation(mut result: EvaluationResult) -> EvaluationResult {
    result.parameters = None;
    result.supplied_inputs = None;
    for output in result.outputs.iter_mut().flatten() {
        output.value = None;
    }
    for input in result.inputs.iter_mut().flatten() {
        input.anchor_time = None;
    }
    result
}

/// `GET /decision_record/{uid}`: the `DECISION_RECORD` of the kept result
/// `uid`.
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
    record(&api, &principal, &text)
        .await
        .map(|record| binding::read(&record, None))
        .map_err(ApiError::in_cds)
}

/// The decision record `text` names, read from its chain.
async fn record(
    api: &Shared,
    principal: &Principal,
    text: &str,
) -> Result<DecisionRecord, ApiError> {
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
    let Some(key_id) = row.key_id else {
        return Err(ApiError::new(
            cds::UNAVAILABLE,
            "a decision record is sealed under no key",
        ));
    };
    let key = api.readable_key(principal, key_id).await?;
    let open = |row: &history::Row| -> Result<Vec<u8>, ApiError> {
        let algorithm = row.seal_algorithm.as_deref().ok_or_else(|| {
            ApiError::new(cds::UNAVAILABLE, "a decision record is sealed under no key")
        })?;
        key.open(history::BODY_COLUMN, algorithm, &row.body)
            .map(|body| body.to_vec())
            .map_err(|error| ApiError::store(&error))
    };
    let result: EvaluationResult =
        serde_json::from_slice(&open(row)?).map_err(|error| ApiError::store(&error))?;
    principal.authorise(&result.module.value, Some(result.subject.value()))?;
    let mut feedback = Vec::new();
    let mut acts = Vec::new();
    for event in &rows {
        if event.event_kind == CDS_FEEDBACK {
            let given: CardFeedback =
                serde_json::from_slice(&open(event)?).map_err(|error| ApiError::store(&error))?;
            feedback.push(given);
        } else if event.event_kind == UNATTENDED_ACT {
            let act: UnattendedActRecord =
                serde_json::from_slice(&open(event)?).map_err(|error| ApiError::store(&error))?;
            acts.push(act.uid);
        }
    }
    Ok(DecisionRecord {
        result: HierObjectId::new(result.uid.value()).map_err(|error| ApiError::store(&error))?,
        subject: result.subject,
        module: result.module,
        feedback: (!feedback.is_empty()).then_some(feedback),
        unattended_acts: (!acts.is_empty()).then_some(acts),
    })
}

/// An evaluation result whose every value is a marker the explanation view
/// never answers; a message's `subject` and `detail` hold none (master10).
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
  "messages": [{"_type": "EVALUATION_MESSAGE", "severity": "warning", "code": "W-1", "subject": "lactate", "detail": "operator text"}]
}"#;

#[cfg(test)]
mod tests {
    use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;

    use super::{RESULT, explanation};

    #[test]
    fn an_explanation_carries_references_and_no_value() {
        let result: EvaluationResult = serde_json::from_str(RESULT).unwrap();
        let explained = serde_json::to_string(&explanation(result)).unwrap();
        assert!(!explained.contains("VALUE-"), "{explained}");
        assert!(
            !explained.contains("\"parameters\""),
            "the view answers no parameter: {explained}"
        );
        for reference in [
            "8849182c-82ad-4088-a07f-48ead4180515::ferroehr::1",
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
