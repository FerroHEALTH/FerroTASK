// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The dispatches a person makes inside their own request under their
//! identity (`docs/architecture.md` section 7.6, owner decision 9).
//!
//! A performer's `commence` of a blocking external request, or `complete`
//! of a non-blocking one, is the dispatch: [`ExternalRequests::start`]
//! checks that the current `systems` setting still configures the
//! recipient organisation's endpoint, posts the `DISPATCH_REQUEST` through
//! the deployment's [`HttpChannel`] and records the move as the
//! performer's. A missing endpoint refuses the start and leaves the task
//! `available`. [`ExternalRequests::confirm`] is `confirm_move` of a
//! `dispatch` proposal: it sends exactly the proposal's arguments (PROC
//! 2.0.0 draft, rule E30) and records the decision with the dispatch. A
//! channel failure fails the task by the table's `fail`.

use std::sync::Arc;

use ferrotask_engine::automation::dispatch::{DispatchRefusal, DispatchVerdict};
use ferrotask_engine::automation::load::Systems as _;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::dispatch::exchange::SendError;
use ferrotask_engine::execution::Caller;
use ferrotask_engine::moves::confirmation::Effect;
use ferrotask_engine::moves::proposal::Decided;
use ferrotask_store::choice::Deciding;
use ferrotask_store::dispatch::{self, DispatchError, Prepared, Sender, Sending};
use ferrotask_store::dispatch_due;
use ferrotask_store::execution::Stored;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::store::Store;
use ferrotask_store::transition::{Applied, Recording};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use uuid::Uuid;

use crate::api::error::{ApiError, proc};
use crate::dispatch::{ChannelError, HttpChannel, LaneError};
use crate::settings::snapshot::{SettingsCache, Unavailable};

/// The deployment's channel to the organisations an external request
/// posts to, with the settings that configure them.
#[derive(Debug, Clone)]
pub struct ExternalRequests {
    channel: HttpChannel,
    cache: Arc<SettingsCache>,
}

/// The proposal, as read, and the confirmation a dispatch carries out.
type Confirms<'a> = Option<(&'a Stored<Proposal>, &'a Decided)>;

/// One performer's start of an external request.
#[derive(Debug, Clone, Copy)]
pub struct Starting<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The row version the performer read it at.
    pub expected: i64,
    /// The performer.
    pub by: &'a Caller,
    /// When.
    pub now: &'a ZonedDateTime,
}

