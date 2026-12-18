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
//! `dispatch` is the dispatch lane's decision for an item's newest task
//! execution, its operation approved as `logistics` and declared as the
//! step's `current` class, and a dispatch sent
//! is recorded with its arguments (`sent`);
//! `results` lists each proposal's kind with the result uids it records;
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

use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_engine::history::Pending;
use ferrotask_engine::phase::Supplied;
use ferrotask_store::execution::{self};
use ferrotask_store::history::{self};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_tp::library::Library;
use ferrotask_tp::refusal::Rule;
use ferrotask_tp::rules::{self, Ports};
use ferrotask_tp::signature::{SignatureCheck, SignatureFault};
use ferrotask_tp::source::ModuleSource;
use jiff::ZonedDateTime;
use openehr_cds::draft::cds_3_0::module::artefact_signature::ArtefactSignature;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::{Value, json};

use crate::executor::{EXECUTION, activate, create_with};
use crate::records::EHR;
use crate::support::{admitted, login_as, migrated};

mod steps;

use steps::{
    acknowledge, allocate, append, authorise_priority, bulk_transition, change, change_segment,
    decide, dispatch, lookup, perform, reread_due, set, set_priority,
};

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

/// No decision module: the store cases call none the D4 check reads.
struct NoModules;

impl ModuleSource for NoModules {
    fn module(&self, _id: &str) -> Option<&DecisionModule> {
        None
    }
}

/// No trusted key: the store cases publish nothing.
struct NoKeys;

impl SignatureCheck for NoKeys {
    fn verify(&self, _: &ArtefactSignature, _: &[u8]) -> Result<(), SignatureFault> {
        Err(SignatureFault::Signer)
    }
}

/// Each refusal under rule D4 the loader gives `document`, the check every
/// definition passes before the engine evaluates an expression of it.
fn d4_refusals(document: &Value) -> Vec<String> {
    let bytes = serde_json::to_vec(document).unwrap();
    let definition = match ferrotask_tp::read::read(&bytes) {
        Ok(definition) => definition,
        Err(error) => return vec![format!("the definition does not read: {error}")],
    };
    let ports = Ports {
        definitions: &Library::default(),
        modules: &NoModules,
        expressions: &ProcExpressions,
        signatures: &NoKeys,
    };
    rules::check(&definition, ports)
        .into_iter()
        .filter(|refusal| refusal.rule() == Rule::D4)
        .map(|refusal| refusal.to_string())
        .collect()
}

/// The instant a step takes effect: its `at`, or 12:00.
fn instant(step: &Value) -> ZonedDateTime {
    let at = step["at"].as_str().unwrap_or("2027-01-04T12:00:00Z");
    at.parse::<jiff::Timestamp>().unwrap().in_tz("UTC").unwrap()
}

/// One case's store, the subject's key, its definition and the arguments
/// of each dispatch it sent.
struct Case {
    owner: Store,
    store: Store,
    key: SubjectKey,
    plan: WorkPlan,
    sent: std::sync::Mutex<Vec<Value>>,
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

    /// Each proposal of the execution as `[kind, results]`, oldest first and
    /// by kind within an instant, each result written as its uid.
    async fn results(&self) -> Value {
        let rows: Vec<(String, Option<Value>)> = sqlx::query_as(
            "SELECT record ->> 'kind', record -> 'results' FROM proposal \
             WHERE execution_id = $1 \
             ORDER BY record -> 'created_time' ->> 'value', record ->> 'kind', proposal_id",
        )
        .bind(EXECUTION)
        .fetch_all(self.store.pool())
        .await
        .unwrap();
        rows.into_iter()
            .map(|(kind, results)| {
                let uids: Vec<Value> = results
                    .as_ref()
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|uid| uid["value"].clone())
                    .collect();
                json!([kind, uids])
            })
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

