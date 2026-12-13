// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The performer's dispatch of an `EXTERNAL_REQUEST_TASK`, made inside the
//! performer's own request under their identity (`docs/architecture.md`
//! section 7.6, owner decision 9).
//!
//! A performer's `commence` of a blocking external request, or `complete`
//! of a non-blocking one, is the dispatch: [`ExternalRequests::start`]
//! checks that the current `systems` setting still configures the
//! recipient organisation's endpoint (`automation::dispatch::external_request`),
//! posts the `DISPATCH_REQUEST` through the deployment's [`HttpChannel`]
//! and records the move as the performer's. A missing endpoint holds the
//! task `available` with the refusal on its dispatch mark until the
//! settings change; a channel failure fails the task by the table's `fail`.

use std::sync::Arc;

use ferrotask_engine::automation::dispatch::{DispatchVerdict, Held, external_request};
use ferrotask_engine::automation::load::Systems as _;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::dispatch::Values;
use ferrotask_engine::dispatch::exchange::SendError;
use ferrotask_engine::execution::Caller;
use ferrotask_store::dispatch::{self, DispatchError, Sender, Sending};
use ferrotask_store::dispatch_due;
use ferrotask_store::store::Store;
use ferrotask_store::transition::{Applied, Recording};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use uuid::Uuid;

use crate::api::error::{ApiError, proc};
use crate::dispatch::{ChannelError, HttpChannel};
use crate::settings::snapshot::{SettingsCache, Unavailable};

/// The deployment's channel to the organisations an external request
/// posts to, with the settings that configure them.
#[derive(Debug, Clone)]
pub struct ExternalRequests {
    channel: HttpChannel,
    cache: Arc<SettingsCache>,
}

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
    /// The dispatch is refused and the task held.
    #[error("the dispatch is held: {0}")]
    Held(Held),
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
    /// Returns [`ExternalError::Held`] when the setting no longer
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
        let configured = snapshot.groups().systems.endpoint(organisation);
        if let DispatchVerdict::Hold(held) = external_request(configured) {
            let mut conn = store.pool().acquire().await?;
            dispatch_due::hold(
                &mut conn,
                starting.task,
                snapshot.version(),
                &held.to_string(),
            )
            .await?;
            return Err(ExternalError::Held(held));
        }
        let (correlation_id, mut made) = self
            .channel
            .make(&prepared, Values::default(), Some(starting.by))
            .await?;
        let failure = made.failure.take();
        let applied = dispatch::sent(
            store.pool(),
            cdr,
            &Sending {
                prepared: &prepared,
                correlation_id,
                dispatched: &made,
                now: starting.now,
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

/// The answer to an external request's start that dispatched nothing or
/// failed.
#[must_use]
pub fn refused(error: &ExternalError) -> ApiError {
    match error {
        ExternalError::NotExternal | ExternalError::Held(_) | ExternalError::Send(_) => {
            ApiError::new(proc::STATE, error.to_string())
        }
        ExternalError::Conflict => ApiError::new(proc::STALE, error.to_string()),
        ExternalError::Unreached(failure) => {
            let refusal = ApiError::new(proc::UNAVAILABLE, error.to_string());
            match **failure {
                ChannelError::Refused { status } => refusal.upstream_status(status),
                _ => refusal,
            }
        }
        ExternalError::Settings(_) => ApiError::new(proc::UNAVAILABLE, error.to_string()),
        ExternalError::Dispatch(_) | ExternalError::Store(_) => ApiError::store(error),
    }
}

impl crate::api::Api {
    /// The API, dispatching a performer's start of an external request
    /// through `external`.
    #[must_use]
    pub fn with_external(mut self, external: ExternalRequests) -> Self {
        self.external = Some(Arc::new(external));
        self
    }
}
