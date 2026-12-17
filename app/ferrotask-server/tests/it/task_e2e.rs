// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A running execution's tasks to their commits against the store and the
//! reference CDR (`docs/architecture.md` sections 8.2 and 9.4): a
//! performer's `transition` commits the performer's entries under the
//! commit key of the task execution before the move is recorded, the move
//! records them, and a system task's output is a commit point the commit
//! lane commits under the same kind of key. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the definition is built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument};
use ferrotask_cdr::commit::point;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, EhrId, EngineAudit, Template, TemplateId};
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::perform::Rights;
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_server::commit::{CommitError, Committer, Ended};
use ferrotask_server::task::{self, Output, Performed, PerformerCommit, Request, TaskError};
use ferrotask_store::execution;
use ferrotask_store::executor;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_testkit::containers::{Cdr, cdr};
use ferrotask_testkit::seed::{Plan, Seeder, TEMPLATE_ID};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_its::rest::client::{Credentials, RetryPolicy};
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_sdt::flat::convert::composition_to_flat;
use openehr_sdt::flat::example::{DetailLevel, example_composition};
use openehr_sdt::flat::webtemplate::builder::build_web_template;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::deploy_e2e::run_sql;

/// Checks the system task output `output` and writes its commit point under
/// `subject` in a transaction of its own, as the callback lane does in its
/// own.
async fn intend_output(
    store: &ferrotask_store::store::Store,
    subject: &SubjectKey,
    output: &Output<'_>,
    now: jiff::Timestamp,
) -> Result<Uuid, TaskError> {
    let composed = task::output_point(output, now)?;
    let mut tx = store.pool().begin().await.map_err(CommitError::from)?;
    let id = ferrotask_store::commit::record(&mut tx, subject, &composed.point())
        .await
        .map_err(CommitError::from)?;
    tx.commit().await.map_err(CommitError::from)?;
    Ok(id)
}
use crate::settings_e2e::{Stores, admitted, deviates_on_ehrbase, stores};

/// The content hash of the work plan definition.
pub(crate) fn definition() -> [u8; 32] {
    crate::deploy_e2e::content_hash(&serde_json::to_vec(&work_plan()).unwrap())
}

/// The execution of every case.
pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_c690);

/// The act's instant.
pub(crate) const AT: &str = "2026-12-11T09:30:00Z";

fn adapter(cdr: &Cdr) -> ItsRestCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(cdr.base_url()).unwrap();
    ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )
    .unwrap()
}

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

pub(crate) fn nurse() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

pub(crate) fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: AT.to_owned(),
    }
}

/// A work plan whose body holds `record`, a performable task that commits
/// through the CDR's template, and `order`, a system task whose output
/// does, whose call passes its ward and binds its result code, and
/// `refer`, an optional external request to the radiology organisation.
pub(crate) fn work_plan() -> WorkPlan {
    let template = json!({"_type": "TEMPLATE_ID", "value": TEMPLATE_ID});
    let body: Value = json!({
        "_type": "TASK_GROUP",
        "id": "body",
        "archetype_node_id": "id8",
        "name": {"_type": "DV_TEXT", "value": "body"},
        "required": true,
        "ordering": "parallel",
        "join": "all",
        "members": [{
            "_type": "PERFORMABLE_TASK",
            "id": "record",
            "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": "record"},
            "required": true,
            "action": {"_type": "ENTRY_ACTION", "template_id": template}
        }, {
            "_type": "SYSTEM_REQUEST_TASK",
            "id": "order",
            "archetype_node_id": "id10",
            "name": {"_type": "DV_TEXT", "value": "order"},
            "required": true,
            "blocking": true,
            "capture": {"_type": "DATA_SET_SPEC", "template_id": template},
            "call": {
                "_type": "SYSTEM_CALL",
                "service": {"_type": "DV_URI", "value": "https://lab.example/orders"},
                "operation": "order",
                "input_map": [{
                    "_type": "PARAMETER_MAPPING",
                    "parameter": "ward",
                    "expression": {"_type": "CONTEXT_EXPRESSION", "expression": "\"4B\"", "type": "String"}
                }],
                "output_map": [{
                    "_type": "PARAMETER_MAPPING",
                    "parameter": "code",
                    "variable": "result_code"
                }]
            }
        }, {
            "_type": "EXTERNAL_REQUEST_TASK",
            "id": "refer",
            "archetype_node_id": "id11",
            "name": {"_type": "DV_TEXT", "value": "refer"},
            "required": false,
            "blocking": true,
            "request_kind": {
                "_type": "DV_CODED_TEXT",
                "value": "radiology request",
                "defining_code": {
                    "_type": "CODE_PHRASE",
                    "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                    "code_string": "at1"
                }
            },
            "recipient": {
                "_type": "PERFORMER_SPEC",
                "organisation": {
                    "_type": "PARTY_REF",
                    "namespace": "local",
                    "type": "ORGANISATION",
                    "id": {"_type": "GENERIC_ID", "value": "radiology", "scheme": "local"}
                }
            }
        }]
    });
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.fluids.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "context": [
            {"_type": "LOCAL_VARIABLE", "name": "result_code", "type": "String", "patient_derived": false}
        ],
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": body
        }]
    }))
    .unwrap()
}

