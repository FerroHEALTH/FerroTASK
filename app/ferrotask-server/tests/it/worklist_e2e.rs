// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `query_worklist` under the caller's own access against the store
//! (`docs/architecture.md` sections 7.7 and 11.3): a task whose EHR the
//! caller's token does not read is never opened and changes no count, page
//! or order, a task is offered by role or ownership, and a pending proposal
//! resting on patient data is offered only once its re-check under the
//! caller's token holds. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::history::Pending;
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_engine::worklist::Viewer;
use ferrotask_server::worklist::{self, Page, Query, Readable, Recheck};
use ferrotask_store::executor;
use ferrotask_store::moves;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_store::worklist::Offering;
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::statements;
use ferrotask_testkit::timed::{P99_SAMPLES, p99, timed_enabled};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::json;
use uuid::Uuid;

use crate::deploy_e2e::run;
use crate::settings_e2e::{Stores, admitted, stores};

/// The content hash of the work plan definition.
fn definition() -> [u8; 32] {
    crate::deploy_e2e::content_hash(&serde_json::to_vec(&work_plan()).unwrap())
}

/// The EHRs of the three executions; the caller's token reads only the
/// first and the third.
const EHRS: [&str; 3] = [
    "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a61",
    "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a62",
    "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a63",
];

fn execution_of(index: usize) -> Uuid {
    Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d700 + u128::try_from(index).unwrap())
}

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn nurse_role() -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT", "value": "nurse",
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "nurse"}
    }))
    .unwrap()
}

/// A plan of one task `t1` a nurse performs.
fn work_plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Ward round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": [{
                    "_type": "PERFORMABLE_TASK", "id": "t1", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "check obs"}, "required": true,
                    "performer": {"_type": "PERFORMER_SPEC", "roles": [nurse_role()]}
                }]
            }
        }]
    }))
    .unwrap()
}

fn recording(key: &SubjectKey) -> Recording<'_> {
    Recording {
        data_category: "default",
        subject: Some(key),
        service: Some("ferrotask-service"),
        keyring: None,
    }
}

/// The store with the definition approved and one active execution per
/// EHR of [`EHRS`], and each EHR's key id.
async fn case() -> (Stores, Vec<Uuid>) {
    let stores = stores().await;
    approve(&stores).await;
    let mut key_ids = Vec::new();
    for (index, ehr) in EHRS.iter().enumerate() {
        key_ids.push(execute(&stores.application, index, ehr).await);
    }
    (stores, key_ids)
}

/// Uploads and approves the definition.
async fn approve(stores: &Stores) {
    let definition = hex::encode(definition());
    let canonical = hex::encode(serde_json::to_vec(&work_plan()).unwrap());
    run(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{definition}', 'hex'), 'tp', 'plan', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{definition}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
        ),
    )
    .await;
}

/// Creates and activates the execution [`execution_of`] `index` for `ehr`,
/// returning the EHR's key id.
async fn execute(application: &Store, index: usize, ehr: &str) -> Uuid {
    let definition = hex::encode(definition());
    let plan = work_plan();
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: "2026-12-11T09:30:00Z".to_owned(),
    };
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let no_parameters: [Supplied; 0] = [];
    let key = subject::key_for(application.pool(), ehr, &lookup(), &kek())
        .await
        .unwrap();
    executor::create(
        application.pool(),
        &Create {
            definition: &plan,
            content_hash: &definition,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &person,
            ehr_id: Some(HierObjectId::new(ehr).unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &no_parameters,
            uid: execution_of(index).into(),
            history_head: Uuid::nil().into(),
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(&key),
    )
    .await
    .unwrap();
    executor::activate(
        application.pool(),
        &FixtureCdr::default(),
        execution_of(index),
        None,
        &plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&key),
    )
    .await
    .unwrap();
    key.key_id()
}

/// The probe of a caller whose token reads the EHRs of `allowed`, counting
/// the key ids it was asked about.
pub(crate) struct Reads<'a> {
    pub(crate) pool: &'a sqlx::PgPool,
    pub(crate) allowed: BTreeSet<Uuid>,
    pub(crate) asked: AtomicUsize,
}

