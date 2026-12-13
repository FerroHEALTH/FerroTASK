// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cases of FerroTASK's PROC 2.0.0 conformance corpus
//! (`conformance/tp-cases/`) whose `runner` is `store`: the rules whose
//! subject is what the store keeps, run against PostgreSQL through the
//! store's own operations and held to the corpus's pass list. Each case
//! skips without `FERROTASK_E2E=1`; `ferrotask-tp`'s `conformance` test
//! runs the others and counts these rules as covered.
//!
//! A case is our own format, no specification governs it: a rule, a title,
//! the definition `document` it creates and activates as the testkit's
//! subject at 12:00, the `parameters` it supplies, and steps, each with the
//! outcome it `expect`s. `set` stores a variable's value, or its `state`
//! `absent` or `unknown`, and lets the store re-evaluate what reads it;
//! `confirm_move` and `reject_move` decide the newest proposal of a `kind`
//! as a performer or an `unentitled` party; `perform` is a nurse's verb on
//! the newest execution of an item; `acknowledge_hold` answers its hold;
//! `allocate` and `bulk_transition` are the worklist operations;
//! `change` is a commit of the subject's EHR as the change lane's sink
//! takes it (the watches it `matched`, each noted for a re-read), and
//! `reread` reads every due variable again through its populating call,
//! answered by the step's `rows`, reporting the queries it ran (`reads`);
//! `append` appends a run of context events and `change_segment` asks the
//! schema owner to change a history segment; `read_history` reads the
//! execution's events as `read_history` returns them, and `observe` reads
//! the records. A step's outcome holds only what its
//! `expect` names: the `outcome` of the operation, the `tasks`, `groups`,
//! `proposals`, `holds`, task `owners` and committed `entries`, and of
//! `read_history` the `segments` (first and last sequence and the index of
//! the segment each names before it), whether the sequence numbers run from 1 with no gap
//! (`contiguous`), every event's class invariant the history model refuses
//! (`refused`), the step's `values` found in any event (`clinical`), and the
//! `events` its `select` names, each id written as the record it names and,
//! when it asks for them `distinct`, each projection once in sorted order.

#![expect(
    clippy::disallowed_types,
    reason = "a case is canonical JSON that the runner reads member by member"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ferrotask_engine::allocation::{Caller, Match, Operation, Rights};
use ferrotask_engine::bulk::Member;
use ferrotask_engine::cdr::{Column, EhrId, Query, Rows};
use ferrotask_engine::change::watch::specs;
use ferrotask_engine::execution::Act;
use ferrotask_engine::history::Pending;
use ferrotask_engine::moves::proposal::Decider;
use ferrotask_engine::phase::Supplied;
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::acknowledge::{self, Acknowledging};
use ferrotask_store::allocation;
use ferrotask_store::change_set;
use ferrotask_store::choice::{self, Deciding};
use ferrotask_store::codes::{self, Coded, Setting};
use ferrotask_store::execution::{self, Change};
use ferrotask_store::executor::{self, Transitioning};
use ferrotask_store::history::{self, EventTarget};
use ferrotask_store::reread::{self, Rereading};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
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
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::Generation;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::executor::{EXECUTION, activate, create_with, nurse};
use crate::records::EHR;
use crate::support::{admitted, login_as, migrated};
use crate::timing::recording;

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/tp-cases")
}

/// Every store case under `dir`, by its path relative to the corpus.
fn store_cases(dir: &Path, out: &mut BTreeMap<String, Value>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            store_cases(&path, out);
        } else if path.to_string_lossy().ends_with(".case.json") {
            let case: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            if case["runner"] == "store" {
                let relative = path.strip_prefix(corpus()).unwrap();
                out.insert(relative.to_string_lossy().into_owned(), case);
            }
        }
    }
}

/// The instant a step takes effect: its `at`, or 12:00.
fn instant(step: &Value) -> ZonedDateTime {
    let at = step["at"].as_str().unwrap_or("2027-01-04T12:00:00Z");
    at.parse::<jiff::Timestamp>().unwrap().in_tz("UTC").unwrap()
}

/// One case's store, the subject's key and its definition.
struct Case {
    owner: Store,
    store: Store,
    key: SubjectKey,
    plan: WorkPlan,
}

