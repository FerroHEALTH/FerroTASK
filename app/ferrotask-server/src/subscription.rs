// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The delivery lane of the event subscriptions (PROC 2.0.0 draft,
//! `subscribe` and rule R17; `docs/architecture.md` section 11.1).
//!
//! Every scheduler tick, [`Deliveries::round`] starts a delivery for every
//! execution a live subscription newly matches, then claims the due
//! deliveries under `FOR UPDATE SKIP LOCKED`, so replicas sharing the store
//! post each once. For each, it opens the execution's history past what
//! was delivered under the service's key-encryption key, keeps the events
//! the filter's `item_ids` and `event_types` select, and posts them as one
//! `EVENT_DELIVERY` to the endpoint. A `2xx` answer moves the delivery on;
//! any other answer, or none, leaves it to be tried again later, so each
//! event reaches the endpoint at least once and in sequence order per
//! execution. An event of an erased subject no longer opens and is passed
//! over. No specification governs the lane: our own design.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ferrotask_store::event_subscription::{self, Due, SubscriptionError};
use ferrotask_store::history;
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, SubjectError};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde::Serialize;
use uuid::Uuid;

use crate::scheduler::TICK;
use crate::settings::snapshot::SettingsCache;
use crate::wake::Wake;

/// The most deliveries one round claims.
const PER_ROUND: i64 = 8;

