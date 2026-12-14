// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deployment's dispatch channel and the delivery of owed
//! cancellations (`docs/architecture.md` section 7.6).
//!
//! [`HttpChannel`] is the [`Channel`] a `SYSTEM_REQUEST_TASK` and an
//! `EXTERNAL_REQUEST_TASK` dispatch through. It reads the target's `https`
//! endpoint from the current `systems` setting and posts through the
//! outbound client `[[credentials.systems]]` builds for that system or
//! organisation, with its TLS, which its token endpoint shares, its
//! credential and its retry: a
//! `DISPATCH_REQUEST` naming the correlation id and the callback address,
//! or a `DISPATCH_CANCELLATION` naming the correlation id. An endpoint
//! outside the origin of that table's `url` is refused, so a change of the
//! runtime setting never sends a system's token to another host. Anything
//! other than a `2xx` answer is a typed error with the upstream status. [`Cancellations`] delivers each cancellation a
//! timeout, an exit or the end of an execution owed, retried until its
//! target answers `2xx`, each failure recorded on the dispatch.
//! [`Dispatcher`] decides each available `SYSTEM_REQUEST_TASK` the store
//! marked by the check of section 7.6, under the service identity: it sends
//! the call with its evaluated `input_map`, proposes one whose arguments
//! rest on patient data with the arguments frozen (PROC 2.0.0 draft, rule
//! E30), or sets the task's `dispatch_refusal`, and holds the mark of a
//! proposed or refused one. The wire shape is FerroTASK's own design
//! (section 20, Q11): no specification governs it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::client::outbound::{OutboundClient, SendError};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::automation::dispatch::{Call, DispatchRefusal, DispatchVerdict, system_call};
use ferrotask_engine::automation::load::{CDR_AQL, Operation, Organisation, Systems as _};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::dispatch::exchange::{self, Dispatched, Dispatches};
use ferrotask_engine::dispatch::{Channel, CorrelationId, Receipt, Request, Target};
use ferrotask_engine::execution::Caller;
use ferrotask_engine::moves::confirmation::{self, Effect, PolicyRefusal};
use ferrotask_store::artefact::{self, ArtefactError};
use ferrotask_store::dispatch::{self, DispatchError, Prepared, Sender, Sending};
use ferrotask_store::dispatch_due::{self, Due, DueError};
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, Keyring, SubjectError};
use ferrotask_store::transition::Recording;
use http::StatusCode;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use serde::Serialize;
use serde::ser::SerializeMap as _;
use uuid::Uuid;

use crate::callback::Identity;
use crate::scheduler::{DATA_CATEGORY, TICK};
use crate::settings::snapshot::{SettingsCache, Snapshot, Unavailable};
use crate::wake::Wake;

/// The most owed cancellations, and the most dispatch marks, one round
/// claims.
const PER_ROUND: i64 = 16;

/// Who a configured client credential authenticates FerroTASK to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Addressee {
    /// A system, by the name a `SYSTEM_CALL.service` gives.
    Service(String),
    /// An organisation, by its `PARTY_REF`.
    Organisation(Organisation),
}

impl From<&Sender> for Addressee {
    fn from(sender: &Sender) -> Self {
        match sender {
            Sender::Operation { service, .. } => Self::Service(service.clone()),
            Sender::Organisation(organisation) => Self::Organisation(organisation.clone()),
        }
    }
}