impl Case {
    /// The record each uid of the execution names: a task execution as
    /// `item#number`, a group execution as its item, a proposal as
    /// `proposal:kind`.
    async fn names(&self) -> BTreeMap<String, String> {
        let mut names = BTreeMap::new();
        let mut conn = self.store.pool().acquire().await.unwrap();
        for stored in execution::items(&mut conn, EXECUTION, Some(&self.key))
            .await
            .unwrap()
        {
            match stored.record {
                ItemExecution::TaskExecution(task) => names.insert(
                    task.uid.value().to_owned(),
                    format!("{}#{}", task.item_id, task.execution_number),
                ),
                ItemExecution::GroupExecution(group) => {
                    names.insert(group.uid.value().to_owned(), group.item_id)
                }
            };
        }
        drop(conn);
        for (uid, kind) in self.proposals().await {
            names.insert(uid, format!("proposal:{kind}"));
        }
        names
    }

    /// Each proposal of the execution as `(uid, kind)`, then its state,
    /// oldest first.
    async fn proposals(&self) -> Vec<(String, String)> {
        self.proposal_rows()
            .await
            .into_iter()
            .map(|(uid, kind, _)| (uid, kind))
            .collect()
    }

    async fn proposal_rows(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT proposal_id, record ->> 'kind', proposal_state FROM proposal \
             WHERE execution_id = $1 ORDER BY record -> 'created_time' ->> 'value', proposal_id",
        )
        .bind(EXECUTION)
        .fetch_all(self.store.pool())
        .await
        .unwrap()
    }

    /// The execution's events as `read_history` opens them, with the row
    /// sequence numbers they were stored under.
    async fn history(&self) -> Vec<(i64, ExecutionEvent)> {
        history::rows(self.store.pool(), EXECUTION)
            .await
            .unwrap()
            .into_iter()
            .map(|row| {
                let body = match &row.seal_algorithm {
                    Some(algorithm) => self
                        .key
                        .open(history::BODY_COLUMN, algorithm, &row.body)
                        .unwrap()
                        .to_vec(),
                    None => row.body.clone(),
                };
                let event = history::decode(&row.event_kind, &body).unwrap().unwrap();
                (row.seq, event)
            })
            .collect()
    }

    /// What the step's `expect` asks to see of the records.
    async fn records(&self, expect: &Value, got: &mut serde_json::Map<String, Value>) {
        let mut conn = self.store.pool().acquire().await.unwrap();
        let items = execution::items(&mut conn, EXECUTION, Some(&self.key))
            .await
            .unwrap();
        drop(conn);
        if expect.get("tasks").is_some() {
            let mut tasks: Vec<Value> = items
                .iter()
                .filter_map(|stored| match &stored.record {
                    ItemExecution::TaskExecution(task) => Some(json!([
                        task.item_id,
                        task.execution_number,
                        task.state.as_str()
                    ])),
                    ItemExecution::GroupExecution(_) => None,
                })
                .collect();
            tasks.sort_by_key(ToString::to_string);
            got.insert("tasks".to_owned(), Value::Array(tasks));
        }
        if expect.get("entries").is_some() {
            let mut entries: Vec<Value> = items
                .iter()
                .filter_map(|stored| match &stored.record {
                    ItemExecution::TaskExecution(task) => Some(json!([
                        format!("{}#{}", task.item_id, task.execution_number),
                        task.entries.as_ref().map_or(0, Vec::len)
                    ])),
                    ItemExecution::GroupExecution(_) => None,
                })
                .collect();
            entries.sort_by_key(ToString::to_string);
            got.insert("entries".to_owned(), Value::Array(entries));
        }
        if expect.get("owners").is_some() {
            let mut owners: Vec<Value> = items
                .iter()
                .filter_map(|stored| match &stored.record {
                    ItemExecution::TaskExecution(task) => Some(json!([
                        format!("{}#{}", task.item_id, task.execution_number),
                        serde_json::to_value(&task.owner)
                            .unwrap()
                            .pointer("/name")
                            .cloned()
                    ])),
                    ItemExecution::GroupExecution(_) => None,
                })
                .collect();
            owners.sort_by_key(ToString::to_string);
            got.insert("owners".to_owned(), Value::Array(owners));
        }
        if expect.get("groups").is_some() {
            let mut groups: Vec<Value> = items
                .iter()
                .filter_map(|stored| match &stored.record {
                    ItemExecution::GroupExecution(group) => {
                        Some(json!([group.item_id, group.state.as_str()]))
                    }
                    ItemExecution::TaskExecution(_) => None,
                })
                .collect();
            groups.sort_by_key(ToString::to_string);
            got.insert("groups".to_owned(), Value::Array(groups));
        }
        if expect.get("holds").is_some() {
            let names = self.names().await;
            let rows: Vec<(String, String)> = sqlx::query_as(
                "SELECT task_execution, hold_state FROM hold WHERE execution_id = $1 \
                 ORDER BY record -> 'opened_time' ->> 'value', hold_id",
            )
            .bind(EXECUTION)
            .fetch_all(self.store.pool())
            .await
            .unwrap();
            let holds = rows
                .into_iter()
                .map(|(task, state)| json!([names.get(&task).cloned().unwrap_or(task), state]))
                .collect();
            got.insert("holds".to_owned(), Value::Array(holds));
        }
        if expect.get("priorities").is_some() {
            got.insert("priorities".to_owned(), priorities(&items));
        }
        if expect.get("proposals").is_some() {
            let proposals = self
                .proposal_rows()
                .await
                .into_iter()
                .map(|(_, kind, state)| json!([kind, state]))
                .collect();
            got.insert("proposals".to_owned(), Value::Array(proposals));
        }
    }

    /// The uid of the task execution `item`, number `number` or its newest,
    /// with its row version.
    async fn task(&self, item: &str, number: Option<i64>) -> (uuid::Uuid, i64) {
        let mut conn = self.store.pool().acquire().await.unwrap();
        execution::items(&mut conn, EXECUTION, Some(&self.key))
            .await
            .unwrap()
            .into_iter()
            .filter_map(|stored| match stored.record {
                ItemExecution::TaskExecution(task)
                    if task.item_id == item
                        && number.is_none_or(|n| i64::from(task.execution_number) == n) =>
                {
                    Some((task.execution_number, task.uid, stored.row_version))
                }
                _ => None,
            })
            .max_by_key(|(number, _, _)| *number)
            .map_or_else(
                || panic!("no task execution of {item}"),
                |(_, uid, row_version)| (execution::uuid(&uid).unwrap(), row_version),
            )
    }
}