    /// Each stored record of the execution, as its canonical JSON with the
    /// attributes no change holds left out.
    async fn stored(&self) -> Vec<serde_json::Map<String, Value>> {
        let mut conn = self.store.pool().acquire().await.unwrap();
        let key = Some(&self.key);
        let mut stored = vec![
            serde_json::to_value(
                execution::work_plan(&mut conn, EXECUTION, key)
                    .await
                    .unwrap()
                    .record,
            )
            .unwrap(),
        ];
        for plan in execution::plans(&mut conn, EXECUTION).await.unwrap() {
            stored.push(serde_json::to_value(plan.record).unwrap());
        }
        for item in execution::items(&mut conn, EXECUTION, key).await.unwrap() {
            stored.push(serde_json::to_value(item.record).unwrap());
        }
        for value in execution::values(&mut conn, EXECUTION, key).await.unwrap() {
            stored.push(serde_json::to_value(value).unwrap());
        }
        let kept: Vec<Value> = sqlx::query_scalar(
            "SELECT record FROM proposal WHERE execution_id = $1 \
             UNION ALL SELECT record FROM hold WHERE execution_id = $1",
        )
        .bind(EXECUTION)
        .fetch_all(&mut *conn)
        .await
        .unwrap();
        stored.extend(kept);
        stored
            .into_iter()
            .map(|record| {
                let Value::Object(mut record) = record else {
                    panic!("a record is an object");
                };
                let class = record["_type"].as_str().unwrap().to_owned();
                record.retain(|name, _| {
                    !ferrotask_engine::history::delta::SILENT.contains(&(class.as_str(), name))
                });
                record
            })
            .collect()
    }

    /// Each attribute of a stored record that the record rebuilt from the
    /// history does not hold alike, as `[record, attribute]` (rule H1).
    async fn unrebuilt(&self) -> Vec<Value> {
        let mut conn = self.store.pool().acquire().await.unwrap();
        let rebuilt =
            ferrotask_store::rebuild::rebuilt(&mut conn, EXECUTION, Some(&self.key), None)
                .await
                .unwrap();
        drop(conn);
        let names = self.names().await;
        let mut differs = Vec::new();
        for record in self.stored().await {
            let uid = record["uid"]["value"].as_str().unwrap().to_owned();
            let name = names.get(&uid).cloned().unwrap_or_else(|| uid.clone());
            let empty = serde_json::Map::new();
            let again = rebuilt.get(&uid).unwrap_or(&empty);
            let mut attributes: Vec<&String> = record.keys().chain(again.keys()).collect();
            attributes.sort();
            attributes.dedup();
            for attribute in attributes {
                if record.get(attribute) != again.get(attribute) {
                    differs.push(serde_json::json!([name, attribute]));
                }
            }
        }
        differs
    }

    /// What the step's `expect` asks to see of the records.
    async fn records(&self, expect: &Value, got: &mut serde_json::Map<String, Value>) {
        if expect.get("rebuilt").is_some() {
            got.insert("rebuilt".to_owned(), Value::Array(self.unrebuilt().await));
        }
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
    // NOTE: PROC 2.0.0 draft, rule D4 and "Engine moves, confirmation and the never-list": a definition the loader refuses never runs.
    let refused = d4_refusals(&case["definition"]["document"]);
    if !refused.is_empty() {
        return Err(format!(
            "the loader refuses the definition: {}",
            refused.join("; ")
        ));
    }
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
        sent: std::sync::Mutex::default(),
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
            "dispatch" => dispatch(&case_state, step).await,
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
        if expect.get("sent").is_some() {
            let sent = case_state.sent.lock().unwrap().clone();
            got.insert("sent".to_owned(), Value::Array(sent));
        }
        if expect.get("results").is_some() {
            got.insert("results".to_owned(), case_state.results().await);
        }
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

#[test]
fn every_store_case_listed_as_a_pass_loads_under_d4() {
    let mut cases = BTreeMap::new();
    store_cases(&corpus().join("cases"), &mut cases);
    let passes = listed_passes();
    let refused: Vec<String> = cases
        .iter()
        .filter(|(path, _)| passes.contains(*path))
        .filter_map(|(path, case)| {
            let found = d4_refusals(&case["definition"]["document"]);
            (!found.is_empty()).then(|| format!("{path}: {}", found.join("; ")))
        })
        .collect();
    assert!(
        refused.is_empty(),
        "the loader refuses a store case listed as a pass:\n{}",
        refused.join("\n")
    );
}
