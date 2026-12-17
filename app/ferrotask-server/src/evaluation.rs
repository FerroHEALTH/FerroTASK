// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS evaluation service's server half (`ferrotask_cds::service`).
//!
//! CDS 3.0.0 draft master10 and master14: the execution store as its
//! result store, each result the sealed decision record of its `uid`
//! (`docs/architecture.md` section 8.4); the request a trigger makes of
//! each deployment whose `TRIGGER_BINDING` matches it; and the
//! `CARD_FEEDBACK` recorded on a result, by the native route and by the
//! CDS Hooks adapter alike (rules C7 and C8).

use std::sync::Arc;

use ferrotask_cds::evaluate::Engine;
use ferrotask_cds::service::Results;
use ferrotask_engine::governance::TriggerBinding;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::decision::{self, DecisionError, NewRecord};
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::subject::{SubjectError, key_for};
use ferrotask_tp::canonical::{NotCanonicalisable, jcs_data};
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::card_feedback::CardFeedback;
use openehr_cds::draft::cds_3_0::result::evaluation_context::EvaluationContext;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::feedback_outcome::FeedbackOutcome;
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

/// Returns the engine that runs a module's test cases: FerroTASK by its
/// version, with the IANA time zone database it is built with (CDS 3.0.0
/// draft master10, `EVALUATION_RESULT.engine` and `tzdb_version`).
#[must_use]
pub fn suite_engine() -> Engine {
    Engine {
        uid: Uuid::now_v7(),
        name: format!("ferrotask {}", env!("CARGO_PKG_VERSION")),
        tzdb_version: jiff_tzdb::VERSION.to_owned(),
    }
}

/// Returns the RFC 8785 bytes of `result`, the canonical JSON a decision
/// record body is (section 8.4).
///
/// # Errors
///
/// Returns [`StoreError`] when the result has no canonical form.
#[expect(
    clippy::disallowed_types,
    reason = "a result's JSON form is the seam its canonical bytes are taken over"
)]
pub fn canonical(result: &EvaluationResult) -> Result<Vec<u8>, StoreError> {
    let value: serde_json::Value = serde_json::to_value(result)?;
    Ok(jcs_data(&value)?)
}

/// The execution store as the result store.
///
/// Each kept result is the decision record of its `uid`, sealed under the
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

/// Whether `context` holds the data its trigger needs (CDS 3.0.0 draft
/// master10, `EVALUATION_CONTEXT`, invariant `Inv_trigger_data`).
#[must_use]
pub fn trigger_data(context: &EvaluationContext) -> bool {
    match context.trigger {
        Some(TriggerKind::CompositionEdit) => context.draft_compositions.is_some(),
        Some(TriggerKind::CompositionCommitted) => context.version_uid.is_some(),
        Some(TriggerKind::CdsHook) => context.hook.is_some(),
        Some(TriggerKind::RecordOpened | TriggerKind::TaskReached | TriggerKind::Other(_))
        | None => true,
    }
}

/// Whether `binding` serves the trigger of `context`.
///
/// It does for the same kind, and for a composition trigger with no
/// templates or the context's, for `cds_hook` with the same hook (the
/// FerroHEALTH governance profile, `TRIGGER_BINDING`).
#[must_use]
pub fn matches(binding: &TriggerBinding, context: &EvaluationContext) -> bool {
    let Some(kind) = &context.trigger else {
        return false;
    };
    binding.kind == *kind
        && match kind {
            TriggerKind::CompositionEdit | TriggerKind::CompositionCommitted => {
                binding.template_ids.is_empty()
                    || context
                        .template_id
                        .as_ref()
                        .is_some_and(|id| binding.template_ids.contains(id))
            }
            TriggerKind::CdsHook => binding.hook.is_some() && binding.hook == context.hook,
            TriggerKind::RecordOpened | TriggerKind::TaskReached | TriggerKind::Other(_) => true,
        }
}

/// The request a trigger `request` makes of `module`: the same request,
/// naming the module (master10, "The evaluation service").
#[must_use]
pub fn for_module(request: &EvaluationRequest, module: &ModuleId) -> EvaluationRequest {
    EvaluationRequest {
        module: Some(module.clone()),
        ..request.clone()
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