/// A start of an external request that dispatched nothing, or whose
/// dispatch failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExternalError {
    /// The task is no external request to an organisation.
    #[error("the task is no external request to an organisation")]
    NotExternal,
    /// The task changed since the performer read it.
    #[error("the task changed since it was read")]
    Conflict,
    /// The `systems` setting no longer configures the organisation's
    /// endpoint; nothing is sent.
    #[error("the systems setting no longer configures the organisation's endpoint")]
    NoEndpoint,
    /// The proposal's confirmation is refused; nothing is sent.
    #[error(transparent)]
    Decision(Box<ExecutorError>),
    /// The operation changed since the proposal was made, and the policy
    /// refuses it now; nothing is sent and the proposal stays pending.
    #[error("the dispatch is refused: {0}")]
    Refused(DispatchRefusal),
    /// The approval of the definition could not be read.
    #[error(transparent)]
    Lane(Box<LaneError>),
    /// The dispatch did not reach the organisation; the task failed.
    #[error("the request did not reach the organisation; the task failed")]
    Unreached(#[source] Box<ChannelError>),
    /// The settings could not be read.
    #[error(transparent)]
    Settings(#[from] Unavailable),
    /// The engine refused the move.
    #[error(transparent)]
    Send(#[from] SendError),
    /// A dispatch step on the store failed.
    #[error(transparent)]
    Dispatch(Box<DispatchError>),
    /// A statement failed.
    #[error("an external request statement failed")]
    Store(#[from] sqlx::Error),
}

impl From<DispatchError> for ExternalError {
    fn from(error: DispatchError) -> Self {
        Self::Dispatch(Box::new(error))
    }
}

impl ExternalRequests {
    /// The service over `channel`, reading the organisations from `cache`.
    #[must_use]
    pub fn new(channel: HttpChannel, cache: Arc<SettingsCache>) -> Self {
        Self { channel, cache }
    }

    /// Dispatches the external request `starting` names inside the
    /// performer's request, recording through `cdr`, the port acting for
    /// the service identity, and returns what the move recorded.
    ///
    /// # Errors
    ///
    /// Returns [`ExternalError::NoEndpoint`] when the setting no longer
    /// configures the organisation's endpoint, [`ExternalError::Unreached`]
    /// once the failed dispatch is recorded, [`ExternalError::Conflict`] for
    /// a changed task, and another [`ExternalError`] when a step fails.
    pub async fn start<C: CdrPort + Sync>(
        &self,
        (store, cdr): (&Store, &C),
        starting: &Starting<'_>,
        recording: Recording<'_>,
    ) -> Result<Applied, ExternalError> {
        let prepared = match dispatch::prepare(store.pool(), starting.task, recording.subject).await
        {
            Err(DispatchError::NoSender | DispatchError::NotADispatch) => {
                return Err(ExternalError::NotExternal);
            }
            prepared => prepared?,
        };
        if prepared.row_version != starting.expected {
            return Err(ExternalError::Conflict);
        }
        let Sender::Organisation(organisation) = &prepared.sender else {
            return Err(ExternalError::NotExternal);
        };
        let snapshot = self.cache.current()?;
        if !snapshot.groups().systems.endpoint(organisation) {
            return Err(ExternalError::NoEndpoint);
        }
        self.send(
            (store, cdr),
            (&prepared, Vec::new(), None),
            starting.by,
            starting.now,
            recording,
        )
        .await
    }

    /// Confirms the `dispatch` proposal `deciding` names by sending its
    /// arguments as `by`'s act, recording through `cdr`, the port acting
    /// for the service identity, and returns what the dispatch recorded.
    ///
    /// # Errors
    ///
    /// Returns [`ExternalError::Decision`] for a confirmation the engine
    /// refuses, [`ExternalError::Unreached`] once the failed dispatch is
    /// recorded, and another [`ExternalError`] when a step fails.
    pub async fn confirm<C: CdrPort + Sync>(
        &self,
        (store, cdr): (&Store, &C),
        deciding: Deciding<'_>,
        by: &Caller,
        recording: Recording<'_>,
    ) -> Result<Applied, ExternalError> {
        let now = deciding.now;
        let (stored, decided) = dispatch_due::confirming(store.pool(), deciding, recording)
            .await
            .map_err(|error| ExternalError::Decision(Box::new(error)))?;
        let task = Uuid::try_parse(stored.record.target.value())
            .map_err(|_not_a_task| ExternalError::NotExternal)?;
        let prepared = dispatch::prepare(store.pool(), task, recording.subject).await?;
        let snapshot = self.cache.current()?;
        // NOTE: PROC 2.0.0 draft, DISPATCH_TASK: a confirmed dispatch is still the policy's to refuse, so an operation changed since the proposal sends nothing.
        if let DispatchVerdict::Refuse(refusal) =
            crate::dispatch::verdict(store, &snapshot, &prepared, Effect::Propose)
                .await
                .map_err(|error| ExternalError::Lane(Box::new(error)))?
        {
            return Err(ExternalError::Refused(refusal));
        }
        let arguments = stored.record.arguments.clone().unwrap_or_default();
        self.send(
            (store, cdr),
            (&prepared, arguments, Some((&stored, &decided))),
            by,
            now,
            recording,
        )
        .await
    }

    /// Sends `prepared`'s dispatch with `arguments` as `by`'s act, carrying
    /// out the proposal it confirms, and records it.
    async fn send<C: CdrPort + Sync>(
        &self,
        (store, cdr): (&Store, &C),
        (prepared, arguments, confirms): (&Prepared, Vec<ParameterValue>, Confirms<'_>),
        by: &Caller,
        now: &ZonedDateTime,
        recording: Recording<'_>,
    ) -> Result<Applied, ExternalError> {
        let proposal = confirms.map(|(stored, _)| stored.record.uid.clone());
        let (correlation_id, mut made) = self
            .channel
            .make(prepared, (arguments, proposal), Some(by))
            .await?;
        let failure = made.failure.take();
        let applied = dispatch::sent(
            store.pool(),
            cdr,
            &Sending {
                prepared,
                correlation_id,
                dispatched: &made,
                confirms,
                now,
            },
            recording,
        )
        .await?;
        match failure {
            Some(failure) => Err(ExternalError::Unreached(Box::new(failure))),
            None => Ok(applied),
        }
    }
}

/// Whether `verb` on the item `item_id` of `plan` is a performer's start
/// of an external request: `commence` or `complete` of an
/// `EXTERNAL_REQUEST_TASK`.
#[must_use]
pub fn starts(plan: &WorkPlan, item_id: &str, verb: &TaskTransition) -> bool {
    matches!(verb, TaskTransition::Commence | TaskTransition::Complete)
        && matches!(
            ferrotask_engine::phase::plan_item(plan, item_id),
            Some(PlanItem::ExternalRequestTask(_))
        )
}

/// The answer to a person's dispatch that sent nothing or
/// failed.
#[must_use]
pub fn refused(error: ExternalError) -> ApiError {
    let detail = error.to_string();
    match error {
        ExternalError::NotExternal
        | ExternalError::NoEndpoint
        | ExternalError::Refused(_)
        | ExternalError::Send(_) => ApiError::new(proc::STATE, detail),
        ExternalError::Conflict => ApiError::new(proc::STALE, detail),
        ExternalError::Unreached(failure) => {
            let refusal = ApiError::new(proc::UNAVAILABLE, detail);
            match *failure {
                ChannelError::Refused { status } => refusal.upstream_status(status),
                _ => refusal,
            }
        }
        ExternalError::Decision(refusal) => super::proposal_ops::refused(*refusal),
        ExternalError::Settings(_) => ApiError::new(proc::UNAVAILABLE, detail),
        ExternalError::Dispatch(_) | ExternalError::Lane(_) | ExternalError::Store(_) => {
            ApiError::store(&error)
        }
    }
}

impl crate::api::Api {
    /// The service a person's dispatches go through.
    pub(super) fn external_requests(&self) -> Result<&ExternalRequests, ApiError> {
        self.external.as_deref().ok_or_else(|| {
            ApiError::new(
                proc::UNAVAILABLE,
                "no external system is configured to dispatch to",
            )
        })
    }

    /// The API, dispatching a person's start of an external request and
    /// confirmation of a dispatch proposal through `external`.
    #[must_use]
    pub fn with_external(mut self, external: ExternalRequests) -> Self {
        self.external = Some(Arc::new(external));
        self
    }
}