/// A dispatch or cancellation that did not reach its target.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelError {
    /// The dispatch has no external target: a hand-off, or an external
    /// request naming no organisation.
    #[error("the dispatch has no external target")]
    NoTarget(#[source] DispatchError),
    /// No dispatch has the correlation id.
    #[error("no dispatch has the correlation id")]
    Unknown,
    /// The `systems` setting configures no endpoint for the target.
    #[error("the systems setting configures no endpoint for the target")]
    NoEndpoint,
    /// `[[credentials.systems]]` configures no client for the target.
    #[error("no outbound client is configured for the target")]
    NoCredentials,
    /// The endpoint is no URL, or lies outside the origin of the target's
    /// `[[credentials.systems]]` table.
    #[error("the endpoint lies outside the configured origin of its target")]
    OutsideOrigin,
    /// The runtime settings could not be read.
    #[error("the runtime settings could not be read")]
    Settings(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The target was not reached, or no token for it could be had.
    #[error("the target was not reached")]
    Unreached(#[source] SendError),
    /// The target answered with another status than `2xx`.
    #[error("the target answered {status}")]
    Refused {
        /// The status it answered.
        status: StatusCode,
    },
    /// The store could not be read.
    #[error(transparent)]
    Store(#[from] DispatchError),
}

/// The binding class `DISPATCH_REQUEST`: one dispatch as its target
/// receives it.
#[derive(Debug, Serialize)]
struct DispatchRequest<'a> {
    #[serde(rename = "_type")]
    class: &'static str,
    correlation_id: &'a str,
    callback: &'a str,
    task_execution: &'a HierObjectId,
    #[serde(skip_serializing_if = "Option::is_none")]
    service: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_kind: Option<&'a openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments: Option<Inputs<'a>>,
}

/// A call's inputs on the wire: each value by its parameter's name.
#[derive(Debug)]
struct Inputs<'a>(&'a [ParameterValue]);

impl Serialize for Inputs<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for input in self.0 {
            map.serialize_entry(&input.name, &input.value)?;
        }
        map.end()
    }
}

/// The binding class `DISPATCH_CANCELLATION`: the end of a dispatch's wait.
#[derive(Debug, Serialize)]
struct DispatchCancellation<'a> {
    #[serde(rename = "_type")]
    class: &'static str,
    correlation_id: &'a str,
}

/// The deployment's dispatch channel over `https`.
#[derive(Clone)]
pub struct HttpChannel {
    store: Store,
    cache: Arc<SettingsCache>,
    clients: Arc<BTreeMap<Addressee, OutboundClient>>,
    callback: Arc<str>,
}