/// The commit template the CDR serves, and a FLAT document of it.
pub(crate) async fn template(adapter: &ItsRestCdr) -> (CommitTemplate, FlatDocument) {
    let Template::Adl14(xml) = adapter
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    let web = build_web_template(&openehr_its::opt14::from_xml(&xml).unwrap()).unwrap();
    let example = example_composition(&web, DetailLevel::from_query(None).unwrap()).unwrap();
    let flat = composition_to_flat(&example, &web).unwrap();
    (CommitTemplate::new(web).unwrap(), flat)
}

pub(crate) struct Case {
    pub(crate) stores: Stores,
    pub(crate) adapter: ItsRestCdr,
    pub(crate) ehr: EhrId,
    pub(crate) subject: SubjectKey,
    pub(crate) template: CommitTemplate,
    pub(crate) flat: FlatDocument,
    pub(crate) plan: WorkPlan,
    _cdr: Cdr,
}

impl Case {
    pub(crate) fn recording(&self) -> Recording<'_> {
        Recording {
            subject: Some(&self.subject),
            service: Some("ferrotask"),
            keyring: None,
        }
    }

    /// The task execution of item `item` with its row version.
    pub(crate) async fn task(&self, item: &str) -> (Uuid, TaskExecution, i64) {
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

    /// A nurse's `transition` of item `item` by `verb`, committing the
    /// case's FLAT document when `commit`.
    async fn perform(
        &self,
        item: &str,
        verb: &TaskTransition,
        expected: i64,
        commit: bool,
    ) -> Result<ferrotask_store::transition::Applied, TaskError> {
        let (id, _, _) = self.task(item).await;
        let (caller, at) = (nurse(), at());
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
            &self.adapter,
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
    }
}

