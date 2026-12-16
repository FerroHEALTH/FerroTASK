// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sends a dispatch step makes: the recording channel, the confirmation
//! a held dispatch needs, and the send itself.

use super::Case;
use super::failure;
use crate::executor::nurse;
use crate::timing::recording;
use ferrotask_engine::dispatch::exchange::{self, Dispatches};
use ferrotask_engine::dispatch::{Channel, CorrelationId, Receipt, Request};
use ferrotask_engine::moves::proposal::Decided;
use ferrotask_store::choice::Deciding;
use ferrotask_store::dispatch::{self, Prepared, Sending};
use ferrotask_store::dispatch_due;
use ferrotask_store::execution::{self, Stored};
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::Mutex;
use uuid::Uuid;

/// `confirm_move` of a `dispatch` proposal: its arguments sent as the
/// nurse's act and recorded with the decision.
pub(super) async fn confirm_dispatch(case: &Case, deciding: Deciding<'_>) -> Value {
    let now = deciding.now.clone();
    let pool = case.store.pool();
    let (stored, decided) =
        match dispatch_due::confirming(pool, deciding, recording(&case.key)).await {
            Ok(confirming) => confirming,
            Err(error) => return failure(&error),
        };
    let task = execution::uuid(&stored.record.target).unwrap();
    let prepared = dispatch::prepare(pool, task, Some(&case.key))
        .await
        .unwrap();
    let arguments = stored.record.arguments.clone().unwrap_or_default();
    send(case, &prepared, arguments, Some((&stored, &decided)), &now).await
}

/// Sends `prepared`'s dispatch with `arguments` through the case's
/// recorder, as the nurse confirming `confirms` or as the engine, and
/// records it.
pub(super) async fn send(
    case: &Case,
    prepared: &Prepared,
    arguments: Vec<ParameterValue>,
    confirms: Option<(&Stored<Proposal>, &Decided)>,
    now: &ZonedDateTime,
) -> Value {
    let number = u128::try_from(case.sent.lock().unwrap().len()).unwrap();
    let correlation_id = Uuid::from_u128(0x6f1c_2d3e_0000_4000_8000_0000_0000_0d00 + number);
    let request = Request {
        correlation_id: CorrelationId::new(correlation_id.to_string()),
        task_execution: prepared.task.uid.clone(),
        target: prepared.dispatchable.target().clone(),
        arguments,
        proposal: confirms.map(|(stored, _)| stored.record.uid.clone()),
    };
    let by = confirms.map(|_| nurse());
    let made = exchange::send(
        &Recorder(&case.sent),
        &mut Dispatches::default(),
        &prepared.dispatchable,
        &prepared.task.state,
        (&request, by.as_ref()),
    )
    .await
    .unwrap();
    let sent = dispatch::sent(
        case.store.pool(),
        &FixtureCdr::default(),
        &Sending {
            prepared,
            correlation_id,
            dispatched: &made,
            confirms,
            now,
        },
        recording(&case.key),
    )
    .await;
    match sent {
        Ok(_) => Value::from("accepted"),
        Err(error) => failure(&error),
    }
}

/// A dispatch channel that keeps each request's arguments, by name, in
/// the case's `sent`.
struct Recorder<'a>(&'a Mutex<Vec<Value>>);

impl Channel for Recorder<'_> {
    type Error = Infallible;

    fn send(&self, request: &Request) -> impl Future<Output = Result<Receipt, Infallible>> + Send {
        let arguments = request
            .arguments
            .iter()
            .map(|input| (input.name.clone(), input.value.clone()))
            .collect();
        self.0.lock().unwrap().push(Value::Object(arguments));
        std::future::ready(Ok(Receipt::default()))
    }

    fn cancel(
        &self,
        _correlation_id: &CorrelationId,
    ) -> impl Future<Output = Result<(), Infallible>> + Send {
        std::future::ready(Ok(()))
    }
}