impl std::fmt::Debug for HttpChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpChannel")
            .field("callback", &self.callback)
            .field("addressees", &self.clients.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl HttpChannel {
    /// The channel reading endpoints from `cache` and the dispatches from
    /// `store`, posting to each addressee of `clients` through its client,
    /// and naming `callback` as the address callbacks go to.
    #[must_use]
    pub fn new(
        (store, cache): (Store, Arc<SettingsCache>),
        clients: BTreeMap<Addressee, OutboundClient>,
        callback: &str,
    ) -> Self {
        Self {
            store,
            cache,
            clients: Arc::new(clients),
            callback: Arc::from(callback),
        }
    }

    /// The `https` endpoint the current `systems` setting gives `sender`.
    fn endpoint(&self, sender: &Sender) -> Result<String, ChannelError> {
        let snapshot = self
            .cache
            .current()
            .map_err(|error| ChannelError::Settings(Box::new(error)))?;
        let systems = &snapshot.groups().systems;
        let endpoint = match sender {
            Sender::Operation { service, operation } => systems
                .service(service)
                .and_then(|system| system.operations.iter().find(|op| &op.name == operation))
                .map(|operation| operation.endpoint.clone()),
            Sender::Organisation(organisation) => systems
                .organisation(&organisation.namespace, &organisation.id)
                .map(|organisation| organisation.endpoint.clone()),
        };
        endpoint.ok_or(ChannelError::NoEndpoint)
    }

    /// Posts `body` to `endpoint` through `addressee`'s client, which
    /// retries and renews a refused token as its table says.
    async fn post(
        &self,
        addressee: &Addressee,
        endpoint: &str,
        body: &impl Serialize,
    ) -> Result<(), ChannelError> {
        let client = self
            .clients
            .get(addressee)
            .ok_or(ChannelError::NoCredentials)?;
        let url = url::Url::parse(endpoint).map_err(|_not_url| ChannelError::OutsideOrigin)?;
        if url.origin() != client.url().origin() {
            return Err(ChannelError::OutsideOrigin);
        }
        let answer = client
            .send(&http::Method::POST, &url, |request| request.json(body))
            .await
            .map_err(ChannelError::Unreached)?;
        let status = answer.status();
        if status.is_success() {
            Ok(())
        } else {
            Err(ChannelError::Refused { status })
        }
    }

    /// Sends `sender` the cancellation of the dispatch `correlation_id`.
    ///
    /// # Errors
    ///
    /// The [`ChannelError`] of a cancellation that did not reach its
    /// target.
    pub async fn cancel_to(
        &self,
        sender: &Sender,
        correlation_id: Uuid,
    ) -> Result<(), ChannelError> {
        let endpoint = self.endpoint(sender)?;
        let id = correlation_id.to_string();
        self.post(
            &Addressee::from(sender),
            &endpoint,
            &DispatchCancellation {
                class: "DISPATCH_CANCELLATION",
                correlation_id: &id,
            },
        )
        .await
    }
}

impl HttpChannel {
    /// Sends `prepared`'s dispatch with `arguments` once under a new
    /// correlation id, as the engine or, for `by`, inside that person's
    /// request confirming `proposal` when it names one, and returns the id
    /// with what [`exchange::send`] did.
    ///
    /// # Errors
    ///
    /// Returns the [`exchange::SendError`] of a move the table refuses;
    /// nothing is then sent.
    pub async fn make(
        &self,
        prepared: &Prepared,
        (arguments, proposal): (Vec<ParameterValue>, Option<HierObjectId>),
        by: Option<&Caller>,
    ) -> Result<(Uuid, Dispatched<ChannelError>), exchange::SendError> {
        // NOTE: PROC 2.0.0 draft, rule E11: each dispatch carries a correlation id no other shares.
        let correlation_id = Uuid::now_v7();
        let request = Request {
            correlation_id: CorrelationId::new(correlation_id.to_string()),
            task_execution: prepared.task.uid.clone(),
            target: prepared.dispatchable.target().clone(),
            arguments,
            proposal,
        };
        let made = exchange::send(
            self,
            &mut Dispatches::default(),
            &prepared.dispatchable,
            &prepared.task.state,
            (&request, by),
        )
        .await?;
        Ok((correlation_id, made))
    }
}

impl Channel for HttpChannel {
    type Error = ChannelError;

    async fn send(&self, request: &Request) -> Result<Receipt, ChannelError> {
        let sender = dispatch::addressee(&request.target).map_err(ChannelError::NoTarget)?;
        let endpoint = self.endpoint(&sender)?;
        let (service, operation, request_kind) = match (&request.target, &sender) {
            (_, Sender::Operation { service, operation }) => {
                (Some(service.as_str()), Some(operation.as_str()), None)
            }
            (Target::ExternalRequest { request_kind, .. }, Sender::Organisation(_)) => {
                (None, None, Some(request_kind.as_ref()))
            }
            (_, Sender::Organisation(_)) => (None, None, None),
        };
        self.post(
            &Addressee::from(&sender),
            &endpoint,
            &DispatchRequest {
                class: "DISPATCH_REQUEST",
                correlation_id: request.correlation_id.as_str(),
                callback: &self.callback,
                task_execution: &request.task_execution,
                service,
                operation,
                request_kind,
                arguments: service.map(|_| Inputs(&request.arguments)),
            },
        )
        .await?;
        Ok(Receipt::default())
    }

    async fn cancel(&self, correlation_id: &CorrelationId) -> Result<(), ChannelError> {
        let id = Uuid::try_parse(correlation_id.as_str())
            .map_err(|_never_issued| ChannelError::Unknown)?;
        let sender = dispatch::sent_to(self.store.pool(), id)
            .await?
            .ok_or(ChannelError::Unknown)?;
        self.cancel_to(&sender, id).await
    }
}

/// The lane that delivers every owed cancellation.
#[derive(Debug, Clone)]
pub struct Cancellations {
    store: Store,
    channel: HttpChannel,
}

impl Cancellations {
    /// The lane over `store`, delivering through `channel`.
    #[must_use]
    pub fn new(store: Store, channel: HttpChannel) -> Self {
        Self { store, channel }
    }

    /// How long the lane may rest after its rounds: [`TICK`] while a mark
    /// the dispatch round takes waits, when `dispatching`, and otherwise
    /// until the next owed cancellation falls due.
    async fn rest(&self, dispatching: bool) -> Duration {
        let next = async {
            if dispatching && dispatch_due::waiting(self.store.pool()).await? {
                return Ok(TICK);
            }
            let next = ferrotask_store::wake::cancellation(self.store.pool()).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(crate::wake::until(next.at, next.now))
        };
        next.await.unwrap_or_else(|error| {
            tracing::warn!(error = %crate::chain(&*error), "the dispatch lane's next due instant could not be read");
            TICK
        })
    }

    /// Delivers the due owed cancellations once and returns how many
    /// reached their target.
    ///
    /// # Errors
    ///
    /// Returns [`DispatchError`] when a store step fails; what the round
    /// did not commit stays for the next.
    pub async fn round(&self) -> Result<usize, DispatchError> {
        let mut tx = self.store.pool().begin().await?;
        let owed = dispatch::owed(&mut tx, PER_ROUND).await?;
        let mut delivered = 0;
        for cancellation in owed {
            match self
                .channel
                .cancel_to(&cancellation.sender, cancellation.correlation_id)
                .await
            {
                Ok(()) => {
                    dispatch::cancellation_delivered(&mut tx, cancellation.correlation_id).await?;
                    delivered += 1;
                }
                Err(error) => {
                    tracing::warn!(
                        correlation_id = %cancellation.correlation_id,
                        error = %error,
                        "a dispatch's cancellation did not reach its target; it is tried again"
                    );
                    dispatch::cancellation_failed(
                        &mut tx,
                        cancellation.correlation_id,
                        &error.to_string(),
                    )
                    .await?;
                }
            }
        }
        tx.commit().await?;
        Ok(delivered)
    }
}

/// A dispatch round that failed; what it did not commit stays for the next.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LaneError {
    /// The runtime settings could not be read.
    #[error(transparent)]
    Settings(#[from] Unavailable),
    /// The marks could not be taken.
    #[error(transparent)]
    Due(#[from] DueError),
    /// A dispatch step failed.
    #[error(transparent)]
    Dispatch(#[from] DispatchError),
    /// The approval could not be read.
    #[error(transparent)]
    Approval(#[from] ArtefactError),
    /// The execution's subject key could not be opened.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The execution's records are sealed and no key-encryption key is
    /// configured.
    #[error("the execution's records are sealed and no key-encryption key is configured")]
    NoKek,
    /// The engine refused the dispatch's move.
    #[error(transparent)]
    Send(#[from] exchange::SendError),
    /// The proposal or the refusal was not recorded.
    #[error(transparent)]
    Record(#[from] Box<ExecutorError>),
    /// The task's `confirmation` is outside its set.
    #[error(transparent)]
    Confirmation(#[from] PolicyRefusal),
    /// The database clock read as no instant.
    #[error("the database clock read as no instant")]
    Clock(#[source] jiff::Error),
    /// A statement failed.
    #[error("a dispatch lane statement failed")]
    Store(#[from] sqlx::Error),
}

/// What the lane did with one mark.
#[derive(Debug)]
enum Step {
    /// The task needs no dispatch by the engine, or was dispatched.
    Done,
    /// The dispatch was proposed or refused; the mark waits for a change.
    Held,
}

/// The lane that dispatches each available `SYSTEM_REQUEST_TASK` the
/// engine makes by itself (section 7.6).
pub struct Dispatcher<C> {
    store: Store,
    channel: HttpChannel,
    keyring: Option<Keyring>,
    service: Identity<C>,
}

impl<C> std::fmt::Debug for Dispatcher<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dispatcher")
            .field("channel", &self.channel)
            .field("keyring", &self.keyring.is_some())
            .finish_non_exhaustive()
    }
}

impl<C: CdrPort<Error = CdrError> + Sync> Dispatcher<C> {
    /// The lane over `store`, sending through `channel` and acting as
    /// `service`, opening sealed records through `keyring`.
    #[must_use]
    pub fn new(
        store: Store,
        channel: HttpChannel,
        keyring: Option<Keyring>,
        service: Identity<C>,
    ) -> Self {
        Self {
            store,
            channel,
            keyring,
            service,
        }
    }

    /// Decides the due marks once and returns how many dispatches it made.
    ///
    /// A mark whose task is no longer available, or is no system request
    /// the engine dispatches, is dropped; a call the engine may make is sent
    /// and recorded; a proposed or refused one holds its mark until the
    /// settings or a context value of its execution change. A mark whose
    /// step fails stays for the next round.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError`] when the settings cannot be read or a mark
    /// step on the store fails.
    pub async fn round(&self) -> Result<usize, LaneError> {
        let snapshot = self.channel.cache.current()?;
        let mut tx = self.store.pool().begin().await?;
        let marks = dispatch_due::take(&mut tx, snapshot.version(), PER_ROUND).await?;
        let mut dispatched = 0;
        for due in marks {
            match self.decide(&due, &snapshot).await {
                Ok((Step::Done, sent)) => {
                    dispatch_due::done(&mut tx, due.task).await?;
                    dispatched += usize::from(sent);
                }
                Ok((Step::Held, _)) => {
                    dispatch_due::hold(&mut tx, due.task, snapshot.version()).await?;
                }
                Err(error) => {
                    tracing::warn!(task = %due.task, error = %crate::chain(&error), "a task's dispatch was not decided; it is tried again");
                }
            }
        }
        tx.commit().await?;
        Ok(dispatched)
    }

    /// Decides one mark, and whether it sent a dispatch.
    async fn decide(&self, due: &Due, snapshot: &Snapshot) -> Result<(Step, bool), LaneError> {
        let key = self.key(due.key_id).await?;
        let prepared = match dispatch::prepare(self.store.pool(), due.task, key.as_ref()).await {
            Ok(prepared) => prepared,
            Err(DispatchError::NotADispatch | DispatchError::NoSender) => {
                return Ok((Step::Done, false));
            }
            Err(DispatchError::Resolve(refusal)) => {
                tracing::warn!(task = %due.task, refusal = %refusal, "a dispatch task breaks an invariant; it is held");
                return Ok((Step::Held, false));
            }
            Err(error) => return Err(error.into()),
        };
        let Target::SystemRequest { call, confirmation } = prepared.dispatchable.target() else {
            return Ok((Step::Done, false));
        };
        let service = ferrotask_engine::system_call::service(call);
        if prepared.task.state != TaskState::Available || service == CDR_AQL {
            return Ok((Step::Done, false));
        }
        let now = self.now().await?;
        let recording = self.recording(key.as_ref());
        let refuse = async |refusal: DispatchRefusal| {
            dispatch_due::refuse(
                self.store.pool(),
                &prepared,
                refusal.coded(),
                &now,
                recording,
            )
            .await
            .map(|()| (Step::Held, false))
            .map_err(|error| LaneError::Record(Box::new(error)))
        };
        let inputs = match dispatch::call_inputs(self.store.pool(), &prepared, key.as_ref()).await {
            Ok(inputs) => inputs,
            Err(DispatchError::Arguments(_)) => {
                return refuse(DispatchRefusal::ArgumentsUnevaluable).await;
            }
            Err(error) => return Err(error.into()),
        };
        let effect = confirmation::effect(confirmation, inputs.basis.origin)?;
        match verdict(&self.store, snapshot, &prepared, effect).await? {
            DispatchVerdict::Send => {
                let arguments = inputs.parameters;
                self.send(&prepared, arguments, &now, recording).await?;
                Ok((Step::Done, true))
            }
            DispatchVerdict::Propose => {
                dispatch_due::propose(self.store.pool(), &prepared, &inputs, &now, recording)
                    .await
                    .map_err(|error| LaneError::Record(Box::new(error)))?;
                Ok((Step::Held, false))
            }
            DispatchVerdict::Refuse(refusal) => refuse(refusal).await,
        }
    }

    /// Sends `prepared`'s dispatch with `arguments` under a new correlation
    /// id, and records it; a dispatch the channel could not make fails the
    /// task.
    async fn send(
        &self,
        prepared: &Prepared,
        arguments: Vec<ParameterValue>,
        now: &ZonedDateTime,
        recording: Recording<'_>,
    ) -> Result<(), LaneError> {
        let (correlation_id, made) = self.channel.make(prepared, (arguments, None), None).await?;
        if let Some(failure) = &made.failure {
            tracing::warn!(task = %prepared.task.uid.value(), error = %crate::chain(failure), "a dispatch did not reach its target; its task fails");
        }
        dispatch::sent(
            self.store.pool(),
            &self.service.cdr,
            &Sending {
                prepared,
                correlation_id,
                dispatched: &made,
                confirms: None,
                now,
            },
            recording,
        )
        .await?;
        Ok(())
    }

    /// The database clock's instant, in UTC.
    async fn now(&self) -> Result<ZonedDateTime, LaneError> {
        let micros: i64 =
            sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
                .fetch_one(self.store.pool())
                .await?;
        Ok(jiff::Timestamp::from_microsecond(micros)
            .map_err(LaneError::Clock)?
            .to_zoned_datetime(jiff::tz::TimeZone::UTC))
    }

    /// How the lane's acts on records sealed under `key` are recorded.
    fn recording<'a>(&'a self, key: Option<&'a SubjectKey>) -> Recording<'a> {
        Recording {
            data_category: DATA_CATEGORY,
            subject: key,
            service: Some(&self.service.client_id),
            keyring: self.keyring.as_ref(),
        }
    }

    /// The subject key `key_id` names, when the execution's records are
    /// sealed.
    async fn key(&self, key_id: Option<Uuid>) -> Result<Option<SubjectKey>, LaneError> {
        let Some(key_id) = key_id else {
            return Ok(None);
        };
        let kek = self
            .keyring
            .as_ref()
            .map(Keyring::kek)
            .ok_or(LaneError::NoKek)?;
        Ok(subject::key_by_id(self.store.pool(), key_id, kek).await?)
    }
}

/// What the engine does with `prepared`'s system call under `effect`, by
/// the operation the current `snapshot` declares against the one the
/// latest approval of its definition confirmed.
///
/// # Errors
///
/// Returns [`LaneError`] when the approval cannot be read.
pub(crate) async fn verdict(
    store: &Store,
    snapshot: &Snapshot,
    prepared: &Prepared,
    effect: Effect,
) -> Result<DispatchVerdict, LaneError> {
    let Target::SystemRequest { call, .. } = prepared.dispatchable.target() else {
        return Ok(DispatchVerdict::Refuse(DispatchRefusal::Undeclared));
    };
    let service = ferrotask_engine::system_call::service(call);
    let mut conn = store.pool().acquire().await?;
    let name = crate::approval::operation_key(&(service.to_owned(), call.operation.clone()));
    let classes = artefact::action_classes(&mut conn, &prepared.artefact_hash).await?;
    let signatures = artefact::operation_signatures(&mut conn, &prepared.artefact_hash).await?;
    let approved = classes
        .get(&name)
        .and_then(|class| ActionClass::try_from(class.as_str()).ok())
        .zip(signatures.get(&name))
        .map(|(class, signature)| Operation {
            class,
            signature: signature.clone(),
        });
    let current = snapshot
        .groups()
        .systems
        .operation(service, &call.operation);
    Ok(system_call(&Call {
        service,
        approved: approved.as_ref(),
        current: current.as_ref(),
        effect,
    }))
}

/// Runs the cancellation round and, under a service identity, the dispatch
/// round, then sleeps until a mark or an owed cancellation falls due, at
/// most a minute, woken early when one is made or a halt, a setting or a
/// suspension moves, until `stop` is set; a failed round is tried again
/// after [`TICK`].
async fn run<C: CdrPort<Error = CdrError> + Sync>(
    cancellations: Cancellations,
    dispatcher: Option<Dispatcher<C>>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let wake = Wake::follow(&cancellations.store, ferrotask_store::wake::DISPATCH, TICK);
    let mut rest = Duration::ZERO;
    while wake.rest(rest, &mut stop).await {
        rest = Duration::ZERO;
        if let Err(error) = cancellations.round().await {
            tracing::warn!(error = %error, "a cancellation round failed; its cancellations stay for the next");
            rest = TICK;
        }
        if let Some(dispatcher) = &dispatcher
            && let Err(error) = dispatcher.round().await
        {
            tracing::warn!(error = %crate::chain(&error), "a dispatch round failed; its marks stay for the next");
            rest = TICK;
        }
        if rest.is_zero() {
            rest = cancellations.rest(dispatcher.is_some()).await;
        }
    }
}

/// The channel over the outbound clients of `systems`, naming the callback
/// route under `public_url`.
///
/// `None`, logged, when no system is configured, a client does not build or
/// no public URL is set; nothing is then dispatched.
#[must_use]
pub fn channel(
    (store, cache): (&Store, &Arc<SettingsCache>),
    systems: &BTreeMap<Addressee, ferrohealth_smart::config::endpoint::EndpointSection>,
    public_url: Option<&str>,
) -> Option<HttpChannel> {
    if systems.is_empty() {
        return None;
    }
    let Some(public_url) = public_url else {
        tracing::error!(
            "auth.public_url is not set, so no dispatch can name its callback; nothing is dispatched"
        );
        return None;
    };
    let mut clients = BTreeMap::new();
    for (addressee, endpoint) in systems {
        match OutboundClient::build_sharing_tls(
            endpoint,
            "credentials.systems.endpoint",
            &ferrohealth_smart::config::ServerTls,
        ) {
            Ok(client) => {
                clients.insert(addressee.clone(), client);
            }
            Err(error) => {
                tracing::error!(addressee = ?addressee, error = %error, "an external system's client does not build; nothing is dispatched");
                return None;
            }
        }
    }
    let callback = format!(
        "{}{}/callback_notification",
        public_url.trim_end_matches('/'),
        crate::api::BASE
    );
    Some(HttpChannel::new(
        (store.clone(), Arc::clone(cache)),
        clients,
        &callback,
    ))
}

/// Starts the cancellation lane over `channel`, and the dispatch lane
/// acting as `service` with sealed records opened through `keyring`.
#[must_use]
pub fn start<C: CdrPort<Error = CdrError> + Send + Sync + 'static>(
    store: &Store,
    channel: HttpChannel,
    (service, keyring): (Option<Identity<C>>, Option<Keyring>),
    stop: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let dispatcher =
        service.map(|service| Dispatcher::new(store.clone(), channel.clone(), keyring, service));
    tokio::spawn(run(
        Cancellations::new(store.clone(), channel),
        dispatcher,
        stop,
    ))
}