#[derive(Debug, thiserror::Error)]
#[error("the fixture probe failed")]
pub(crate) struct ProbeFailed(#[source] subject::SubjectError);

impl Readable for Reads<'_> {
    type Error = ProbeFailed;

    async fn readable(
        &self,
        key_ids: BTreeSet<Uuid>,
    ) -> Result<BTreeMap<Uuid, SubjectKey>, Self::Error> {
        self.asked.fetch_add(key_ids.len(), Ordering::SeqCst);
        let mut keys = BTreeMap::new();
        for key_id in key_ids.intersection(&self.allowed) {
            let key = subject::key_by_id(self.pool, *key_id, &kek())
                .await
                .map_err(ProbeFailed)?
                .unwrap();
            keys.insert(*key_id, key);
        }
        Ok(keys)
    }
}

/// A re-check that answers `holds` and counts its calls.
pub(crate) struct Answers {
    pub(crate) holds: bool,
    pub(crate) asked: AtomicUsize,
}

impl Recheck for Answers {
    type Error = Infallible;

    fn holds(
        &self,
        _offering: &Offering,
        _proposal: &Proposal,
        key: Option<&SubjectKey>,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        assert!(key.is_some(), "the re-check reads under the task's key");
        self.asked.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(self.holds))
    }
}

fn answers(holds: bool) -> Answers {
    Answers {
        holds,
        asked: AtomicUsize::new(0),
    }
}

pub(crate) fn no_filter() -> WorklistFilter {
    serde_json::from_value(json!({"_type": "WORKLIST_FILTER"})).unwrap()
}

async fn page<K: Readable, R: Recheck>(
    stores: &Stores,
    reads: &K,
    recheck: &R,
    roles: &[DvCodedText],
    (offset, limit): (usize, usize),
) -> Page {
    let me = PartyProxy::PartySelf(PartySelf { external_ref: None });
    worklist::query(
        stores.application.pool(),
        reads,
        recheck,
        Query {
            filter: &no_filter(),
            viewer: Viewer { party: &me, roles },
            offset,
            limit,
            subject: "worklist-caller",
            kek: &kek(),
        },
    )
    .await
    .unwrap()
}

fn executions(page: &Page) -> Vec<String> {
    page.entries
        .iter()
        .map(|entry| entry.work_plan_execution.value().to_owned())
        .collect()
}

#[tokio::test]
async fn a_task_whose_ehr_the_caller_does_not_read_leaves_no_trace_in_counts_or_pages() {
    if !admitted("a_task_whose_ehr_the_caller_does_not_read_leaves_no_trace_in_counts_or_pages") {
        return;
    }
    let (stores, key_ids) = case().await;
    let reads = Reads {
        pool: stores.application.pool(),
        allowed: BTreeSet::from([key_ids[0], key_ids[2]]),
        asked: AtomicUsize::new(0),
    };
    let recheck = answers(true);
    let roles = [nurse_role()];
    let all = page(&stores, &reads, &recheck, &roles, (0, 10)).await;
    assert_eq!(2, all.total, "the unread EHR's task is not counted");
    let mut seen = executions(&all);
    seen.sort();
    assert_eq!(
        vec![execution_of(0).to_string(), execution_of(2).to_string()],
        seen
    );
    let first = page(&stores, &reads, &recheck, &roles, (0, 1)).await;
    let second = page(&stores, &reads, &recheck, &roles, (1, 1)).await;
    let past = page(&stores, &reads, &recheck, &roles, (2, 1)).await;
    assert_eq!((2, 2, 2), (first.total, second.total, past.total));
    assert_eq!(
        executions(&all),
        [executions(&first), executions(&second)].concat(),
        "the pages are the list in its order"
    );
    assert_eq!(
        Vec::<String>::new(),
        executions(&past),
        "no page reveals a third task"
    );
    assert_eq!(
        12,
        reads.asked.load(Ordering::SeqCst),
        "each query asks about every EHR with an open task, once"
    );

    let everything = Reads {
        pool: stores.application.pool(),
        allowed: key_ids.iter().copied().collect(),
        asked: AtomicUsize::new(0),
    };
    assert_eq!(
        3,
        page(&stores, &everything, &recheck, &roles, (0, 10))
            .await
            .total
    );
}

