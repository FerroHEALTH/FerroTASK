// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The steps of a server case. `query_worklist` asks the worklist with
//! the step's `query` string, by `POST` of its `filter` when it has one,
//! and with `continue` passes the continuation the last page named;
//! `query_population` asks `GET /work_plan_execution` with its `query`;
//! `set_status` moves the execution its label names `to` a status;
//! `dispatch` runs the dispatch lane once; `callback` answers, as the
//! laboratory, the dispatch of the execution its label names `to`, or an
//! `unknown` correlation id; `subscribe` makes a subscription to the case's
//! `https` peer with the step's `filter`; and `deliver` runs the delivery
//! lane until nothing is due. A step's outcome holds only what its
//! `expect` names: the HTTP `status`, the worklist `entries` (each
//! `label:item`), its `offset`, its `total` header, whether it `continues`
//! by naming a continuation, the population
//! `counts` with the one definition left out, the number `dispatched`,
//! whether their correlation ids are `distinct` and the ones the peer was
//! `sent`, each execution's dispatch state (`dispatches`), a callback's
//! `outcome`, and of the deliveries the events of the history after the
//! subscription that none carried (`undelivered`), whether each
//! execution's events arrived `in_order` once repeats are dropped, and
//! whether each carried its `sequence`.

#![expect(
    clippy::disallowed_types,
    reason = "a case and the bodies the peer receives are JSON on the wire"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferrotask_server::api::BASE;
use ferrotask_server::callback::{Callbacks, Identity};
use ferrotask_server::dispatch::Dispatcher;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::subscription::Deliveries;
use ferrotask_store::subject::Keyring;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use super::Run;
use crate::api_e2e::answer;
use crate::callback_e2e::{LAB, body, lab_channel, notification};
use crate::executing::kek;
use crate::reference_cdr_e2e::adapter_at;

impl Run {
    fn url(&self, path: &str) -> String {
        format!("{}{BASE}{path}", self.base)
    }

    /// The uid of the execution `label` names.
    fn uid(&self, label: &str) -> &str {
        self.labels
            .iter()
            .find_map(|(uid, named)| (named == label).then_some(uid.as_str()))
            .unwrap()
    }

