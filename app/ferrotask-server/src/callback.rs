// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The callback endpoint for configured systems and organisations.
//!
//! A `CALLBACK_NOTIFICATION` comes from a configured system or
//! organisation, each authenticated as that sender (PROC 2.0.0 draft,
//! `CALLBACK_NOTIFICATION` and rule E11; `docs/architecture.md` sections
//! 7.6 and 11.1).
//!
//! `POST /callback_notification` sits behind the guard of the REST API, so the
//! sender presents an access token, and its OAuth 2.0 client names it: the
//! `client_id` of one system or organisation of the `systems` runtime
//! setting. The callback is matched to its task execution by its
//! `correlation_id` alone and accepted only from the system or organisation
//! the dispatch went to, so one configured system cannot report on
//! another's dispatch. A callback whose id names no open dispatch, or that
//! comes from another sender, gets the same answer and is recorded nowhere.
//! One that would have ended the wait and is refused after the match writes no
//! history either: its dispatch keeps the time and the refusal's code, which
//! the operator's list of what needs attention shows while the task waits.
//! With a `completed` outcome a `SYSTEM_REQUEST_TASK` that commits to an EHR
//! may carry its output as a FLAT document of the task's template, which
//! becomes the task's engine commit point in the transaction that finishes
//! the task (section 9.4). The body's shape beside the draft's class, the
//! authentication and the answers are FerroTASK's own design.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use ferrotask_cdr::commit::compose::{CommitTemplate, ComposeError, FlatDocument};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::{CdrPort, EhrId, EngineAudit, Template, TemplateId};
use ferrotask_engine::dispatch::exchange::CallbackError;
use ferrotask_engine::dispatch::outputs::OutputError;
use ferrotask_engine::dispatch::{Target, Values};
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::patient;
use ferrotask_operator_api::settings::schema::Parameter;
use ferrotask_store::clock;
use ferrotask_store::dispatch::{self, CalledBack, Calling, DispatchError, OpenDispatch, Sender};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, Keyring, SubjectError};
use ferrotask_store::transition::Recording;
use http::StatusCode;
use jiff::Timestamp;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;

use crate::api::error::{ApiError, Code, proc};
use crate::settings::snapshot::SettingsCache;
use crate::smart::guard::Acting;
use crate::task::{self, Output, TaskError};
use ferrotask_operator_api::settings::schema::Systems;

/// The route of the callback endpoint, below `{base}`.
pub const ROUTE: &str = "/ferrotask/rest/openehr/v1/callback_notification";

/// The body of a callback: the draft's `CALLBACK_NOTIFICATION` and, with a
/// `completed` outcome, the system task's output as a FLAT document of the
/// task's template.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    /// The notification.
    pub notification: CallbackNotification,
    /// The output to commit, for a task that commits to an EHR.
    #[serde(default)]
    pub output: Option<FlatDocument>,
    /// The system call's outputs by the operation's output name, which its
    /// `output_map` binds, with a `completed` outcome.
    #[serde(default)]
    pub outputs: Option<Values>,
}

