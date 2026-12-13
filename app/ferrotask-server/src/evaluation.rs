// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS evaluation service's server half (`ferrotask_cds::service`).
//!
//! CDS 3.0.0 draft master10 and master14: the execution store as its
//! result store, each result the sealed decision record of its `uid`
//! (`docs/architecture.md` section 8.4); the request a `DECISION_TRIGGER`
//! makes of each deployment whose `TRIGGER_BINDING` matches it; and the
//! `CARD_FEEDBACK` recorded on a result, by the native route and by the
//! CDS Hooks adapter alike (rules C5, C7 and C12).

use std::sync::Arc;

use ferrotask_cds::canonical::{NotCanonicalisable, jcs_data};
use ferrotask_cds::service::Results;
use ferrotask_store::decision::{self, DecisionError, NewRecord};
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::subject::{SubjectError, key_for};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::binding::card_feedback::CardFeedback;
use openehr_cds::draft::cds_3_0::binding::decision_trigger::DecisionTrigger;
use openehr_cds::draft::cds_3_0::binding::feedback_outcome::FeedbackOutcome;
use openehr_cds::draft::cds_3_0::binding::trigger_binding::TriggerBinding;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::evaluation_context::EvaluationContext;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::trigger_kind::TriggerKind;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// A result store call that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// The subject's key could not be made or read.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The decision record could not be written or read.
    #[error(transparent)]
    Decision(#[from] DecisionError),
    /// A statement or the transaction failed.
    #[error("the evaluation result transaction failed")]
    Store(#[from] sqlx::Error),
    /// The result does not serialise, or a kept body does not read as one.
    #[error("the evaluation result does not read as its JSON form")]
    Json(#[from] serde_json::Error),
    /// The result holds a number RFC 8785 has no form for.
    #[error(transparent)]
    NotCanonical(#[from] NotCanonicalisable),
}

/// Returns the RFC 8785 bytes of `result`, the canonical JSON a decision
/// record body is (section 8.4).
#[expect(
    clippy::disallowed_types,
    reason = "a result's JSON form is the seam its canonical bytes are taken over"
)]
pub(crate) fn canonical(result: &EvaluationResult) -> Result<Vec<u8>, StoreError> {
    let value: serde_json::Value = serde_json::to_value(result)?;
    Ok(jcs_data(&value)?)
}

/// The execution store as the result store.
///
/// Each result is the decision record of its `uid`, sealed under the
/// subject's EHR key (`docs/architecture.md` sections 8.4 and 8.5), so it
/// lives as long as decision records and an erasure shreds it with the key.
pub struct StoreResults {
    pool: PgPool,
    lookup: Arc<LookupKeys>,
    kek: Arc<Kek>,
}

impl std::fmt::Debug for StoreResults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreResults").finish_non_exhaustive()
    }
}

impl StoreResults {
    /// Returns the store over the application role's `pool`, with the
    /// lookup keys and the key-encryption key that make and open subject
    /// keys.
    #[must_use]
    pub fn new(pool: PgPool, lookup: LookupKeys, kek: Kek) -> Self {
        Self::shared(pool, Arc::new(lookup), Arc::new(kek))
    }

    /// Returns the store as [`StoreResults::new`] does, over keys a caller
    /// holds shared.
    #[must_use]
    pub fn shared(pool: PgPool, lookup: Arc<LookupKeys>, kek: Arc<Kek>) -> Self {
        Self { pool, lookup, kek }
    }
}

impl Results for StoreResults {
    type Error = StoreError;