    pub(super) async fn query_worklist(
        &self,
        step: &Value,
        got: &mut serde_json::Map<String, Value>,
    ) {
        let mut query = step["query"].as_str().unwrap_or_default().to_owned();
        if step["continue"] == true {
            let token = self.continuation.lock().unwrap().clone().unwrap();
            query.push_str("&continuation=");
            query.push_str(&token);
        }
        let url = self.url(&format!("/worklist?{query}"));
        let request = match step.get("filter") {
            Some(filter) => self.client.post(url).json(filter),
            None => self.client.get(url),
        };
        let response = request.send().await.unwrap();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map_or(Value::Null, |value| Value::from(value.to_str().unwrap()))
        };
        let (total, next) = (
            header("openehr-total-count"),
            header("openehr-continuation"),
        );
        *self.continuation.lock().unwrap() = next.as_str().map(str::to_owned);
        let (status, body) = answer(response).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
        let entries = body["entries"].as_array().cloned().unwrap_or_default();
        let named = entries
            .iter()
            .map(|entry| {
                let execution = entry["work_plan_execution"]["value"].as_str().unwrap();
                let label = self.labels.get(execution).map_or(execution, String::as_str);
                Value::from(format!("{label}:{}", entry["item_id"].as_str().unwrap()))
            })
            .collect();
        got.insert("entries".to_owned(), Value::Array(named));
        got.insert("total".to_owned(), total);
        got.insert("offset".to_owned(), body["offset"].clone());
        got.insert("continues".to_owned(), Value::from(!next.is_null()));
    }

    pub(super) async fn query_population(
        &self,
        step: &Value,
        got: &mut serde_json::Map<String, Value>,
    ) {
        let query = step["query"].as_str().unwrap_or_default();
        let url = self.url(&format!("/work_plan_execution?{query}"));
        let (status, body) = answer(self.client.get(url).send().await.unwrap()).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
        let counts = body
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut row| {
                let row = row.as_object_mut().unwrap();
                row.remove("_type");
                row.remove("definition");
                row.retain(|_, value| !value.is_null());
                Value::Object(row.clone())
            })
            .collect();
        got.insert("counts".to_owned(), Value::Array(counts));
    }

    pub(super) async fn set_status(&self, step: &Value, got: &mut serde_json::Map<String, Value>) {
        let path = format!(
            "/work_plan_execution/{}",
            self.uid(step["execution"].as_str().unwrap())
        );
        let read = self.client.get(self.url(&path)).send().await.unwrap();
        assert_eq!(StatusCode::OK, read.status(), "the execution reads");
        let tag = read.headers()["etag"].to_str().unwrap().to_owned();
        let response = self
            .client
            .post(self.url(&format!("{path}/status")))
            .header("If-Match", tag)
            .json(&json!({"to_status": step["to"]}))
            .send()
            .await
            .unwrap();
        let (status, _) = answer(response).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
    }

    /// The keyring that opens every patient's key, and the service
    /// identity's port to the CDR.
    fn service(&self) -> (Keyring, Identity<ferrotask_cdr::adapter::ItsRestCdr>) {
        (
            Keyring::opening(self.stores.application.pool().clone(), Arc::new(kek())),
            Identity {
                client_id: "ferrotask".to_owned(),
                cdr: adapter_at(&self.cdr.uri()),
            },
        )
    }

    /// The state of each execution's dispatch, by label.
    async fn dispatches(&self) -> BTreeMap<String, (Uuid, String)> {
        let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT correlation_id, execution_id, dispatch_state FROM dispatch ORDER BY correlation_id",
        )
        .fetch_all(self.stores.owner.pool())
        .await
        .unwrap();
        rows.into_iter()
            .map(|(correlation, execution, state)| {
                (
                    self.labels[&execution.to_string()].clone(),
                    (correlation, state),
                )
            })
            .collect()
    }

    fn states(dispatches: &BTreeMap<String, (Uuid, String)>) -> Value {
        dispatches
            .iter()
            .map(|(label, (_, state))| (label.clone(), Value::from(state.as_str())))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    pub(super) async fn dispatch(&self, got: &mut serde_json::Map<String, Value>) {
        let (channel, cache, _key) = lab_channel(&self.stores, &self.peer).await;
        cache.refresh().await;
        let (keyring, identity) = self.service();
        let lane = Dispatcher::new(
            self.stores.application.clone(),
            channel,
            Some(keyring),
            identity,
        );
        let dispatched = lane.round().await.unwrap();
        let made = self.dispatches().await;
        let ids: BTreeSet<Uuid> = made.values().map(|(id, _)| *id).collect();
        let sent: BTreeSet<Uuid> = self
            .peer
            .posted()
            .into_iter()
            .filter(|post| post.path == "/orders/order")
            .map(|post| {
                post.body["correlation_id"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap()
            })
            .collect();
        got.insert("dispatched".to_owned(), Value::from(dispatched));
        got.insert("distinct".to_owned(), Value::from(ids.len() == made.len()));
        got.insert("sent".to_owned(), Value::from(sent == ids));
        got.insert("dispatches".to_owned(), Self::states(&made));
    }

    pub(super) async fn callback(&self, step: &Value, got: &mut serde_json::Map<String, Value>) {
        let to = step["to"].as_str().unwrap();
        let correlation = match self.dispatches().await.get(to) {
            Some((id, _)) => *id,
            None => Uuid::now_v7(),
        };
        let cache = SettingsCache::new(self.stores.application.clone());
        cache.refresh().await;
        let (keyring, identity) = self.service();
        let callbacks = Callbacks::new(
            self.stores.application.clone(),
            cache,
            Some(keyring),
            Some(identity),
        );
        let notification = notification(&correlation.to_string(), CallbackOutcome::Completed);
        let outcome = match callbacks.accept(Some(LAB), &body(notification)).await {
            Ok(_) => "accepted".to_owned(),
            Err(refusal) => format!("{refusal:?}")
                .split(['(', ' ', '{'])
                .next()
                .unwrap_or_default()
                .to_owned(),
        };
        got.insert("outcome".to_owned(), Value::from(outcome));
        got.insert(
            "dispatches".to_owned(),
            Self::states(&self.dispatches().await),
        );
    }

    pub(super) async fn subscribe(&self, step: &Value, got: &mut serde_json::Map<String, Value>) {
        let mut reached = BTreeMap::new();
        for uid in self.labels.keys() {
            let execution: Uuid = uid.parse().unwrap();
            let seq: i64 = sqlx::query_scalar(
                "SELECT coalesce(max(seq), 0) FROM history WHERE instance_id = $1",
            )
            .bind(execution)
            .fetch_one(self.stores.owner.pool())
            .await
            .unwrap();
            reached.insert(execution, seq);
        }
        *self.subscribed.lock().unwrap() = reached;
        let response = self
            .client
            .post(self.url("/subscription"))
            .header("Prefer", "return=representation")
            .json(&json!({
                "_type": "SUBSCRIPTION",
                "filter": step["filter"],
                "endpoint": format!("{}/events", self.peer.base)
            }))
            .send()
            .await
            .unwrap();
        let (status, _) = answer(response).await;
        got.insert("status".to_owned(), Value::from(status.as_u16()));
    }

    pub(super) async fn deliver(&self, got: &mut serde_json::Map<String, Value>) {
        let lane = Deliveries::new(
            self.stores.application.clone(),
            Arc::new(kek()),
            &self.peer.tls,
        )
        .unwrap();
        for _ in 0..10 {
            sqlx::query("UPDATE event_delivery SET next_attempt_at = clock_timestamp()")
                .execute(self.stores.owner.pool())
                .await
                .unwrap();
            lane.round().await.unwrap();
        }
        let mut delivered: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        let mut with_sequence = true;
        for post in self
            .peer
            .posted()
            .into_iter()
            .filter(|post| post.path == "/events")
        {
            let execution = post.body["execution"]["value"].as_str().unwrap().to_owned();
            for event in post.body["events"].as_array().unwrap() {
                match event["sequence"].as_i64() {
                    Some(sequence) => delivered
                        .entry(execution.clone())
                        .or_default()
                        .push(sequence),
                    None => with_sequence = false,
                }
            }
        }
        let mut in_order = true;
        let mut seen: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        for (execution, sequences) in &delivered {
            let kept = seen.entry(execution.clone()).or_default();
            for sequence in sequences {
                if kept.contains(sequence) {
                    continue;
                }
                in_order &= kept.last().is_none_or(|last| last < sequence);
                kept.insert(*sequence);
            }
        }
        let subscribed = self.subscribed.lock().unwrap().clone();
        let mut undelivered = Vec::new();
        for (execution, after) in subscribed {
            let sequences: Vec<i64> = sqlx::query_scalar(
                "SELECT seq FROM history WHERE instance_id = $1 AND seq > $2 ORDER BY seq",
            )
            .bind(execution)
            .bind(after)
            .fetch_all(self.stores.owner.pool())
            .await
            .unwrap();
            let label = &self.labels[&execution.to_string()];
            let kept = seen.get(&execution.to_string());
            undelivered.extend(
                sequences
                    .into_iter()
                    .filter(|sequence| kept.is_none_or(|kept| !kept.contains(sequence)))
                    .map(|sequence| Value::from(format!("{label}#{sequence}"))),
            );
        }
        let events = seen.values().map(BTreeSet::len).sum::<usize>();
        got.insert("events".to_owned(), Value::from(events));
        got.insert("undelivered".to_owned(), Value::Array(undelivered));
        got.insert("in_order".to_owned(), Value::from(in_order));
        got.insert("with_sequence".to_owned(), Value::from(with_sequence));
    }
}
