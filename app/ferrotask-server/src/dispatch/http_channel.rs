// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The HTTP dispatch channel: a dispatch and its cancellation sent to the
//! addressed system.

use super::{Addressee, ChannelError, DispatchCancellation, DispatchRequest, HttpChannel, Inputs};
use crate::settings::snapshot::SettingsCache;
use ferrohealth_smart::client::outbound::OutboundClient;
use ferrotask_engine::dispatch::exchange::{self, Dispatched, Dispatches};
use ferrotask_engine::dispatch::{Channel, CorrelationId, Receipt, Request, Target};
use ferrotask_engine::execution::Caller;
use ferrotask_store::dispatch::{self, Prepared, Sender};
use ferrotask_store::store::Store;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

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
        let sender = dispatch::cancellation::sent_to(self.store.pool(), id)
            .await?
            .ok_or(ChannelError::Unknown)?;
        self.cancel_to(&sender, id).await
    }
}