/// How long one delivery waits for the endpoint's answer.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A round that could not run; its deliveries stay for the next.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DeliveryError {
    /// The HTTP client could not be built.
    #[error("the delivery client could not be built")]
    Client(#[source] reqwest::Error),
    /// The store refused a step.
    #[error(transparent)]
    Store(#[from] SubscriptionError),
    /// A subject's key could not be read.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// A history row did not open or decode.
    #[error("a history row did not open")]
    Event(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The transaction could not begin or commit.
    #[error("a delivery transaction failed")]
    Transaction(#[from] sqlx::Error),
}

/// The binding class `EVENT_DELIVERY`: one execution's events for one
/// subscription.
#[derive(Debug, Serialize)]
struct EventDelivery<'a> {
    #[serde(rename = "_type")]
    class: &'static str,
    subscription: HierObjectId,
    execution: HierObjectId,
    events: &'a [ExecutionEvent],
}

/// The delivery lane of one replica.
#[derive(Clone)]
pub struct Deliveries {
    store: Store,
    kek: Arc<Kek>,
    client: reqwest::Client,
}

impl std::fmt::Debug for Deliveries {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deliveries").finish_non_exhaustive()
    }
}

impl Deliveries {
    /// The lane over `store`, opening history under `kek` and posting over
    /// `tls`.
    ///
    /// # Errors
    ///
    /// Returns [`DeliveryError::Client`] when the HTTP client refuses the
    /// configuration.
    pub fn new(
        store: Store,
        kek: Arc<Kek>,
        tls: &rustls::ClientConfig,
    ) -> Result<Self, DeliveryError> {
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls.clone())
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(DeliveryError::Client)?;
        Ok(Self { store, kek, client })
    }

    /// Runs a round once `settings` are read, then sleeps until the next
    /// delivery falls due, at most a minute, woken early when an event is
    /// recorded, a subscription or an execution is added or a delivery
    /// retimed, until `stop` is set; it returns once the round in hand has
    /// committed or rolled back. A failed round is tried again after
    /// [`TICK`].
    pub async fn run(
        self,
        settings: Arc<SettingsCache>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) {
        let Some(wake) = Wake::after_first_read(
            ferrotask_store::wake::DELIVERY,
            settings.read(),
            &mut stop,
            &self.store,
        )
        .await
        else {
            return;
        };
        let mut rest = Duration::ZERO;
        while wake.rest(rest, &mut stop).await {
            rest = match self.round().await {
                Ok(_moved) => match ferrotask_store::wake::delivery(self.store.pool()).await {
                    Ok(next) => crate::wake::until(next.at, next.now),
                    Err(error) => {
                        tracing::warn!(error = %error, "the delivery lane's next due instant could not be read");
                        TICK
                    }
                },
                Err(error) => {
                    tracing::warn!(error = %error, "a subscription delivery round failed; its deliveries stay for the next");
                    TICK
                }
            };
        }
    }

    /// Runs one round and returns how many deliveries it moved on.
    ///
    /// # Errors
    ///
    /// Returns [`DeliveryError`] when a store step fails; what the round
    /// did not commit stays for the next.
    pub async fn round(&self) -> Result<usize, DeliveryError> {
        event_subscription::track(self.store.pool()).await?;
        let mut tx = self.store.pool().begin().await?;
        let due = event_subscription::claim((&mut tx, self.store.pool()), PER_ROUND).await?;
        let mut moved = 0;
        for delivery in due {
            let key = (delivery.subscription_id, delivery.execution_id);
            match self.deliver(&delivery).await? {
                Some(sequence) => {
                    event_subscription::delivered(&mut tx, key, sequence).await?;
                    moved += 1;
                }
                None => event_subscription::failed(&mut tx, key).await?,
            }
        }
        tx.commit().await?;
        Ok(moved)
    }

    /// Posts `delivery`'s selected events; the last sequence it covers on
    /// a `2xx` answer or when it selects none, `None` otherwise.
    async fn deliver(&self, delivery: &Due) -> Result<Option<i64>, DeliveryError> {
        let Some(last) = delivery.rows.last().map(|row| row.seq) else {
            return Ok(None);
        };
        let events = self.selected(delivery).await?;
        if events.is_empty() {
            return Ok(Some(last));
        }
        let body = EventDelivery {
            class: "EVENT_DELIVERY",
            subscription: HierObjectId::from(delivery.subscription_id),
            execution: HierObjectId::from(delivery.execution_id),
            events: &events,
        };
        let json =
            serde_json::to_vec(&body).map_err(|error| DeliveryError::Event(Box::new(error)))?;
        let answer = self
            .client
            .post(&delivery.endpoint)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(json)
            .send()
            .await;
        match answer {
            Ok(response) if response.status().is_success() => Ok(Some(last)),
            Ok(response) => {
                tracing::warn!(
                    subscription = %delivery.subscription_id,
                    status = %response.status(),
                    "a subscription's endpoint refused a delivery; it is tried again"
                );
                Ok(None)
            }
            Err(error) => {
                let (host, error) = unreached(error);
                tracing::warn!(
                    subscription = %delivery.subscription_id,
                    host,
                    error,
                    "a subscription's endpoint was not reached; the delivery is tried again"
                );
                Ok(None)
            }
        }
    }

    /// The events of `delivery`'s rows its filter selects, in sequence
    /// order.
    async fn selected(&self, delivery: &Due) -> Result<Vec<ExecutionEvent>, DeliveryError> {
        let mut keys: BTreeMap<Uuid, Option<SubjectKey>> = BTreeMap::new();
        let items: BTreeMap<String, &str> = delivery
            .items
            .iter()
            .map(|(id, item)| (id.to_string(), item.as_str()))
            .collect();
        let mut events = Vec::with_capacity(delivery.rows.len());
        for row in &delivery.rows {
            let opened = match (row.key_id, &row.seal_algorithm) {
                (Some(key_id), Some(algorithm)) => {
                    if let std::collections::btree_map::Entry::Vacant(vacant) = keys.entry(key_id) {
                        vacant.insert(
                            subject::key_by_id(self.store.pool(), key_id, &self.kek).await?,
                        );
                    }
                    // NOTE: docs/architecture.md section 8.5: an erased subject's events no longer open, and are passed over.
                    let Some(Some(key)) = keys.get(&key_id) else {
                        continue;
                    };
                    Some(
                        key.open(history::BODY_COLUMN, algorithm, &row.body)
                            .map_err(|error| DeliveryError::Event(Box::new(error)))?,
                    )
                }
                _ => None,
            };
            let body = opened.as_deref().map_or(row.body.as_slice(), Vec::as_slice);
            let Some(event) = history::decode(&row.event_kind, body)
                .map_err(|error| DeliveryError::Event(Box::new(error)))?
            else {
                continue;
            };
            if selects(&delivery.filter, &items, &event) {
                events.push(event);
            }
        }
        Ok(events)
    }
}