/// A callback that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The caller's client is no system or organisation the `systems`
    /// setting configures, or the token names no client.
    #[error("the caller is no configured system or organisation")]
    Unconfigured,
    /// No open dispatch has the correlation id, or the dispatch went to
    /// another sender.
    #[error("no open dispatch of the caller has the correlation id")]
    NoOpenDispatch,
    /// The task changed while the callback was applied; the sender sends it
    /// again.
    #[error("the task changed under the callback")]
    Conflict,
    /// The outcome has no transition from the task's state.
    #[error("the callback's outcome has no transition from the task's state")]
    NoTransition,
    /// An entry the callback reports is outside the task's EHR.
    #[error("an entry the callback reports is outside the task's EHR")]
    Entries,
    /// The callback completes the task with an entry of a composition
    /// version that is not complete.
    #[error("an entry the callback names is in a composition version that is not complete")]
    Unfinished,
    /// The output is refused.
    #[error(transparent)]
    Output(#[from] OutputRefusal),
    /// What the callback needs cannot be reached now: the settings, the
    /// service identity, the key-encryption key or the CDR.
    #[error("the callback cannot be applied now")]
    Unavailable(#[source] Option<Box<dyn std::error::Error + Send + Sync>>),
    /// The store failed.
    #[error("the callback was not applied")]
    Failed(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// An output the callback cannot carry.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OutputRefusal {
    /// The outcome is not `completed`.
    #[error("an output comes only with a completed outcome")]
    NotCompleted,
    /// The task is no system request that commits to an EHR.
    #[error("the task is no system request that commits to an EHR")]
    NoCommit,
    /// The task's template cannot build a composition.
    #[error("the task's template cannot build the output")]
    Template(#[source] Option<ComposeError>),
    /// The output is refused before the CDR sees it.
    #[error(transparent)]
    Task(#[from] TaskError),
    /// The task makes no system call the `systems` setting declares, so it
    /// reports no outputs.
    #[error("the task makes no declared system call, which reports outputs")]
    NoCall,
    /// The outputs do not bind through the call's `output_map`.
    #[error(transparent)]
    Outputs(Box<OutputError>),
}

impl Refusal {
    /// The binding's refusal code (PROC 2.0.0 draft, "REST binding (ITS)",
    /// "Errors and refusal codes").
    #[must_use]
    pub fn code(&self) -> Code {
        match self {
            Self::Unconfigured => proc::FORBIDDEN,
            Self::NoOpenDispatch => proc::CORRELATION,
            Self::Conflict | Self::NoTransition => proc::STATE,
            Self::Entries => proc::ENTRIES,
            Self::Output(OutputRefusal::NoCall | OutputRefusal::Outputs(_)) => proc::PARAMETER,
            Self::Unfinished | Self::Output(_) => proc::COMMIT,
            Self::Unavailable(_) => proc::UNAVAILABLE,
            Self::Failed(_) => proc::FAILED,
        }
    }

    /// The HTTP status the refusal answers with.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.code().status()
    }
}

/// The service identity a callback's moves act under: its OAuth 2.0
/// `client_id` and its CDR port.
#[derive(Debug, Clone)]
pub struct Identity<C> {
    /// The service identity's client.
    pub client_id: String,
    /// The CDR port acting for it.
    pub cdr: C,
}

/// The callback service.
pub struct Callbacks<C> {
    store: Store,
    cache: Arc<SettingsCache>,
    keyring: Option<Keyring>,
    service: Option<Identity<C>>,
}

impl<C> std::fmt::Debug for Callbacks<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Callbacks")
            .field("keyring", &self.keyring.is_some())
            .field("service", &self.service.is_some())
            .finish_non_exhaustive()
    }
}

impl<C: CdrPort<Error = CdrError> + Sync> Callbacks<C> {
    /// The service over `store`, reading the `systems` setting from
    /// `cache`, opening sealed records through `keyring` and acting as `service`;
    /// without a service identity every callback is refused as
    /// unavailable.
    #[must_use]
    pub fn new(
        store: Store,
        cache: Arc<SettingsCache>,
        keyring: Option<Keyring>,
        service: Option<Identity<C>>,
    ) -> Self {
        Self {
            store,
            cache,
            keyring,
            service,
        }
    }

    /// Applies `body`, sent by the OAuth 2.0 client `client_id`.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`], which writes no history.
    pub async fn accept(
        &self,
        client_id: Option<&str>,
        body: &Body,
    ) -> Result<CalledBack, Refusal> {
        let client_id = client_id
            .filter(|client| !client.is_empty())
            .ok_or(Refusal::Unconfigured)?;
        let snapshot = self
            .cache
            .current()
            .map_err(|unavailable| Refusal::Unavailable(Some(Box::new(unavailable))))?;
        let systems = &snapshot.groups().systems;
        if !configured(systems, client_id) {
            return Err(Refusal::Unconfigured);
        }
        // NOTE: PROC 2.0.0 draft, rule E11: a callback is matched by its correlation id alone, and one FerroTASK never issued names no dispatch.
        let correlation_id: Uuid = body
            .notification
            .correlation_id
            .parse()
            .map_err(|_never_issued| Refusal::NoOpenDispatch)?;
        let open = dispatch::open(self.store.pool(), correlation_id)
            .await
            .map_err(failed)?
            .ok_or(Refusal::NoOpenDispatch)?;
        // NOTE: docs/architecture.md section 7.6: a callback from another sender than the dispatch's target is refused as one that names no dispatch.
        if !sent_to(&open, systems, client_id) {
            return Err(Refusal::NoOpenDispatch);
        }
        let applied = self.apply(&open, systems, client_id, body).await;
        if let Err(refusal) = &applied
            && matches!(
                body.notification.outcome,
                CallbackOutcome::Completed | CallbackOutcome::Failed | CallbackOutcome::Rejected
            )
        {
            self.refused(correlation_id, refusal).await;
        }
        applied
    }

    /// Records the refusal of a callback that would have ended the wait of
    /// the open dispatch `correlation_id`. The caller gets its refusal
    /// whether or not the record is written.
    async fn refused(&self, correlation_id: Uuid, refusal: &Refusal) {
        let code = refusal.code();
        if let Err(error) =
            dispatch::callback_refused(self.store.pool(), correlation_id, code.code()).await
        {
            tracing::warn!(
                error = %crate::chain(&error),
                code = code.code(),
                "a refused callback was not recorded"
            );
        }
    }

    /// Applies `body` to the dispatch `open` its sender was matched to.
    async fn apply(
        &self,
        open: &OpenDispatch,
        systems: &Systems,
        client_id: &str,
        body: &Body,
    ) -> Result<CalledBack, Refusal> {
        let service = self.service.as_ref().ok_or(Refusal::Unavailable(None))?;
        let key = self.key(open.execution_id).await?;
        let prepared = dispatch::prepare(self.store.pool(), open.task_execution, key.as_ref())
            .await
            .map_err(failed)?;
        let now = self.now().await?;
        let output = match &body.output {
            None => None,
            Some(flat) => Some(
                self.output(service, &prepared, &body.notification, flat, now)
                    .await?,
            ),
        };
        let entries = body.notification.entries.clone().unwrap_or_default();
        let placement = patient::place(&service.cdr, prepared.home.as_ref(), entries)
            .await
            .map_err(|error| Refusal::Unavailable(Some(Box::new(error))))?;
        // NOTE: PROC 2.0.0 draft, REST binding, UPDATE_TASK_TRANSITION.composition: a callback with outcome completed names no entry of a version that is not complete.
        if body.notification.outcome == CallbackOutcome::Completed && placement.unfinished() {
            return Err(Refusal::Unfinished);
        }
        // NOTE: docs/architecture.md section 7.6: a sender is named by its client_id, as the service identity is.
        let sender = PartyProxy::PartyIdentified(
            PartyIdentifiedData {
                external_ref: None,
                name: Some(client_id.to_owned()),
                identifiers: None,
            }
            .into(),
        );
        let declared = match &body.outputs {
            None => None,
            Some(_) => Some(declared(systems, &prepared, &body.notification)?),
        };
        let point = output.as_ref().map(crate::commit::Composed::point);
        dispatch::callback(
            self.store.pool(),
            &service.cdr,
            &Calling {
                notification: &body.notification,
                correlation_id: open.correlation_id,
                expected: prepared.row_version,
                placement: &placement,
                sender: &sender,
                output: point.as_ref(),
                outputs: body.outputs.as_ref().zip(declared.as_deref()),
                now: &now.to_zoned_datetime(jiff::tz::TimeZone::UTC),
            },
            Recording {
                subject: key.as_ref(),
                service: Some(&service.client_id),
                keyring: self.keyring.as_ref(),
            },
        )
        .await
        .map_err(refused)
    }

    /// The subject key of `execution`, when its records are sealed.
    async fn key(&self, execution: Uuid) -> Result<Option<SubjectKey>, Refusal> {
        let key_id: Option<Uuid> =
            sqlx::query_scalar("SELECT key_id FROM work_plan_execution WHERE execution_id = $1")
                .bind(execution)
                .fetch_one(self.store.pool())
                .await
                .map_err(failed)?;
        let Some(key_id) = key_id else {
            return Ok(None);
        };
        let kek = self
            .keyring
            .as_ref()
            .map(Keyring::kek)
            .ok_or(Refusal::Unavailable(None))?;
        subject::key_by_id(self.store.pool(), key_id, kek)
            .await
            .map_err(|error: SubjectError| Refusal::Failed(Box::new(error)))?
            // NOTE: docs/architecture.md section 8.5: an erased subject's executions keep no open dispatch.
            .ok_or(Refusal::NoOpenDispatch)
            .map(Some)
    }

    /// The database clock's instant, the one clock of an engine move
    /// (section 25.4).
    async fn now(&self) -> Result<Timestamp, Refusal> {
        clock::now(self.store.pool()).await.map_err(failed)
    }

    /// Checks the output `flat` of `prepared` and builds its commit point.
    async fn output(
        &self,
        service: &Identity<C>,
        prepared: &dispatch::Prepared,
        notification: &CallbackNotification,
        flat: &FlatDocument,
        now: Timestamp,
    ) -> Result<crate::commit::Composed, Refusal> {
        if notification.outcome != CallbackOutcome::Completed {
            return Err(OutputRefusal::NotCompleted.into());
        }
        let system = matches!(prepared.dispatchable.target(), Target::SystemRequest { .. });
        if !system || prepared.dispatchable.commits() != Commits::ToEhr {
            return Err(OutputRefusal::NoCommit.into());
        }
        let template_id = prepared
            .template
            .as_ref()
            .ok_or(OutputRefusal::Template(None))?;
        let served = service
            .cdr
            .template(&TemplateId::Adl14(template_id.value.clone()))
            .await
            .map_err(|error| Refusal::Unavailable(Some(Box::new(error))))?;
        let Template::Adl14(xml) = served else {
            return Err(OutputRefusal::Template(None).into());
        };
        let template = CommitTemplate::from_opt14(&xml)
            .map_err(|error| OutputRefusal::Template(Some(error)))?;
        let home = prepared
            .home
            .as_ref()
            .ok_or(OutputRefusal::Task(TaskError::Patient(
                patient::PatientRefusal::NoPatient,
            )))?;
        let ehr = EhrId::new(home.value());
        let audit = EngineAudit::new(
            prepared.task.item_id.as_str(),
            hex::encode(prepared.artefact_hash),
        );
        Ok(task::output_point(
            &Output {
                execution: prepared.execution_id,
                artefact_hash: &prepared.artefact_hash,
                task: &prepared.task,
                home: prepared.home.as_ref(),
                ehr: &ehr,
                template: &template,
                flat,
                audit: &audit,
            },
            now,
        )
        .map_err(OutputRefusal::Task)?)
    }
}

/// The outputs the operation `prepared`'s call names declares in
/// `systems`, for a callback whose `notification` completes it.
fn declared(
    systems: &Systems,
    prepared: &dispatch::Prepared,
    notification: &CallbackNotification,
) -> Result<Vec<Parameter>, Refusal> {
    if notification.outcome != CallbackOutcome::Completed {
        return Err(OutputRefusal::NotCompleted.into());
    }
    let Target::SystemRequest { call, .. } = prepared.dispatchable.target() else {
        return Err(OutputRefusal::NoCall.into());
    };
    systems
        .service(ferrotask_engine::system_call::service(call))
        .and_then(|system| {
            system
                .operations
                .iter()
                .find(|op| op.name == call.operation)
        })
        .map(|operation| operation.outputs.clone())
        .ok_or_else(|| OutputRefusal::NoCall.into())
}

/// Whether `client_id` is the client of a system or organisation `systems`
/// configures.
fn configured(systems: &Systems, client_id: &str) -> bool {
    systems
        .services
        .iter()
        .any(|system| system.client_id == client_id)
        || systems
            .organisations
            .iter()
            .any(|organisation| organisation.client_id == client_id)
}

/// Whether `open` went to the system or organisation whose client is
/// `client_id`, as `systems` configures it now.
fn sent_to(open: &OpenDispatch, systems: &Systems, client_id: &str) -> bool {
    match &open.sender {
        Sender::Operation { service, .. } => systems
            .service(service)
            .is_some_and(|system| system.client_id == client_id),
        Sender::Organisation(organisation) => systems
            .organisation(&organisation.namespace, &organisation.id)
            .is_some_and(|configured| configured.client_id == client_id),
    }
}

/// The refusal of a store failure.
fn failed(error: impl std::error::Error + Send + Sync + 'static) -> Refusal {
    Refusal::Failed(Box::new(error))
}

/// The refusal a store step answers with.
fn refused(error: DispatchError) -> Refusal {
    match error {
        DispatchError::NoOpenDispatch
        | DispatchError::Callback(CallbackError::NoOpenDispatch | CallbackError::OtherTask) => {
            Refusal::NoOpenDispatch
        }
        DispatchError::Conflict { .. } => Refusal::Conflict,
        DispatchError::Callback(CallbackError::EntriesOutsideEhr) => Refusal::Entries,
        DispatchError::Callback(CallbackError::NoTransition(_)) => Refusal::NoTransition,
        DispatchError::OutputUnfinished => OutputRefusal::NotCompleted.into(),
        DispatchError::OutputsNoCall => OutputRefusal::NoCall.into(),
        DispatchError::Outputs(error) => OutputRefusal::Outputs(error).into(),
        error => Refusal::Failed(Box::new(error)),
    }
}

/// Returns the callback route over `callbacks`, for the guard of the REST
/// API to hold.
pub fn routes<C>(callbacks: Arc<Callbacks<C>>) -> Router
where
    C: CdrPort<Error = CdrError> + Send + Sync + 'static,
{
    Router::new()
        .route(
            ROUTE,
            crate::api::query::Admits::none("callback").guard(post(handle::<C>)),
        )
        .with_state(callbacks)
}

/// `POST /callback_notification`: `204` once the callback is applied, or
/// the refusal's problem details. No answer names the dispatch, the task or the
/// value.
async fn handle<C>(
    State(callbacks): State<Arc<Callbacks<C>>>,
    acting: Acting,
    body: Bytes,
) -> Response
where
    C: CdrPort<Error = CdrError> + Send + Sync + 'static,
{
    let Ok(body) = serde_json::from_slice::<Body>(&body) else {
        return ApiError::new(proc::REQUEST, "the body is no callback").into_response();
    };
    let client = acting
        .access()
        .caller()
        .and_then(|caller| caller.client_id());
    match callbacks.accept(client, &body).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => {
            if matches!(refusal, Refusal::Failed(_) | Refusal::Unavailable(_)) {
                tracing::warn!(error = %crate::chain(&refusal), "a callback was not applied");
            }
            ApiError::new(refusal.code(), refusal.to_string()).into_response()
        }
    }
}
