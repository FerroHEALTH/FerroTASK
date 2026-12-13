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
//! target answers `2xx`, each failure recorded on the dispatch. The wire
//! shape is FerroTASK's own design (section 20, Q11): no specification
//! governs it.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrohealth_smart::client::outbound::{OutboundClient, SendError};
use ferrotask_engine::automation::load::Organisation;
use ferrotask_engine::dispatch::{Channel, CorrelationId, Receipt, Request, Target};
use ferrotask_store::dispatch::{self, DispatchError, Sender};
use ferrotask_store::store::Store;
use http::StatusCode;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use serde::Serialize;
use uuid::Uuid;

use crate::settings::snapshot::SettingsCache;

/// The most owed cancellations one round claims.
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

    /// Runs a round every [`crate::scheduler::TICK`] until `stop` is set.
    pub async fn run(self, mut stop: tokio::sync::watch::Receiver<bool>) {
        let mut interval = tokio::time::interval(crate::scheduler::TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                _ = stop.changed() => {}
            }
            if *stop.borrow() {
                return;
            }
            if let Err(error) = self.round().await {
                tracing::warn!(error = %error, "a cancellation round failed; its cancellations stay for the next");
            }
        }
    }
}

/// Starts the cancellation lane over the outbound clients of `systems`.
///
/// The channel names the callback route under `public_url`. `None`, logged,
/// when no system is configured, a client does not build or no public URL
/// is set; owed cancellations then wait.
#[must_use]
pub fn start(
    (store, cache): (&Store, &Arc<SettingsCache>),
    systems: &BTreeMap<Addressee, ferrohealth_smart::config::endpoint::EndpointSection>,
    public_url: Option<&str>,
    stop: tokio::sync::watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    if systems.is_empty() {
        return None;
    }
    let Some(public_url) = public_url else {
        tracing::error!(
            "auth.public_url is not set, so no dispatch can name its callback; owed cancellations wait"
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
                tracing::error!(addressee = ?addressee, error = %error, "an external system's client does not build; owed cancellations wait");
                return None;
            }
        }
    }
    let callback = format!(
        "{}{}/callback_notification",
        public_url.trim_end_matches('/'),
        crate::api::BASE
    );
    let channel = HttpChannel::new((store.clone(), Arc::clone(cache)), clients, &callback);
    Some(tokio::spawn(
        Cancellations::new(store.clone(), channel).run(stop),
    ))
}