/// Each task execution of `items` as `[item#number, priority code, pinned]`,
/// sorted.
fn priorities(items: &[execution::Stored<ItemExecution>]) -> Value {
    let mut priorities: Vec<Value> = items
        .iter()
        .filter_map(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) => Some(json!([
                format!("{}#{}", task.item_id, task.execution_number),
                task.priority
                    .as_deref()
                    .map(|code| code.code_string.clone()),
                task.priority_pinned == Some(true)
            ])),
            ItemExecution::GroupExecution(_) => None,
        })
        .collect();
    priorities.sort_by_key(ToString::to_string);
    Value::Array(priorities)
}

/// `set`: the value of `variable`, or its `state`, stored at the step's
/// instant, and the conditions that read it re-evaluated.
async fn set(case: &Case, step: &Value) -> Value {
    let variable = step["variable"].as_str().unwrap();
    let now = instant(step);
    let state = step["state"].as_str().unwrap_or("present");
    let mut value = json!({
        "_type": "CONTEXT_VALUE",
        "uid": {"_type": "HIER_OBJECT_ID", "value": format!("6f1c2d3e-0000-4000-8000-000000000001::{}", variable)},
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
        crate::records::pending([crate::events::context(0, variable)]),
        recording(&case.key),
    )
    .await
    .unwrap();
    timing::reevaluate(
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
async fn set_priority(case: &Case, step: &Value) -> Value {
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
async fn authorise_priority(case: &Case, step: &Value) -> Value {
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
async fn decide(case: &Case, step: &Value, confirm: bool) -> Value {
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

/// `acknowledge_hold` of the newest hold on `item` by a nurse who holds the
/// right to reassign it (`as` `reassigner`) or not.
async fn acknowledge(case: &Case, step: &Value) -> Value {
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
fn person(name: &str) -> PartyProxy {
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
/// its `party`, and every party matches the task's `PERFORMER_SPEC`.
async fn allocate(case: &Case, step: &Value) -> Value {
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
    let operation = match (step["operation"].as_str().unwrap(), party) {
        ("claim", _) => Operation::Claim(Match::Matches),
        ("release", _) => Operation::Release,
        ("assign", Some(party)) => Operation::Assign {
            party,
            matches: Match::Matches,
        },
        ("reassign", Some(party)) => Operation::Reassign {
            party,
            matches: Match::Matches,
        },
        (other, _) => return Value::from(format!("no allocation {other}")),
    };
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
        |_, _| operation,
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
async fn bulk_transition(case: &Case, step: &Value) -> Value {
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
            uid: uuid::Uuid::from_u128(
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
fn failure(error: &dyn std::error::Error) -> Value {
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
async fn perform(case: &Case, step: &Value) -> Value {
    let item = step["item"].as_str().unwrap();
    let (task, expected) = case.task(item, step["number"].as_i64()).await;
    let verb = serde_json::from_value(step["verb"].clone()).unwrap();
    let caller = nurse();
    let at = Iso8601DateTime {
        value: instant(step).timestamp().to_string(),
    };
    let moved = executor::transition(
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
async fn append(case: &Case, step: &Value) -> Value {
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
async fn change_segment(case: &Case, step: &Value) -> Value {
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
fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// `change`: a commit of the subject's EHR that changed `archetypes` of
/// `template`, as the change lane's sink takes it: the live watches it
/// matches, each noted for a re-read once per `contribution`.
async fn change(case: &Case, step: &Value, got: &mut serde_json::Map<String, Value>) -> Value {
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
async fn reread_due(case: &Case, step: &Value, got: &mut serde_json::Map<String, Value>) -> Value {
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
                inputs: &BTreeMap::new(),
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
            Call::Query(request) => Some(Value::from(request.query.name().to_owned())),
            _ => None,
        })
        .collect();
    reads.sort_by_key(ToString::to_string);
    got.insert("reads".to_owned(), Value::Array(reads));
    Value::from("accepted")
}

/// `value` with every string that is a uid of `names` written as the
/// record it names.
fn named(value: Value, names: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(text) => Value::String(names.get(&text).cloned().unwrap_or(text)),
        Value::Array(items) => items.into_iter().map(|item| named(item, names)).collect(),
        Value::Object(members) => members
            .into_iter()
            .map(|(name, member)| (name, named(member, names)))
            .collect(),
        other => other,
    }
}

/// Whether `value` holds `needle` as a leaf: an equal number or boolean,
/// or a string that contains its text.
fn holds(value: &Value, needle: &Value) -> bool {
    match (value, needle) {
        (Value::Array(items), _) => items.iter().any(|item| holds(item, needle)),
        (Value::Object(members), _) => members.values().any(|member| holds(member, needle)),
        (Value::String(text), Value::String(wanted)) => text.contains(wanted.as_str()),
        (Value::String(text), Value::Number(number)) => text.contains(&number.to_string()),
        (leaf, wanted) => leaf == wanted,
    }
}

/// `read_history`: what the step's `expect` asks to see of the events.
async fn read_history(
    case: &Case,
    step: &Value,
    expect: &Value,
    got: &mut serde_json::Map<String, Value>,
) {
    if expect.get("segments").is_some() {
        let segments = history::segments(case.store.pool(), EXECUTION)
            .await
            .unwrap();
        let listed = segments
            .iter()
            .map(|segment| {
                let previous = segment
                    .previous_segment
                    .as_ref()
                    .and_then(|previous| segments.iter().position(|other| &other.uid == previous));
                json!([segment.first_sequence, segment.last_sequence, previous])
            })
            .collect();
        got.insert("segments".to_owned(), Value::Array(listed));
    }
    let rows = case.history().await;
    if expect.get("contiguous").is_some() {
        let contiguous = rows.iter().zip(1_i64..).all(|((seq, event), expected)| {
            *seq == expected && ferrotask_engine::history::read::sequence(event) == expected
        });
        got.insert("contiguous".to_owned(), Value::from(contiguous));
    }
    if expect.get("refused").is_some() {
        let refused = rows
            .iter()
            .filter_map(|(seq, event)| {
                Pending::new(event.clone())
                    .err()
                    .map(|refusal| json!([seq, refusal.to_string()]))
            })
            .collect();
        got.insert("refused".to_owned(), Value::Array(refused));
    }
    let events: Vec<Value> = rows
        .iter()
        .map(|(_, event)| serde_json::to_value(event).unwrap())
        .collect();
    if expect.get("clinical").is_some() {
        let clinical = step["values"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|value| events.iter().any(|event| holds(event, value)))
            .cloned()
            .collect();
        got.insert("clinical".to_owned(), Value::Array(clinical));
    }
    if expect.get("events").is_some() {
        let names = case.names().await;
        let select = &step["select"];
        let wanted = select["where"].as_object().unwrap();
        let fields = select["fields"].as_array().unwrap();
        let mut selected: Vec<Value> = events
            .into_iter()
            .map(|event| named(event, &names))
            .filter(|event| {
                wanted
                    .iter()
                    .all(|(pointer, value)| event.pointer(pointer) == Some(value))
            })
            .map(|event| {
                fields
                    .iter()
                    .map(|field| {
                        event
                            .pointer(field.as_str().unwrap())
                            .cloned()
                            .unwrap_or(Value::Null)
                    })
                    .collect()
            })
            .collect();
        if select["distinct"] == true {
            selected.sort_by_key(ToString::to_string);
            selected.dedup();
        }
        got.insert("events".to_owned(), Value::Array(selected));
    }
}

/// Runs one case; `Ok` when every step has its expected outcome.
async fn run(case: &Value) -> Result<(), String> {
    let plan: WorkPlan = serde_json::from_value(case["definition"]["document"].clone())
        .map_err(|error| format!("the definition does not read: {error}"))?;
    let parameters: Vec<Supplied> = case["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|parameter| Supplied {
            name: parameter["name"].as_str().unwrap().to_owned(),
            r#type: parameter["type"].as_str().unwrap().to_owned(),
            value: parameter["value"].clone(),
        })
        .collect();
    let (postgres, owner) = migrated().await;
    crate::records::artefact(&owner, &plan).await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    crate::records::definition(&store).await;
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let key = subject::key_for(store.pool(), EHR, &lookup(), &kek)
        .await
        .unwrap();
    create_with(&store, &plan, &key, &parameters)
        .await
        .map_err(|error| format!("create: {error}"))?;
    activate(&store, &plan, &key)
        .await
        .map_err(|error| format!("activate: {error}"))?;
    let case_state = Case {
        owner,
        store,
        key,
        plan,
    };
    for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let expect = &step["expect"];
        let outcome = match step["action"].as_str().unwrap_or_default() {
            "observe" | "read_history" => Value::from("accepted"),
            "set" => set(&case_state, step).await,
            "confirm_move" => decide(&case_state, step, true).await,
            "reject_move" => decide(&case_state, step, false).await,
            "perform" => perform(&case_state, step).await,
            "acknowledge_hold" => acknowledge(&case_state, step).await,
            "allocate" => allocate(&case_state, step).await,
            "bulk_transition" => bulk_transition(&case_state, step).await,
            "append" => append(&case_state, step).await,
            "change" | "reread" => Value::Null,
            "change_segment" => change_segment(&case_state, step).await,
            "set_priority" => set_priority(&case_state, step).await,
            "authorise_priority" => authorise_priority(&case_state, step).await,
            other => return Err(format!("step {index}: no action {other}")),
        };
        let mut got = serde_json::Map::new();
        let outcome = match step["action"].as_str() {
            Some("change") => change(&case_state, step, &mut got).await,
            Some("reread") => reread_due(&case_state, step, &mut got).await,
            _ => outcome,
        };
        if expect.get("outcome").is_some() {
            got.insert("outcome".to_owned(), outcome);
        }
        case_state.records(expect, &mut got).await;
        if step["action"] == "read_history" {
            read_history(&case_state, step, expect, &mut got).await;
        }
        let got = Value::Object(got);
        if &got != expect {
            return Err(format!("step {index}: expected {expect}, got {got}"));
        }
    }
    drop(postgres);
    Ok(())
}

/// The case paths the pass list lists as passes.
fn listed_passes() -> BTreeSet<String> {
    std::fs::read_to_string(corpus().join("pass-list.txt"))
        .unwrap()
        .lines()
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with("fail ")
                && !line.starts_with("pending ")
                && !line.starts_with("total ")
        })
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn the_store_cases_hold_to_the_pass_list() {
    if !admitted("the_store_cases_hold_to_the_pass_list") {
        return;
    }
    let mut cases = BTreeMap::new();
    store_cases(&corpus().join("cases"), &mut cases);
    let passes = listed_passes();
    let mut problems = Vec::new();
    for (path, case) in &cases {
        match (Box::pin(run(case)).await, passes.contains(path)) {
            (Ok(()), false) => problems.push(format!("{path} passes and is not listed as a pass")),
            (Err(reason), true) => {
                problems.push(format!("{path} is listed as a pass and fails: {reason}"));
            }
            _ => {}
        }
    }
    assert!(
        problems.is_empty(),
        "the store cases disagree with the pass list:\n{}",
        problems.join("\n")
    );
}