    async fn put(&self, result: &EvaluationResult, data_category: &str) -> Result<(), StoreError> {
        let uid = Uuid::parse_str(result.uid.value()).map_err(|_unread| {
            StoreError::Json(serde::de::Error::custom("the result uid is no UUID"))
        })?;
        let body = canonical(result)?;
        let subject = key_for(&self.pool, result.subject.value(), &self.lookup, &self.kek).await?;
        let mut tx = self.pool.begin().await?;
        decision::write(
            &mut tx,
            &subject,
            &NewRecord {
                uid,
                artefact_kind: ArtefactKind::Cds,
                data_category,
                body: &body,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn get(&self, uid: Uuid) -> Result<Option<EvaluationResult>, StoreError> {
        match decision::open(&self.pool, uid, &self.kek).await? {
            Some(body) => Ok(Some(serde_json::from_slice(&body)?)),
            None => Ok(None),
        }
    }
}

/// Whether `trigger` holds the data its kind needs (CDS 3.0.0 draft
/// master14, `DECISION_TRIGGER`, invariant `Kind_data`).
#[must_use]
pub fn kind_data(trigger: &DecisionTrigger) -> bool {
    match trigger.kind {
        TriggerKind::CompositionEdit => trigger.composition.is_some(),
        TriggerKind::CompositionCommitted => trigger.version_uid.is_some(),
        TriggerKind::TaskReached => trigger.task_execution.is_some(),
        TriggerKind::CdsHook => trigger.hook.is_some(),
        TriggerKind::RecordOpened | TriggerKind::Other(_) => true,
    }
}

/// Whether `binding` serves `trigger`.
///
/// The same kind, and for a composition trigger no templates or the
/// trigger's, for `cds_hook` the same hook (CDS 3.0.0 draft master14,
/// "Triggers and the decision service descriptor").
#[must_use]
pub fn matches(binding: &TriggerBinding, trigger: &DecisionTrigger) -> bool {
    binding.kind == trigger.kind
        && match trigger.kind {
            TriggerKind::CompositionEdit | TriggerKind::CompositionCommitted => {
                binding.template_ids.as_ref().is_none_or(|ids| {
                    trigger
                        .template_id
                        .as_ref()
                        .is_some_and(|id| ids.contains(id))
                })
            }
            TriggerKind::CdsHook => binding.hook.is_some() && binding.hook == trigger.hook,
            TriggerKind::RecordOpened | TriggerKind::TaskReached | TriggerKind::Other(_) => true,
        }
}

/// The `EVALUATION_REQUEST` `trigger` makes of `module` for `subject` by
/// `requested_by` at `requested_time`, its composition being edited the
/// one draft of its context.
#[must_use]
pub fn request(
    trigger: &DecisionTrigger,
    module: &ModuleId,
    subject: HierObjectId,
    requested_by: &str,
    requested_time: Iso8601DateTime,
) -> EvaluationRequest {
    EvaluationRequest {
        module: module.clone(),
        subject,
        instant: trigger.instant.clone(),
        time_zone: trigger.time_zone.clone(),
        inputs: None,
        parameters: None,
        clinical_use: trigger.clinical_use,
        requested_by: requested_by.to_owned(),
        requested_time,
        request_id: trigger.request_id.clone(),
        context: Some(Box::new(EvaluationContext {
            trigger: Some(trigger.kind.clone()),
            template_id: trigger.template_id.clone(),
            draft_compositions: trigger
                .composition
                .as_ref()
                .map(|composition| vec![(**composition).clone()]),
            task_execution: trigger.task_execution.clone(),
        })),
    }
}

/// Why a `CARD_FEEDBACK` does not apply to its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unfit {
    /// The result emitted no card of that name (`B-CARD`).
    #[error("the result emitted no card of that name")]
    Card,
    /// An accepted suggestion is none the card carries (`B-CARD`).
    #[error("an accepted suggestion is none the card carries")]
    Suggestion,
    /// An override reason on an accepted card (`Override_reason`).
    #[error("an override reason is given for an accepted card")]
    OverrideReason,
}

/// Checks `feedback` against the result it answers and the module's card
/// definitions `module`.
///
/// # Errors
///
/// Returns the [`Unfit`] it breaks.
pub fn fits(
    feedback: &CardFeedback,
    result: &EvaluationResult,
    module: &ferrotask_cds::set::LoadedModule,
) -> Result<(), Unfit> {
    if feedback.override_reason.is_some() && feedback.outcome != FeedbackOutcome::Overridden {
        return Err(Unfit::OverrideReason);
    }
    if !result
        .cards
        .iter()
        .flatten()
        .any(|card| card.name == feedback.card)
    {
        return Err(Unfit::Card);
    }
    let carried: Vec<&str> = module
        .module()
        .cards
        .iter()
        .flatten()
        .filter(|card| card.name == feedback.card)
        .flat_map(|card| card.suggestions.iter().flatten())
        .map(|suggestion| suggestion.name.as_str())
        .collect();
    if feedback
        .accepted_suggestions
        .iter()
        .flatten()
        .any(|name| !carried.contains(&name.as_str()))
    {
        return Err(Unfit::Suggestion);
    }
    Ok(())
}

/// Records `feedback` inside `tx` as a `cds_feedback` event of the chain
/// of the decision record `decision_uid`, sealed under its key; `false`
/// when no such record is kept.
///
/// # Errors
///
/// Returns [`StoreError`] when it has no canonical form or the store
/// refuses it.
#[expect(
    clippy::disallowed_types,
    reason = "a feedback's JSON form is the seam its canonical bytes are taken over"
)]
pub async fn record_feedback(
    tx: &mut PgConnection,
    decision_uid: Uuid,
    feedback: &CardFeedback,
    kek: &Kek,
) -> Result<bool, StoreError> {
    let value: serde_json::Value = serde_json::to_value(feedback)?;
    let body = jcs_data(&value)?;
    Ok(decision::append(tx, decision_uid, decision::CDS_FEEDBACK, &body, kek).await?)
}
