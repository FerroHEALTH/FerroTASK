// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The steps a TP corpus case of the store runs: each acts on the case's
//! execution through the store and answers what the step observes.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner reads member by member"
)]

use std::convert::Infallible;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use ferrotask_engine::allocation::{Caller, Match, Operation as Allocating, Rights};
use ferrotask_engine::automation::dispatch::{Call as DispatchCall, DispatchVerdict, system_call};
use ferrotask_engine::automation::load::Operation;
use ferrotask_engine::bulk::Member;
use ferrotask_engine::cdr::{Column, EhrId, Parameter, Query, Rows};
use ferrotask_engine::change::watch::specs;
use ferrotask_engine::dispatch::exchange::{self, Dispatches};
use ferrotask_engine::dispatch::{Channel, CorrelationId, Receipt, Request, Target};
use ferrotask_engine::execution::Act;
use ferrotask_engine::moves::confirmation;
use ferrotask_engine::moves::proposal::{Decided, Decider};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::acknowledge::{self, Acknowledging};
use ferrotask_store::allocation;
use ferrotask_store::change_set;
use ferrotask_store::choice::{self, Deciding};
use ferrotask_store::codes::{self, Coded, Setting};
use ferrotask_store::dispatch::{self, Prepared, Sending};
use ferrotask_store::dispatch_due;
use ferrotask_store::execution::{self, Change, Stored};
use ferrotask_store::executor::task::Transitioning;
use ferrotask_store::executor::{self};
use ferrotask_store::history::{self, EventTarget};
use ferrotask_store::reread::{self, Rereading};
use ferrotask_store::seal::{LookupKey, LookupKeys};
use ferrotask_store::timing;
use ferrotask_store::unit::Unit;
use ferrotask_store::watch;
use ferrotask_testkit::cdr::Call;
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::seed::TEMPLATE;
use ferrotask_testkit::systems::FixtureSystems;
use jiff::ZonedDateTime;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::Generation;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::executor::{EXECUTION, nurse};
use crate::records::EHR;
use crate::timing::recording;

use super::{Case, instant};

