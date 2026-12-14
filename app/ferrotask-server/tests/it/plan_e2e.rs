// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A PROC 2.0.0 work plan from its upload to its end against the store and
//! the reference CDR (`docs/architecture.md` sections 8.2, 9.4 and 16):
//! the plan is uploaded and approved, an execution is created and
//! activated for a seeded EHR, and from then on only a performer's
//! `transition` and the scheduler's fired timer move it. The engine
//! enables the first task, a performer's commit reads back from the CDR
//! under the commit key of its task execution, the task's end reaches and
//! enables the next member of the sequential group, a timeout abandons the
//! optional last member, and the plan and the execution complete. Each
//! case says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the definition is built as canonical JSON, the wire seam of the generated model, and history and compositions are read as JSON"
)]

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument};
use ferrotask_cdr::commit::point;
use ferrotask_cdr::credentials::ServiceCdr;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::perform::Rights;
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_server::scheduler::{Applied, Scheduler, Service};
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::task::{self, Performed, PerformerCommit, Request};
use ferrotask_store::execution;
use ferrotask_store::executor;
use ferrotask_store::history::{self, ArtefactKind};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::subject;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::Recording;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_testkit::containers::{Cdr, cdr};
use ferrotask_testkit::seed::{Plan, Seeder, TEMPLATE_ID};
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;
use wiremock::MockServer;

use crate::commit_e2e::adapter;
use crate::deploy_e2e::run as sql;
use crate::settings_e2e::{Stores, admitted, deviates_on_ehrbase, stores};

/// The execution of the plan.
const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_c691);

/// FerroTASK's service identity.
const SERVICE: &str = "ferrotask";

/// The activation's instant.
const ACTIVATED: &str = "2026-12-11T09:00:00Z";

fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn nurse() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

fn instant(at: &str) -> Iso8601DateTime {
    Iso8601DateTime {
        value: at.to_owned(),
    }
}

/// A performable task `id`.
fn performable(id: &str, node: &str) -> Value {
    json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": node,
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true
    })
}

/// A work plan whose one plan's body is a sequential group of `record`, a
/// performable task that commits through the CDR's template, `review`, a
/// performable task, and `confirm`, an optional task whose timeout
/// abandons it an hour after it is reached.
fn work_plan() -> WorkPlan {
    let mut record = performable("record", "id9");
    record["action"] = json!({
        "_type": "ENTRY_ACTION",
        "template_id": {"_type": "TEMPLATE_ID", "value": TEMPLATE_ID}
    });
    let review = performable("review", "id10");
    let mut confirm = performable("confirm", "id11");
    confirm["required"] = json!(false);
    confirm["timeout"] = json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": "PT1H"},
        "outcome": "abandon"
    });
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.admission_note.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Admission note"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP",
                "id": "body",
                "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"},
                "required": true,
                "ordering": "sequential",
                "join": "all",
                "members": [record, review, confirm]
            }
        }]
    }))
    .unwrap()
}

struct Case {
    stores: Stores,
    adapter: ItsRestCdr,
    service: ServiceCdr,
    ehr: EhrId,
    subject: SubjectKey,
    template: CommitTemplate,
    flat: FlatDocument,
    plan: WorkPlan,
    _token: MockServer,
    _cdr: Cdr,
}