#[tokio::test]
async fn a_caller_with_no_role_the_performer_names_and_no_claim_sees_nothing() {
    if !admitted("a_caller_with_no_role_the_performer_names_and_no_claim_sees_nothing") {
        return;
    }
    let (stores, key_ids) = case().await;
    let reads = Reads {
        pool: stores.application.pool(),
        allowed: key_ids.iter().copied().collect(),
        asked: AtomicUsize::new(0),
    };
    let none = page(&stores, &reads, &answers(true), &[], (0, 10)).await;
    assert_eq!(0, none.total);
    assert_eq!(Vec::<String>::new(), executions(&none));
}

/// Stores a pending proposal on the task of `execution` with `basis`.
async fn propose(stores: &Stores, execution: Uuid, key_id: Uuid, basis: Option<Vec<&str>>) {
    let key = subject::key_by_id(stores.application.pool(), key_id, &kek())
        .await
        .unwrap()
        .unwrap();
    let task: Uuid = sqlx::query_scalar(
        "SELECT item_execution_id FROM item_execution WHERE execution_id = $1 AND item_id = 't1'",
    )
    .bind(execution)
    .fetch_one(stores.application.pool())
    .await
    .unwrap();
    let uid = "7d1e0f3a-8c52-4b8e-9a7d-1f2e3c4b5a60";
    let proposal: Proposal = serde_json::from_value(json!({
        "_type": "PROPOSAL",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid},
        "work_plan_execution": {"_type": "HIER_OBJECT_ID", "value": execution.to_string()},
        "target": {"_type": "HIER_OBJECT_ID", "value": task.to_string()},
        "kind": "start",
        "transition": "commence",
        "state": "pending",
        "created_time": {"_type": "Iso8601_date_time", "value": "2026-12-11T09:40:00Z"}
    }))
    .unwrap();
    let mut proposal = proposal;
    proposal.basis = basis.map(|names| names.into_iter().map(str::to_owned).collect());
    let event: ExecutionEvent = serde_json::from_value(json!({
        "_type": "STRUCTURE_EVENT",
        "sequence": 0,
        "time": {"_type": "Iso8601_date_time", "value": "2026-12-11T09:40:00Z"},
        "source": "system",
        "kind": "proposal_made",
        "record": {"_type": "HIER_OBJECT_ID", "value": uid}
    }))
    .unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    moves::propose(
        &mut tx,
        execution,
        &proposal,
        recording(&key),
        vec![Pending::new(event).unwrap()],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_background_proposal_is_offered_only_after_its_re_check_under_the_caller_s_token() {
    if !admitted(
        "a_background_proposal_is_offered_only_after_its_re_check_under_the_caller_s_token",
    ) {
        return;
    }
    let (stores, key_ids) = case().await;
    propose(&stores, execution_of(0), key_ids[0], Some(vec!["lactate"])).await;
    let reads = Reads {
        pool: stores.application.pool(),
        allowed: key_ids.iter().copied().collect(),
        asked: AtomicUsize::new(0),
    };
    let roles = [nurse_role()];
    let failing = answers(false);
    let refused = page(&stores, &reads, &failing, &roles, (0, 10)).await;
    assert_eq!(1, failing.asked.load(Ordering::SeqCst));
    assert_eq!(3, refused.total, "a failed re-check changes no count");
    assert!(
        refused
            .entries
            .iter()
            .all(|entry| entry.pending_proposal.is_none()),
        "the proposal is withheld from the caller"
    );
    let passing = answers(true);
    let offered = page(&stores, &reads, &passing, &roles, (0, 10)).await;
    assert_eq!(3, offered.total);
    assert_eq!(
        executions(&refused),
        executions(&offered),
        "a failed re-check changes no order"
    );
    assert_eq!(
        1,
        offered
            .entries
            .iter()
            .filter(|entry| entry.pending_proposal.is_some())
            .count()
    );
}

#[tokio::test]
async fn a_proposal_on_workflow_data_alone_needs_no_re_check() {
    if !admitted("a_proposal_on_workflow_data_alone_needs_no_re_check") {
        return;
    }
    let (stores, key_ids) = case().await;
    propose(&stores, execution_of(2), key_ids[2], None).await;
    let reads = Reads {
        pool: stores.application.pool(),
        allowed: key_ids.iter().copied().collect(),
        asked: AtomicUsize::new(0),
    };
    let recheck = answers(false);
    let offered = page(&stores, &reads, &recheck, &[nurse_role()], (0, 10)).await;
    assert_eq!(0, recheck.asked.load(Ordering::SeqCst));
    assert_eq!(
        1,
        offered
            .entries
            .iter()
            .filter(|entry| entry.pending_proposal.is_some())
            .count()
    );
}

#[tokio::test]
async fn the_probe_asks_the_cdr_under_the_caller_s_port_once_per_ehr() {
    if !admitted("the_probe_asks_the_cdr_under_the_caller_s_port_once_per_ehr") {
        return;
    }
    let (stores, key_ids) = case().await;
    let server = wiremock::MockServer::start().await;
    for (index, ehr) in EHRS.iter().enumerate() {
        let status = if index == 1 { 404 } else { 200 };
        let body = format!(
            r#"{{"system_id":{{"value":"9624982A-9F42-41A5-9318-AE13D5F5031F"}},"ehr_id":{{"value":"{ehr}"}},"ehr_status":{{"id":{{"_type":"OBJECT_VERSION_ID","value":"8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1"}},"namespace":"local","type":"EHR_STATUS"}},"ehr_access":{{"id":{{"_type":"OBJECT_VERSION_ID","value":"59a8d0ac-140e-4feb-b2d6-af99f8e68af8::cdr.example::1"}},"namespace":"local","type":"EHR_ACCESS"}},"time_created":{{"value":"2026-12-11T09:00:00+01:00"}}}}"#
        );
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(format!("/ehr/{ehr}")))
            .respond_with(
                wiremock::ResponseTemplate::new(status).set_body_raw(body, "application/json"),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let config = ferrotask_cdr::adapter::Config::new(
        ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap(),
    );
    let url = url::Url::parse(&server.uri()).unwrap();
    let cdr = ferrotask_cdr::adapter::ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        openehr_its::rest::client::Credentials::bearer("caller-token"),
    )
    .unwrap();
    let kek = kek();
    let probe = worklist::CdrReadable {
        pool: stores.application.pool(),
        kek: &kek,
        cdr: &cdr,
    };
    let read = probe
        .readable(key_ids.iter().copied().collect())
        .await
        .unwrap();
    assert_eq!(
        BTreeSet::from([key_ids[0], key_ids[2]]),
        read.keys().copied().collect::<BTreeSet<_>>(),
        "an EHR the caller's token does not read answers 404 and is left out"
    );
    server.verify().await;
}

/// The probe of a caller whose token reads every EHR, opening the keys in
/// one statement as [`worklist::CdrReadable`] does.
struct ReadsAll<'a> {
    pool: &'a sqlx::PgPool,
}