/// Starts the delivery lane over `store`, once `settings` are read, when `outbound` names the roots
/// its posts verify and `kek` opens the sealed history; `None`, logged,
/// otherwise, and no subscription is taken.
#[must_use]
pub fn start(
    (store, settings): (&Store, &Arc<SettingsCache>),
    outbound: Option<&rustls::ClientConfig>,
    kek: Option<Arc<Kek>>,
    stop: tokio::sync::watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let (tls, kek) = outbound.zip(kek)?;
    match Deliveries::new(store.clone(), kek, tls) {
        Ok(lane) => Some(tokio::spawn(lane.run(Arc::clone(settings), stop))),
        Err(error) => {
            tracing::error!(error = %error, "the subscription delivery lane does not build; no subscription is taken");
            None
        }
    }
}

/// Whether `filter`'s `event_types` and `item_ids` select `event`, whose
/// item executions `items` names by their plan item id.
fn selects(
    filter: &openehr_proc::draft::proc_2_0::execution::subscription_filter::SubscriptionFilter,
    items: &BTreeMap<String, &str>,
    event: &ExecutionEvent,
) -> bool {
    if let Some(types) = &filter.event_types
        && !types
            .iter()
            .any(|name| name == ferrotask_engine::history::read::class_of(event))
    {
        return false;
    }
    let Some(wanted) = &filter.item_ids else {
        return true;
    };
    item_of(items, event).is_some_and(|item| wanted.iter().any(|id| id == item))
}

/// The plan item id an event is about, if it is about one: the item of the
/// record it changes, or the item an occurrence names.
fn item_of<'a>(items: &BTreeMap<String, &'a str>, event: &'a ExecutionEvent) -> Option<&'a str> {
    if let ExecutionEvent::OccurrenceEvent(occurrence) = event {
        return occurrence.item_id.as_deref();
    }
    let target = ferrotask_engine::history::read::target(event)?;
    items.get(target.value()).copied().or_else(|| {
        ferrotask_engine::history::read::change(event)
            .and_then(|change| change.get("item_id"))
            .and_then(|value| value.as_str())
    })
}

/// The host `error` failed at, and `error` with its causes and without the
/// address: a subscriber's path or query may hold its secret.
fn unreached(error: reqwest::Error) -> (Option<String>, String) {
    let host = error.url().and_then(url::Url::host_str).map(str::to_owned);
    (host, crate::chain(&error.without_url()))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn an_endpoint_out_of_reach_is_named_by_its_host() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("an address");
        drop(listener);
        let error = reqwest::get(format!(
            "http://{address}/hook/PATH-SECRET?token=QUERY-SECRET"
        ))
        .await
        .expect_err("nothing listens");
        let (host, told) = super::unreached(error);
        assert_eq!(host.as_deref(), Some("127.0.0.1"));
        assert!(!told.contains("SECRET"), "{told}");
    }

    use std::sync::Arc;

    use ferrotask_store::seal::Kek;

    use crate::settings::snapshot::{SettingsCache, assert_waits_for_the_first_read};

    use super::Deliveries;

    #[tokio::test]
    async fn the_delivery_lane_runs_no_round_before_the_first_read() {
        let cache = SettingsCache::unread().await;
        let tls = ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap();
        let lane = Deliveries::new(
            cache.store().clone(),
            Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap()),
            &tls,
        )
        .unwrap();
        let (stopping, stop) = tokio::sync::watch::channel(false);
        assert_waits_for_the_first_read(&cache, &stopping, lane.run(Arc::clone(&cache), stop));
    }
}