pub(crate) async fn case() -> Case {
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
    let (template, flat) = template(&adapter).await;
    let stores = stores().await;
    let definition = hex::encode(definition());
    let canonical = hex::encode(serde_json::to_vec(&work_plan()).unwrap());
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{definition}', 'hex'), 'tp', 'plan', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{definition}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
        ),
    )
    .await;
    let ehr = seed.ehrs[0].ehr_id.clone();
    let subject = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
        .await
        .unwrap();
    let case = Case {
        stores,
        adapter,
        ehr,
        subject,
        template,
        flat,
        plan: work_plan(),
        _cdr: cdr,
    };
    let (caller, at) = (nurse(), at());
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let no_parameters: [Supplied; 0] = [];
    executor::create(
        case.stores.application.pool(),
        &Create {
            definition: &case.plan,
            content_hash: &definition,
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
        &crate::support::deployed(case.stores.application.pool(), &definition).await,
        case.recording(),
    )
    .await
    .unwrap();
    executor::activate(
        case.stores.application.pool(),
        &case.adapter,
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

#[tokio::test]
async fn a_performer_s_entries_commit_under_the_task_s_key_before_the_move_records_them() {
    if !admitted("a_performer_s_entries_commit_under_the_task_s_key_before_the_move_records_them") {
        return;
    }
    deviates_on_ehrbase(
        &[655],
        "a_performer_s_entries_commit_under_the_task_s_key_before_the_move_records_them",
        Box::pin(performer_entries()),
    )
    .await;
}

/// The body of the performer's entries case.
async fn performer_entries() {
    let case = Box::pin(case()).await;
    let (_, record, available) = case.task("record").await;
    assert_eq!(
        TaskState::Available,
        record.state,
        "the engine enables a task with no start condition when it is reached"
    );
    let commenced = case
        .perform("record", &TaskTransition::Commence, available, false)
        .await
        .unwrap();
    assert!(
        matches!(
            case.perform("record", &TaskTransition::Finish, available, true)
                .await,
            Err(TaskError::Conflict { .. })
        ),
        "a stale request commits nothing and moves nothing"
    );
    let (_, record, _) = case.task("record").await;
    let key = task::key(EXECUTION, &record, task::ENTRIES).unwrap();
    assert_eq!(
        None,
        point::lookup(&case.adapter, &case.ehr, &key).await.unwrap(),
        "nothing was committed for the stale request"
    );

    case.perform(
        "record",
        &TaskTransition::Finish,
        commenced.row_version,
        true,
    )
    .await
    .unwrap();
    let version = point::lookup(&case.adapter, &case.ehr, &key)
        .await
        .unwrap()
        .expect("the CDR holds the performer's composition under the task's key");
    let (_, done, _) = case.task("record").await;
    assert_eq!("completed", done.state.as_str());
    let entries = done
        .entries
        .expect("the move records the committed entries");
    assert_ne!(0, entries.len(), "the composition holds an entry");
    for entry in &entries {
        let openehr_base::v1_3::base_types::identification::uid_based_id::UidBasedId::ObjectVersionId(id) =
            &entry.id
        else {
            panic!("an entry names its composition version");
        };
        assert_eq!(version.as_str(), id.value());
    }
    assert_eq!(
        format!("{EXECUTION}::record::entries::1"),
        key.value(),
        "the key names the task execution by its item and number"
    );
}

#[tokio::test]
async fn a_system_task_s_output_is_a_commit_point_the_lane_commits_under_the_task_s_key() {
    if !admitted("a_system_task_s_output_is_a_commit_point_the_lane_commits_under_the_task_s_key") {
        return;
    }
    deviates_on_ehrbase(
        &[655],
        "a_system_task_s_output_is_a_commit_point_the_lane_commits_under_the_task_s_key",
        Box::pin(system_output()),
    )
    .await;
}

/// The body of the system task's output case.
async fn system_output() {
    let case = Box::pin(case()).await;
    let read = executor::task::read_task(
        case.stores.application.pool(),
        case.task("order").await.0,
        Some(&case.subject),
    )
    .await
    .unwrap();
    let id = intend_output(
        &case.stores.application,
        &case.subject,
        &Output {
            execution: EXECUTION,
            artefact_hash: &definition(),
            task: &read.task,
            home: read.home.as_ref(),
            ehr: &case.ehr,
            template: &case.template,
            flat: &case.flat,
            audit: &EngineAudit::new("order", hex::encode(definition())),
        },
        AT.parse().unwrap(),
    )
    .await
    .unwrap();
    let committer = Committer::new(
        case.stores.application.clone(),
        case.adapter.clone(),
        "ferrotask",
        Arc::new(kek()),
        Backoff::default(),
    );
    let pass = committer.pass().await.unwrap();
    assert_eq!(1, pass.len());
    assert_eq!(id, pass[0].commit_id);
    let Ok(Ended::Commit(outcome)) = &pass[0].result else {
        panic!("the lane commits the output: {:?}", pass[0].result);
    };
    let key = task::key(EXECUTION, &read.task, task::OUTPUT).unwrap();
    assert_eq!(
        Some(outcome.version().clone()),
        point::lookup(&case.adapter, &case.ehr, &key).await.unwrap(),
        "the output reads back under the key of its task execution"
    );

    let other = EhrId::new("0a0b0c0d-0000-4000-8000-000000000001");
    assert!(
        matches!(
            intend_output(
                &case.stores.application,
                &case.subject,
                &Output {
                    execution: EXECUTION,
                    artefact_hash: &definition(),
                    task: &read.task,
                    home: read.home.as_ref(),
                    ehr: &other,
                    template: &case.template,
                    flat: &case.flat,
                    audit: &EngineAudit::new("order", hex::encode(definition())),
                },
                AT.parse().unwrap(),
            )
            .await,
            Err(TaskError::Patient(_))
        ),
        "an output for another EHR is refused"
    );
}