impl Readable for ReadsAll<'_> {
    type Error = ProbeFailed;

    async fn readable(
        &self,
        key_ids: BTreeSet<Uuid>,
    ) -> Result<BTreeMap<Uuid, SubjectKey>, Self::Error> {
        let key_ids: Vec<Uuid> = key_ids.into_iter().collect();
        Ok(subject::with_ehrs(self.pool, &key_ids, &kek())
            .await
            .map_err(ProbeFailed)?
            .into_iter()
            .map(|(key, _ehr)| (key.key_id(), key))
            .collect())
    }
}

#[tokio::test]
async fn a_worklist_call_runs_as_many_statements_at_any_number_of_executions() {
    if !admitted("a_worklist_call_runs_as_many_statements_at_any_number_of_executions") {
        return;
    }
    let stores = stores().await;
    approve(&stores).await;
    let reads = ReadsAll {
        pool: stores.application.pool(),
    };
    let recheck = answers(true);
    let roles = [nurse_role()];
    let mut counts = Vec::new();
    let mut seeded = 0;
    for size in [4, 24] {
        for index in seeded..size {
            execute(
                &stores.application,
                index,
                &format!("5c2e7b63-3d5e-4f90-8b2c-{index:012x}"),
            )
            .await;
        }
        seeded = size;
        statements::reset(stores.owner.pool()).await.unwrap();
        let found = page(&stores, &reads, &recheck, &roles, (0, 20)).await;
        counts.push(
            statements::count(stores.owner.pool(), "task_app")
                .await
                .unwrap(),
        );
        assert_eq!((size, size.min(20)), (found.total, found.entries.len()));
    }
    assert_eq!(
        counts[0], counts[1],
        "a worklist call runs the same statements at 4 and 24 executions: {counts:?}"
    );
    statements::within("worklist_query", counts[1]).unwrap();
}