impl Case {
    fn recording(&self) -> Recording<'_> {
        Recording {
            data_category: "default",
            subject: Some(&self.subject),
            service: Some(SERVICE),
            keyring: None,
        }
    }

    /// Each item execution's id and record, in the store's order.
    async fn items(&self) -> Vec<ItemExecution> {
        let mut conn = self.stores.application.pool().acquire().await.unwrap();
        execution::items(&mut conn, EXECUTION, Some(&self.subject))
            .await
            .unwrap()
            .into_iter()
            .map(|stored| stored.record)
            .collect()
    }

    /// Each item execution's item id and state.
    async fn states(&self) -> Vec<(String, String)> {
        let mut states: Vec<_> = self
            .items()
            .await
            .into_iter()
            .map(|item| match item {
                ItemExecution::TaskExecution(task) => {
                    (task.item_id, task.state.as_str().to_owned())
                }
                ItemExecution::GroupExecution(group) => {
                    (group.item_id, group.state.as_str().to_owned())
                }
            })
            .collect();
        states.sort();
        states
    }

    /// The task execution of `item` with its id and row version.
    async fn task(&self, item: &str) -> (Uuid, TaskExecution, i64) {
        let mut conn = self.stores.application.pool().acquire().await.unwrap();
        execution::items(&mut conn, EXECUTION, Some(&self.subject))
            .await
            .unwrap()
            .into_iter()
            .find_map(|stored| match stored.record {
                ItemExecution::TaskExecution(task) if task.item_id == item => Some((
                    execution::uuid(&task.uid).unwrap(),
                    *task,
                    stored.row_version,
                )),
                _ => None,
            })
            .unwrap()
    }

    /// A nurse's `transition` of `item` by `verb` at `at`, committing the
    /// case's FLAT document when `commit`, and the row version it leaves.
    async fn perform(&self, item: &str, verb: &TaskTransition, at: &str, commit: bool) -> i64 {
        let (id, _, expected) = self.task(item).await;
        let (caller, at) = (nurse(), instant(at));
        let read = executor::task::read_for_transition(
            self.stores.application.pool(),
            id,
            self.recording(),
        )
        .await
        .unwrap();
        task::transition(
            &self.stores.application,
            &self.adapter,
            self.service.cdr(),
            Request {
                task: id,
                read: &read,
                expected,
                verb,
                definition: &self.plan,
                task_definitions: &[],
                commit: commit.then_some(PerformerCommit {
                    template: &self.template,
                    content: Performed::Flat(self.flat.clone()),
                    committer: &caller.actor,
                    description: None,
                }),
                entries: Vec::new(),
                rights: Rights::default(),
                comment: None,
                act: Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
            },
            self.recording(),
        )
        .await
        .unwrap()
        .row_version
    }

    /// The status of the work plan execution and of its one plan.
    async fn statuses(&self) -> (ExecutionStatus, ExecutionStatus) {
        let mut conn = self.stores.application.pool().acquire().await.unwrap();
        let execution = execution::work_plan(&mut conn, EXECUTION, Some(&self.subject))
            .await
            .unwrap()
            .record;
        let plans = execution::plans(&mut conn, EXECUTION).await.unwrap();
        assert_eq!(1, plans.len(), "one task plan execution");
        (execution.status, plans[0].record.status.clone())
    }

    /// Each history event of the execution as one line, read from its
    /// opened body: its kind, what it moves, its verb, its states, its
    /// source and the entries it records.
    async fn history(&self) -> Vec<String> {
        let events: Vec<Value> = history::rows(self.stores.application.pool(), EXECUTION)
            .await
            .unwrap()
            .into_iter()
            .map(|row| {
                let body = match &row.seal_algorithm {
                    Some(algorithm) => self
                        .subject
                        .open(history::BODY_COLUMN, algorithm, &row.body)
                        .unwrap()
                        .to_vec(),
                    None => row.body.clone(),
                };
                serde_json::from_slice(&body).unwrap()
            })
            .collect();
        let mut names = std::collections::BTreeMap::new();
        for event in &events {
            if let (Some(target), Some(class)) = (
                event.pointer("/target/value").and_then(Value::as_str),
                event.pointer("/change/_type").and_then(Value::as_str),
            ) {
                let name = match class {
                    "WORK_PLAN_EXECUTION" => Some("execution"),
                    "TASK_PLAN_EXECUTION" => Some("plan"),
                    _ => event.pointer("/change/item_id").and_then(Value::as_str),
                };
                if let Some(name) = name {
                    names
                        .entry(target.to_owned())
                        .or_insert_with(|| name.to_owned());
                }
            }
        }
        events.iter().map(|event| line(event, &names)).collect()
    }
}

/// One history event as one line: its class, an occurrence's kind, the
/// record it names, the verb, the state or status it sets and its source.
fn line(event: &Value, names: &std::collections::BTreeMap<String, String>) -> String {
    let text = |pointers: &[&str]| {
        pointers
            .iter()
            .find_map(|pointer| event.pointer(pointer).and_then(Value::as_str))
            .unwrap_or("-")
            .to_owned()
    };
    let item = match event.pointer("/target/value").and_then(Value::as_str) {
        Some(target) => names.get(target).cloned().unwrap_or_else(|| "-".to_owned()),
        None => text(&["/item_id"]),
    };
    let entries = event
        .pointer("/change/entries")
        .and_then(Value::as_array)
        .map_or(String::new(), |entries| {
            format!(" entries={}", entries.len())
        });
    format!(
        "{}{} {item} {} {} {}{entries}",
        text(&["/_type"]),
        event
            .get("kind")
            .and_then(Value::as_str)
            .filter(|_| event.get("_type") == Some(&Value::from("OCCURRENCE_EVENT")))
            .map_or(String::new(), |kind| format!(":{kind}")),
        text(&["/transition"]),
        text(&["/change/state", "/change/status"]),
        text(&["/source"]),
    )
}