/// `set`: the value of `variable`, or its `state`, stored at the step's
/// instant, and the conditions that read it re-evaluated.
pub(super) async fn set(case: &Case, step: &Value) -> Value {
    let variable = step["variable"].as_str().unwrap();
    let now = instant(step);
    let state = step["state"].as_str().unwrap_or("present");
    let mut value = json!({
        "_type": "CONTEXT_VALUE",
        "uid": ferrotask_engine::history::value_uid(&EXECUTION.into(), None, variable),
        "work_plan_execution": {"_type": "HIER_OBJECT_ID", "value": EXECUTION.to_string()},
        "variable": variable,
        "state": state,
        "as_of": {"_type": "Iso8601_date_time", "value": now.timestamp().to_string()}
    });
    if state == "present" {
        value["value"] = step["value"].clone();
    }
    let value: ContextValue = serde_json::from_value(value).unwrap();
    let mut tx = case.store.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            values: vec![&value],
            ..Change::default()
        },
        vec![
            ferrotask_engine::history::value_set(
                ferrotask_engine::history::Header::at(
                    value.as_of.clone(),
                    ferrotask_engine::history::Attribution::system(),
                ),
                &value,
            )
            .unwrap(),
        ],
        recording(&case.key),
    )
    .await
    .unwrap();
    timing::notify::reevaluate(
        &mut Unit::new(&mut tx),
        &FixtureCdr::default(),
        EXECUTION,
        Some(variable),
        &now,
        recording(&case.key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Value::from("accepted")
}

/// `set_priority` of the newest execution of `item` by a nurse: the
/// `openehr` code `code`, which pins it, or `null`, which clears the pin.
pub(super) async fn set_priority(case: &Case, step: &Value) -> Value {
    let (task, expected) = case.task(step["item"].as_str().unwrap(), None).await;
    let code = step["code"].as_str().map(|code| TerminologyCode {
        terminology_id: "openehr".to_owned(),
        terminology_version: None,
        code_string: code.to_owned(),
        uri: None,
    });
    let actor = nurse().actor;
    let now = instant(step);
    let mut tx = case.store.pool().begin().await.unwrap();
    let outcome = codes::set_in(
        &mut tx,
        Setting {
            task,
            expected,
            change: Coded::Priority(code.as_ref()),
            source: EventSource::Performer,
            actor: &actor,
            reason: None,
            now: &now,
        },
        recording(&case.key),
    )
    .await;
    match outcome {
        Ok(_) => {
            tx.commit().await.unwrap();
            Value::from("accepted")
        }
        Err(error) => failure(&error),
    }
}

/// `authorise_priority`: a grant on the work plan definition that covers
/// the priority of the items `tasks`, with the `[automation]
/// unattended_clinical` switch on (the governance profile, "Grants on
/// plans").
pub(super) async fn authorise_priority(case: &Case, step: &Value) -> Value {
    let tasks: Vec<String> = step["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task.as_str().unwrap().to_owned())
        .collect();
    let tasks = tasks
        .iter()
        .map(|task| format!("'{task}'"))
        .collect::<Vec<_>>()
        .join(", ");
    crate::support::run(
        &case.owner,
        format!(
            "INSERT INTO automation_grant (artefact_hash, state, actions, tasks, approver, reason, \
             risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, \
             journal_entry, template_hashes) \
             SELECT artefact_hash, 'enabled', ARRAY['priority'], ARRAY[{tasks}], 'grantor', 'ok', \
             'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', \
             decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[] \
             FROM work_plan_execution WHERE execution_id = '{EXECUTION}'"
        ),
    )
    .await
    .unwrap();
    crate::support::approve_setting(&case.owner, "automation", r#"{"unattended_clinical":true}"#)
        .await;
    Value::from("accepted")
}

/// `confirm_move` or `reject_move` of the newest proposal of `kind`.
pub(super) async fn decide(case: &Case, step: &Value, confirm: bool) -> Value {
    let kind = step["kind"].as_str().unwrap();
    let Some((proposal, _)) = case
        .proposals()
        .await
        .into_iter()
        .rev()
        .find(|(_, of)| of == kind)
    else {
        return Value::from(format!("no proposal of kind {kind}"));
    };
    let decider = match step["decider"].as_str() {
        Some("unentitled") => Decider::Unentitled,
        _ => Decider::Performer,
    };
    let actor = nurse().actor;
    let now = instant(step);
    let deciding = Deciding {
        proposal: &proposal,
        decider,
        actor: &actor,
        reason: None,
        now: &now,
    };
    let cdr = FixtureCdr::default();
    if confirm && kind == "dispatch" {
        return confirm_dispatch(case, deciding).await;
    }
    let outcome = if confirm {
        choice::confirm(case.store.pool(), &cdr, deciding, recording(&case.key)).await
    } else {
        choice::reject(case.store.pool(), &cdr, deciding, recording(&case.key)).await
    };
    match outcome {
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

/// `dispatch`: the dispatch lane's decision for the newest execution of
/// `item`, its operation approved as `logistics` and declared as the
/// step's `current` class or `logistics`: the call sent, proposed, or
/// refused with the refusal's code as the outcome.
pub(super) async fn dispatch(case: &Case, step: &Value) -> Value {
    let (task, _) = case.task(step["item"].as_str().unwrap(), None).await;
    let now = instant(step);
    let pool = case.store.pool();
    let prepared = dispatch::prepare(pool, task, Some(&case.key))
        .await
        .unwrap();
    let Target::SystemRequest { call, confirmation } = prepared.dispatchable.target() else {
        return Value::from("no system request");
    };
    let inputs = match dispatch::call_inputs(pool, &prepared, Some(&case.key)).await {
        Ok(inputs) => inputs,
        Err(error) => return failure(&error),
    };
    let operation = |class| Operation {
        class,
        signature: String::new(),
    };
    let current = step["current"]
        .as_str()
        .map_or(ActionClass::Logistics, |class| {
            ActionClass::try_from(class).unwrap()
        });
    let verdict = system_call(&DispatchCall {
        service: ferrotask_engine::system_call::service(call),
        approved: Some(&operation(ActionClass::Logistics)),
        current: Some(&operation(current)),
        effect: confirmation::effect(confirmation, inputs.origin).unwrap(),
    });
    match verdict {
        DispatchVerdict::Send => {
            send(case, &prepared, inputs.arguments.parameters, None, &now).await
        }
        DispatchVerdict::Propose => {
            dispatch_due::propose(pool, &prepared, &inputs, &now, recording(&case.key))
                .await
                .unwrap();
            Value::from("proposed")
        }
        DispatchVerdict::Refuse(refusal) => {
            dispatch_due::refuse(pool, &prepared, refusal.coded(), &now, recording(&case.key))
                .await
                .unwrap();
            Value::from(refusal.code())
        }
    }
}

/// `confirm_move` of a `dispatch` proposal: its arguments sent as the
/// nurse's act and recorded with the decision.
async fn confirm_dispatch(case: &Case, deciding: Deciding<'_>) -> Value {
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
async fn send(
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

/// `acknowledge_hold` of the newest hold on `item` by a nurse who holds the
/// right to reassign it (`as` `reassigner`) or not.
pub(super) async fn acknowledge(case: &Case, step: &Value) -> Value {
    let item = step["item"].as_str().unwrap();
    let names = case.names().await;
    let wanted = format!("{item}#");
    let task = names
        .iter()
        .filter(|(_, name)| name.starts_with(&wanted))
        .max_by_key(|(_, name)| (*name).clone())
        .map(|(uid, _)| uid.clone())
        .unwrap();
    let hold: Option<String> = sqlx::query_scalar(
        "SELECT hold_id FROM hold WHERE execution_id = $1 AND task_execution = $2 \
         ORDER BY record -> 'opened_time' ->> 'value' DESC, hold_id LIMIT 1",
    )
    .bind(EXECUTION)
    .bind(&task)
    .fetch_optional(case.store.pool())
    .await
    .unwrap();
    let Some(hold) = hold else {
        return Value::from(format!("no hold on {item}"));
    };
    let actor = nurse().actor;
    let now = instant(step);
    let acknowledged = acknowledge::acknowledge(
        case.store.pool(),
        &FixtureCdr::default(),
        Acknowledging {
            hold: &hold,
            actor: &actor,
            may_reassign: step["as"] == "reassigner",
            now: &now,
            comment: None,
        },
        recording(&case.key),
    )
    .await;
    match acknowledged {
        Ok(_) => Value::from("accepted"),
        Err(error) => failure(&error),
    }
}

/// A person named `name`.
pub(super) fn person(name: &str) -> PartyProxy {
    PartyProxy::PartyIdentified(
        PartyIdentifiedData {
            external_ref: None,
            name: Some(name.to_owned()),
            identifiers: None,
        }
        .into(),
    )
}

/// `claim`, `release`, `assign` or `reassign` of the newest execution of
/// `item` by the person `by` with the step's `rights`; an assignment names
/// its `party` and the `owner_roles` it states, which are matched against
/// the task's `PERFORMER_SPEC` (rule W6).
pub(super) async fn allocate(case: &Case, step: &Value) -> Value {
    let item = step["item"].as_str().unwrap();
    let (task, expected) = case.task(item, None).await;
    let caller = Caller::Person {
        party: person(step["by"].as_str().unwrap_or("nurse-a")),
        rights: Rights {
            assign: step["rights"]["assign"] == true,
            reassign: step["rights"]["reassign"] == true,
        },
    };
    let party = step["party"].as_str().map(person);
    let stated: Vec<DvCodedText> = step["owner_roles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|role| serde_json::from_value(role.clone()).unwrap())
        .collect();
    let kind = step["operation"].as_str().unwrap().to_owned();
    if !matches!(
        (kind.as_str(), &party),
        ("claim" | "release", _) | ("assign" | "reassign", Some(_))
    ) {
        return Value::from(format!("no allocation {kind}"));
    }
    let now = instant(step);
    let allocated = allocation::apply(
        case.store.pool(),
        task,
        expected,
        recording(&case.key),
        allocation::Request {
            caller: &caller,
            now: &now,
            lapse_after: None,
        },
        // NOTE: PROC 2.0.0 draft, rule W6: the new owner is matched by the roles the caller states.
        |_, spec| match (kind.as_str(), party) {
            ("assign", Some(party)) => Allocating::Assign {
                party,
                matches: ferrotask_engine::allocation::matches(spec, &stated),
                roles: stated,
            },
            ("reassign", Some(party)) => Allocating::Reassign {
                party,
                matches: ferrotask_engine::allocation::matches(spec, &stated),
                roles: stated,
            },
            ("claim", _) => Allocating::Claim(Match::Matches),
            _ => Allocating::Release,
        },
    )
    .await;
    match allocated {
        Ok(_) => Value::from("accepted"),
        Err(error) => failure(&error),
    }
}

/// The change sets the runner has applied, which numbers each one's uid.
static CHANGE_SETS: AtomicU64 = AtomicU64::new(1);

/// `bulk_transition` by a nurse of the newest executions of `items` by
/// `verb`, each at the row version read just before, as one change set
/// (`change_set::apply`, all or none).
pub(super) async fn bulk_transition(case: &Case, step: &Value) -> Value {
    let mut members = Vec::new();
    for item in step["items"].as_array().unwrap() {
        let (task, preceding_version) = case.task(item.as_str().unwrap(), None).await;
        members.push(Member {
            task,
            preceding_version,
        });
    }
    let verb = serde_json::from_value(step["verb"].clone()).unwrap();
    let change = change_set::Change::Transition {
        verb: &verb,
        rights: ferrotask_engine::perform::Rights::default(),
        reason: None,
        comment: None,
    };
    let applying: Vec<change_set::Applying<'_>> = members
        .iter()
        .map(|member| change_set::Applying {
            target: Some(*member),
            change,
            subject: Some(&case.key),
            record: "{}",
        })
        .collect();
    let caller = nurse();
    let allocator = Caller::Person {
        party: caller.actor.clone(),
        rights: Rights::default(),
    };
    let now = instant(step);
    let at = Iso8601DateTime {
        value: now.timestamp().to_string(),
    };
    let applied = change_set::apply(
        case.store.pool(),
        &FixtureCdr::default(),
        change_set::Header {
            uid: Uuid::from_u128(
                0x0c5e_0000_0000_4000_8000_0000_0000_0000
                    | u128::from(CHANGE_SETS.fetch_add(1, Ordering::Relaxed)),
            ),
            actor: &caller.actor,
            caller: &caller,
            allocator: &allocator,
            at: &at,
            now: &now,
            data_category: "default",
            service: Some(crate::support::SERVICE),
        },
        &applying,
    )
    .await;
    match applied {
        Ok(_) => Value::from("accepted"),
        Err(error) => failure(&error),
    }
}

/// A refused operation's error with its causes, as the case format writes
/// it.
pub(super) fn failure(error: &dyn std::error::Error) -> Value {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&next.to_string());
        cause = next.source();
    }
    json!({ "error": text })
}

/// `perform`: a nurse's `transition` of the newest execution of `item`, or
/// of execution `number`, with the right to correct records when the step
/// says `correct_records`.
pub(super) async fn perform(case: &Case, step: &Value) -> Value {
    let item = step["item"].as_str().unwrap();
    let (task, expected) = case.task(item, step["number"].as_i64()).await;
    let verb = serde_json::from_value(step["verb"].clone()).unwrap();
    let caller = nurse();
    let at = Iso8601DateTime {
        value: instant(step).timestamp().to_string(),
    };
    let moved = executor::task::transition(
        case.store.pool(),
        &FixtureCdr::default(),
        Transitioning {
            task,
            expected,
            verb: &verb,
            definition: &case.plan,
            task_definitions: &[],
            entries: Vec::new(),
            rights: ferrotask_engine::perform::Rights {
                reassign: false,
                correct_records: step["correct_records"] == true,
            },
            comment: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(&case.key),
    )
    .await;
    match moved {
        Ok(_) => Value::from("accepted"),
        Err(error) => failure(&error),
    }
}

/// `append`: `count` events of the variable `variable`'s change appended in
/// one transaction, each at the sequence number the history gives it.
pub(super) async fn append(case: &Case, step: &Value) -> Value {
    let variable = step["variable"].as_str().unwrap();
    let mut tx = case.store.pool().begin().await.unwrap();
    for _ in 0..step["count"].as_u64().unwrap() {
        history::append_event(
            &mut tx,
            EventTarget {
                instance_id: EXECUTION,
                data_category: "default",
                subject: Some(&case.key),
            },
            |sequence| crate::events::context(sequence, variable),
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    Value::from("accepted")
}

/// `change_segment`: the schema owner moves the last sequence number of the
/// segment at `index`, which a closed segment refuses.
pub(super) async fn change_segment(case: &Case, step: &Value) -> Value {
    let segments = history::segments(case.owner.pool(), EXECUTION)
        .await
        .unwrap();
    let index = usize::try_from(step["index"].as_u64().unwrap()).unwrap();
    let changed = sqlx::query(
        "UPDATE history_segment SET last_seq = last_seq - 1 WHERE segment_id = $1::uuid",
    )
    .bind(segments[index].uid.value())
    .execute(case.owner.pool())
    .await;
    Value::from(if changed.is_ok() {
        "accepted"
    } else {
        "refused"
    })
}

/// The lookup keys the subject's EHR is indexed under.
pub(super) fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// `change`: a commit of the subject's EHR that changed `archetypes` of
/// `template`, as the change lane's sink takes it: the live watches it
/// matches, each noted for a re-read once per `contribution`.
pub(super) async fn change(
    case: &Case,
    step: &Value,
    got: &mut serde_json::Map<String, Value>,
) -> Value {
    let archetypes: Vec<String> = step["archetypes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|archetype| archetype.as_str().unwrap().to_owned())
        .collect();
    let indexes = lookup().indexes(EHR);
    let mut tx = case.store.pool().begin().await.unwrap();
    let watched = watch::matching(&mut tx, &indexes, &archetypes, step["template"].as_str())
        .await
        .unwrap();
    for one in &watched {
        watch::note(&mut tx, one, step["contribution"].as_str().unwrap(), None)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    got.insert("matched".to_owned(), Value::from(watched.len()));
    Value::from("accepted")
}

/// `reread`: every watched variable due at the step's instant read again
/// through its populating call ([`reread::reread`]), the step's `rows`
/// answering each query by name; reports the queries the reads ran.
pub(super) async fn reread_due(
    case: &Case,
    step: &Value,
    got: &mut serde_json::Map<String, Value>,
) -> Value {
    let now = instant(step);
    let ehr = EhrId::new(EHR);
    let mut cdr = FixtureCdr::default();
    for (name, value) in step["rows"].as_object().into_iter().flatten() {
        cdr = cdr.with_rows(
            &Query::new(name, "1.0.0"),
            Some(&ehr),
            Rows {
                columns: vec![Column {
                    name: "value".to_owned(),
                    path: None,
                }],
                rows: vec![vec![RawValue::from_string(value.to_string()).unwrap()]],
            },
        );
    }
    let templates = Templates::new([openehr_its::opt14::from_xml(TEMPLATE).unwrap()]).unwrap();
    let context = case.plan.context.as_deref().unwrap_or_default();
    let due = {
        let mut conn = case.store.pool().acquire().await.unwrap();
        watch::due(&mut conn, EXECUTION, now.timestamp())
            .await
            .unwrap()
    };
    for entry in &due {
        let (at, variable) = context
            .iter()
            .enumerate()
            .find_map(|(at, variable)| match variable {
                ContextVariable::ExternalVariable(variable) if variable.name == entry.variable => {
                    Some((at, &**variable))
                }
                _ => None,
            })
            .unwrap();
        let spec = specs(
            &context[at..=at],
            Generation::V1_2,
            &templates,
            &format!("/context/{at}"),
        )
        .unwrap()
        .remove(0);
        let definition = crate::records::definition(&case.store).await;
        reread::reread(
            case.store.pool(),
            &cdr,
            &FixtureSystems::default(),
            &Rereading {
                execution_id: EXECUTION,
                due: entry,
                variable,
                spec: &spec,
                artefact_hash: &definition,
                now: &now,
            },
            recording(&case.key),
        )
        .await
        .unwrap();
    }
    let mut reads: Vec<Value> = cdr
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Query(request) => {
                let name = Value::from(request.query.name().to_owned());
                let inputs: serde_json::Map<String, Value> = request
                    .parameters
                    .iter()
                    .filter(|(parameter, _)| parameter.as_str() != "ehr_id")
                    .map(|(parameter, value)| (parameter.clone(), written(value)))
                    .collect();
                Some(if inputs.is_empty() {
                    name
                } else {
                    json!([name, inputs])
                })
            }
            _ => None,
        })
        .collect();
    reads.sort_by_key(ToString::to_string);
    got.insert("reads".to_owned(), Value::Array(reads));
    Value::from("accepted")
}

/// An AQL parameter as a case writes it.
fn written(parameter: &Parameter) -> Value {
    match parameter {
        Parameter::Text(text) => Value::from(text.clone()),
        Parameter::Integer(number) => Value::from(*number),
        Parameter::Real(number) => Value::from(*number),
        Parameter::Boolean(flag) => Value::from(*flag),
    }
}