/// Seeds the executions `from..to`, 16 at a time, each for an EHR of its own.
async fn executed(application: &Store, from: usize, to: usize) {
    let mut running = tokio::task::JoinSet::new();
    for index in from..to {
        if running.len() >= 16 {
            running.join_next().await.unwrap().unwrap();
        }
        let application = application.clone();
        running.spawn(async move {
            execute(
                &application,
                index,
                &format!("6d3f8c74-4e6f-4a01-9c3d-{index:012x}"),
            )
            .await
        });
    }
    while let Some(done) = running.join_next().await {
        done.unwrap();
    }
}

// NOTE: docs/architecture.md section 16 (#97, #812): a page of 20 runs the same statements at 1,000, 10,000 and 50,000 executions, and its p99 stays under 200 ms at 50,000.
#[tokio::test]
async fn a_page_of_20_stays_within_200_ms_at_p99_at_50_000_executions() {
    if !admitted("a_page_of_20_stays_within_200_ms_at_p99_at_50_000_executions") || !timed_enabled()
    {
        return;
    }
    let stores = stores().await;
    approve(&stores).await;
    let reads = ReadsAll {
        pool: stores.application.pool(),
    };
    let recheck = answers(true);
    let roles = [nurse_role()];
    let mut counts = Vec::new();
    let mut seeded = 0;
    for size in [1_000, 10_000, 50_000] {
        executed(&stores.application, seeded, size).await;
        seeded = size;
        page(&stores, &reads, &recheck, &roles, (0, 20)).await;
        statements::reset(stores.owner.pool()).await.unwrap();
        page(&stores, &reads, &recheck, &roles, (0, 20)).await;
        counts.push(
            statements::count(stores.owner.pool(), "task_app")
                .await
                .unwrap(),
        );
        let mut took = Vec::with_capacity(P99_SAMPLES);
        for _ in 0..P99_SAMPLES {
            let started = std::time::Instant::now();
            let found = page(&stores, &reads, &recheck, &roles, (0, 20)).await;
            took.push(started.elapsed());
            assert_eq!((size, 20), (found.total, found.entries.len()));
        }
        let p99 = p99(&took).unwrap();
        eprintln!(
            "worklist executions={size} p99={p99:?} statements={}",
            counts[counts.len() - 1]
        );
        if size == 50_000 {
            assert!(
                p99 < std::time::Duration::from_millis(200),
                "p99 {p99:?} at 50,000 executions over the 200 ms budget"
            );
        }
    }
    assert!(
        counts.iter().all(|counted| *counted == counts[0]),
        "a page runs the same statements at 1,000, 10,000 and 50,000 executions: {counts:?}"
    );
    statements::within("worklist_query", counts[0]).unwrap();
}