/// The commit keys every `ENTRY.workflow_id` of `composition` carries.
fn workflow_ids(composition: &Value, found: &mut Vec<String>) {
    match composition {
        Value::Object(fields) => {
            if let Some(id) = fields
                .get("workflow_id")
                .and_then(|reference| reference.pointer("/id/value"))
                .and_then(Value::as_str)
            {
                found.push(id.to_owned());
            }
            for value in fields.values() {
                workflow_ids(value, found);
            }
        }
        Value::Array(values) => {
            for value in values {
                workflow_ids(value, found);
            }
        }
        _ => {}
    }
}

/// Uploads `plan`, compiled against the operational template `opt`, with
/// its signed journal entry, and approves it; returns its content hash.
///
/// The store has no approval operation, so the clinical approver's row is
/// written as the `approval` table holds it.
async fn loaded(stores: &Stores, plan: &WorkPlan, opt: &str) -> [u8; 32] {
    let lane = stores.lane(&stores.application);
    let mut tx = stores.application.pool().begin().await.unwrap();
    let definition = upload(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Upload {
            kind: ArtefactKind::Tp,
            declared_id: "admission_note",
            version_label: "1.0.0",
            canonical: &serde_json::to_vec(&plan).unwrap(),
            authentication: None,
            authors: &["author".to_owned()],
            uploader: "uploader",
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: opt.as_bytes(),
            }],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sql(
        &stores.owner,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])",
            hex::encode(definition)
        ),
    )
    .await;
    definition
}

/// Seeds one EHR, uploads and approves the plan, creates and activates its
/// execution for that EHR.
async fn case() -> Case {
    let cdr = cdr().await.unwrap();
    let seed = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 0,
            concurrency: 1,
        })
        .await
        .unwrap();
    let adapter = adapter(&cdr);
    adapter.register_query(&point::key_query()).await.unwrap();
    let (template, flat) = crate::task_e2e::template(&adapter).await;
    let ferrotask_engine::cdr::Template::Adl14(opt) = adapter
        .template(&ferrotask_engine::cdr::TemplateId::Adl14(
            TEMPLATE_ID.to_owned(),
        ))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    let (service, token) =
        crate::reference_cdr_auth_e2e::adapter(&cdr, "unchecked".to_owned()).await;
    let stores = stores().await;
    seed_settings(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();

    let plan = work_plan();
    let definition = loaded(&stores, &plan, &opt).await;

    let ehr = seed.ehrs[0].ehr_id.clone();
    let subject = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
        .await
        .unwrap();
    let case = Case {
        stores,
        adapter,
        service,
        ehr,
        subject,
        template,
        flat,
        plan,
        _token: token,
        _cdr: cdr,
    };
    let (caller, at) = (nurse(), instant(ACTIVATED));
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let no_parameters: [Supplied; 0] = [];
    executor::create(
        case.stores.application.pool(),
        &Create {
            definition: &case.plan,
            content_hash: &hex::encode(definition),
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &person,
            ehr_id: Some(HierObjectId::new(case.ehr.as_str()).unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &no_parameters,
            uid: EXECUTION.into(),
            history_head: Uuid::nil().into(),
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        case.recording(),
    )
    .await
    .unwrap();
    executor::activate(
        case.stores.application.pool(),
        case.service.cdr(),
        EXECUTION,
        None,
        &case.plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        case.recording(),
    )
    .await
    .unwrap();
    case
}

fn states(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut states: Vec<_> = pairs
        .iter()
        .map(|(item, state)| ((*item).to_owned(), (*state).to_owned()))
        .collect();
    states.sort();
    states
}

#[tokio::test]
async fn a_work_plan_runs_from_its_upload_through_its_commit_point_to_its_end() {
    const CASE: &str = "a_work_plan_runs_from_its_upload_through_its_commit_point_to_its_end";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(plan_to_its_end())).await;
}

/// The body of the plan's case.
#[expect(
    clippy::too_many_lines,
    reason = "the scenario checks each step of the plan where it happens"
)]
async fn plan_to_its_end() {
    let case = Box::pin(case()).await;
    assert_eq!(
        states(&[("body", "available"), ("record", "available")]),
        case.states().await,
        "activation reaches the body's first member and the engine enables it"
    );
    assert_eq!(
        (ExecutionStatus::Active, ExecutionStatus::Active),
        case.statuses().await
    );

    case.perform(
        "record",
        &TaskTransition::Commence,
        "2026-12-11T09:10:00Z",
        false,
    )
    .await;
    case.perform(
        "record",
        &TaskTransition::Finish,
        "2026-12-11T09:20:00Z",
        true,
    )
    .await;
    let (_, record, _) = case.task("record").await;
    let key = task::key(EXECUTION, &record, task::ENTRIES).unwrap();
    let version = point::lookup(&case.adapter, &case.ehr, &key)
        .await
        .unwrap()
        .expect("the CDR holds the performer's composition under the task's key");
    let read = case
        .adapter
        .composition(&case.ehr, &version)
        .await
        .unwrap()
        .expect("the committed composition reads back");
    let mut keys = Vec::new();
    workflow_ids(
        &serde_json::to_value(read.composition()).unwrap(),
        &mut keys,
    );
    assert_ne!(0, keys.len(), "the composition holds an entry");
    assert!(
        keys.iter().all(|value| *value == key.value()),
        "every entry names its task execution: {keys:?}"
    );
    let entries = record.entries.expect("the move records the entries");
    assert_eq!(keys.len(), entries.len(), "one recorded entry per entry");

    assert_eq!(
        states(&[
            ("body", "underway"),
            ("record", "completed"),
            ("review", "available")
        ]),
        case.states().await,
        "the end of record reaches and enables the next member"
    );
    case.perform(
        "review",
        &TaskTransition::Commence,
        "2026-12-11T09:30:00Z",
        false,
    )
    .await;
    case.perform(
        "review",
        &TaskTransition::Finish,
        "2026-12-11T09:40:00Z",
        false,
    )
    .await;
    let (_, confirm, _) = case.task("confirm").await;
    assert_eq!("available", confirm.state.as_str());
    let due: Timestamp = confirm
        .due_time
        .as_deref()
        .expect("the timeout sets the due time")
        .value
        .parse()
        .unwrap();
    assert_eq!(
        "2026-12-11T10:40:00Z".parse::<Timestamp>().unwrap(),
        due,
        "the timeout runs an hour from the reach"
    );

    let cache = SettingsCache::new(case.stores.application.clone());
    let scheduler = Scheduler::new(
        case.stores.application.clone(),
        cache,
        case.stores.lane(&case.stores.application),
        "replica".to_owned(),
        Arc::new(Applied::new(
            "replica",
            Some(subject::Keyring::opening(
                case.stores.application.pool().clone(),
                Arc::new(kek()),
            )),
            Some(Service::new(
                SERVICE.to_owned(),
                case.service.clone(),
                &crate::access::recorder(&crate::access::memory().0),
            )),
        )),
    );
    let (_stop, running) = watch::channel(false);
    let early = scheduler
        .tick(
            ClaimInstant::At(due - jiff::SignedDuration::from_mins(1)),
            &running,
        )
        .await;
    assert!(early.stopped.is_none(), "{:?}", early.stopped);
    assert!(early.fired.is_empty(), "nothing is due before the bound");
    let tick = scheduler.tick(ClaimInstant::At(due), &running).await;
    assert!(tick.stopped.is_none(), "{:?}", tick.stopped);
    assert_eq!(
        vec!["timeout".to_owned()],
        tick.fired
            .into_iter()
            .map(|due| due.kind)
            .collect::<Vec<_>>()
    );

    assert_eq!(
        states(&[
            ("body", "completed"),
            ("confirm", "abandoned"),
            ("record", "completed"),
            ("review", "completed")
        ]),
        case.states().await,
        "an optional member's timeout ends the group completed"
    );
    assert_eq!(
        (ExecutionStatus::Completed, ExecutionStatus::Completed),
        case.statuses().await,
        "the plan follows its body and the execution its last plan"
    );
    assert_eq!(
        vec![
            "RECORD_EVENT execution - planned performer",
            "RECORD_EVENT execution - active performer",
            "RECORD_EVENT plan - active performer",
            "RECORD_EVENT body - planned performer",
            "RECORD_EVENT record - planned performer",
            "TASK_TRANSITION_EVENT record enable available system",
            "RECORD_EVENT body - available system",
            "TASK_TRANSITION_EVENT record commence underway performer",
            "RECORD_EVENT body - underway system",
            "TASK_TRANSITION_EVENT record finish completed performer entries=1",
            "RECORD_EVENT review - planned service",
            "TASK_TRANSITION_EVENT review enable available system",
            "TASK_TRANSITION_EVENT review commence underway performer",
            "TASK_TRANSITION_EVENT review finish completed performer",
            "RECORD_EVENT confirm - planned service",
            "TASK_TRANSITION_EVENT confirm enable available system",
            "OCCURRENCE_EVENT:timer confirm - - timer",
            "TASK_TRANSITION_EVENT confirm abandon abandoned timer",
            "RECORD_EVENT body - completed system",
            "RECORD_EVENT plan - completed system",
            "RECORD_EVENT execution - completed system",
        ],
        case.history().await,
        "the history holds every move: the performer's, the engine's own and the timer's"
    );
    history::verify(case.stores.application.pool(), EXECUTION)
        .await
        .unwrap();
    assert_eq!(
        Some(version),
        point::lookup(&case.adapter, &case.ehr, &key).await.unwrap(),
        "the end commits nothing more under the task's key"
    );
}
