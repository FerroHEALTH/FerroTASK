// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `query_worklist` under the caller's own access against the store
//! (`docs/architecture.md` sections 7.7 and 11.3): a caller confined to one
//! EHR's compartment sees only that EHR's tasks, and another EHR's task
//! changes no count, page or order; a task is offered by role or
//! ownership; and a pending proposal resting on patient data is offered
//! only once its re-check under the caller's token holds. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::history::Pending;
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_engine::worklist::Viewer;
use ferrotask_server::worklist::reads::Readable;
use ferrotask_server::worklist::{self, Compartment, Continuation, Page, Query, Recheck};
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

/// The content hash of the work plan definition `plan`.
pub(crate) fn definition(plan: &WorkPlan) -> [u8; 32] {
    crate::deploy_e2e::content_hash(&serde_json::to_vec(plan).unwrap())
}

/// The instant the executions of a case are created and activated at.
pub(crate) const AT: &str = "2026-12-11T09:30:00Z";

/// The EHRs of the three executions.
pub(crate) const EHRS: [&str; 3] = [
    "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a61",
    "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a62",
    "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a63",
];

pub(crate) fn execution_of(index: usize) -> Uuid {
    Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d700 + u128::try_from(index).unwrap())
}

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn nurse_role() -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT", "value": "nurse",
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "nurse"}
    }))
    .unwrap()
}

/// A plan of one task `t1` a nurse performs.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn work_plan() -> WorkPlan {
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
pub(crate) async fn case() -> (Stores, Vec<Uuid>) {
    let stores = stores().await;
    let plan = work_plan();
    approve(&stores, &plan).await;
    let mut key_ids = Vec::new();
    for (index, ehr) in EHRS.iter().enumerate() {
        key_ids.push(execute(&stores.application, (&plan, AT), index, ehr).await);
    }
    (stores, key_ids)
}

/// Uploads and approves the definition `plan`.
pub(crate) async fn approve(stores: &Stores, plan: &WorkPlan) {
    let definition = hex::encode(definition(plan));
    let canonical = hex::encode(serde_json::to_vec(plan).unwrap());
    let declared = plan.definition_id.value.replace('\'', "''");
    run(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{definition}', 'hex'), 'tp', '{declared}', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{definition}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
        ),
    )
    .await;
}

/// Creates and activates the execution [`execution_of`] `index` of `plan`
/// for `ehr` at `at`, returning the EHR's key id.
pub(crate) async fn execute(
    application: &Store,
    (plan, at): (&WorkPlan, &str),
    index: usize,
    ehr: &str,
) -> Uuid {
    let definition = hex::encode(definition(plan));
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: at.to_owned(),
    };
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let no_parameters: [Supplied; 0] = [];
    let key = subject::key_for(application.pool(), ehr, &lookup(), &kek())
        .await
        .unwrap();
    executor::create(
        application.pool(),
        &Create {
            definition: plan,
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
        plan,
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

pub(crate) fn answers(holds: bool) -> Answers {
    Answers {
        holds,
        asked: AtomicUsize::new(0),
    }
}

/// The probe of a caller whose token reads every EHR.
pub(crate) struct ReadsAll;

impl Readable for ReadsAll {
    type Error = Infallible;

    fn reads(
        &self,
        ehrs: BTreeSet<String>,
    ) -> impl Future<Output = Result<BTreeSet<String>, Self::Error>> + Send {
        std::future::ready(Ok(ehrs))
    }
}

/// The probe of a caller whose token reads every EHR but those of
/// `refused`, counting the EHRs it was asked about.
pub(crate) struct Reads {
    pub(crate) refused: BTreeSet<String>,
    pub(crate) asked: AtomicUsize,
}

impl Readable for Reads {
    type Error = Infallible;

    fn reads(
        &self,
        ehrs: BTreeSet<String>,
    ) -> impl Future<Output = Result<BTreeSet<String>, Self::Error>> + Send {
        self.asked.fetch_add(ehrs.len(), Ordering::SeqCst);
        std::future::ready(Ok(ehrs.difference(&self.refused).cloned().collect()))
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) fn no_filter() -> WorklistFilter {
    serde_json::from_value(json!({"_type": "WORKLIST_FILTER"})).unwrap()
}

/// The page `(from, limit)` of the worklist of a caller holding `roles`
/// in `compartment` whose token reads what `readable` says, counted when
/// `count`.
pub(crate) async fn read_by<K: Readable, R: Recheck>(
    stores: &Stores,
    readable: &K,
    (compartment, count): (Compartment<'_>, bool),
    recheck: &R,
    roles: &[DvCodedText],
    (from, limit): (Option<Continuation>, usize),
) -> Page {
    let me = PartyProxy::PartySelf(PartySelf { external_ref: None });
    worklist::query(
        stores.application.pool(),
        readable,
        recheck,
        Query {
            filter: &no_filter(),
            viewer: Viewer { party: &me, roles },
            from,
            limit,
            subject: "worklist-caller",
            kek: &kek(),
            compartment,
            count,
        },
    )
    .await
    .unwrap()
}

/// The page `(from, limit)` of a caller holding `roles` in
/// `compartment` whose token reads every EHR, counted when `count`.
async fn query<R: Recheck>(
    stores: &Stores,
    asked: (Compartment<'_>, bool),
    recheck: &R,
    roles: &[DvCodedText],
    window: (Option<Continuation>, usize),
) -> Page {
    read_by(stores, &ReadsAll, asked, recheck, roles, window).await
}

/// The counted page `(from, limit)` of a caller holding `roles` who is
/// confined to no EHR.
async fn page<R: Recheck>(
    stores: &Stores,
    recheck: &R,
    roles: &[DvCodedText],
    window: (Option<Continuation>, usize),
) -> Page {
    query(stores, (Compartment::Every, true), recheck, roles, window).await
}

/// The first page of 20 of a caller holding `roles` who is confined to no
/// EHR, uncounted, as a worklist call answers by default.
async fn listed<R: Recheck>(stores: &Stores, recheck: &R, roles: &[DvCodedText]) -> Page {
    query(
        stores,
        (Compartment::Every, false),
        recheck,
        roles,
        (None, 20),
    )
    .await
}

/// The total of a counted page.
pub(crate) fn total(page: &Page) -> usize {
    page.total.expect("a counted page carries its total")
}

pub(crate) fn executions(page: &Page) -> Vec<String> {
    page.entries
        .iter()
        .map(|entry| entry.work_plan_execution.value().to_owned())
        .collect()
}

#[tokio::test]
async fn a_compartment_holds_the_worklist_to_its_ehr_and_another_ehr_leaves_no_trace() {
    if !admitted("a_compartment_holds_the_worklist_to_its_ehr_and_another_ehr_leaves_no_trace") {
        return;
    }
    let (stores, _key_ids) = case().await;
    let recheck = answers(true);
    let roles = [nurse_role()];
    let all = page(&stores, &recheck, &roles, (None, 10)).await;
    assert_eq!(3, total(&all));
    let mut pages = Vec::new();
    let mut from = None;
    for read in 1..=4 {
        let one = page(&stores, &recheck, &roles, (from, 1)).await;
        assert_eq!(3, total(&one), "every page counts the same tasks");
        pages.extend(executions(&one));
        from = one.next;
        if from.is_none() {
            break;
        }
        assert!(read < 4, "the continuation ends");
    }
    assert_eq!(
        executions(&all),
        pages,
        "the pages are the list in its order"
    );

    let indexes = lookup().indexes(EHRS[1]);
    let own = query(
        &stores,
        (Compartment::Ehr(Some(&indexes)), true),
        &recheck,
        &roles,
        (None, 10),
    )
    .await;
    assert_eq!(1, total(&own), "another EHR's tasks are not counted");
    assert_eq!(vec![execution_of(1).to_string()], executions(&own));
    let one = query(
        &stores,
        (Compartment::Ehr(Some(&indexes)), true),
        &recheck,
        &roles,
        (None, 1),
    )
    .await;
    assert!(one.next.is_some(), "a full page names its continuation");
    let past = query(
        &stores,
        (Compartment::Ehr(Some(&indexes)), true),
        &recheck,
        &roles,
        (one.next, 1),
    )
    .await;
    assert_eq!(
        (1, Vec::<String>::new()),
        (total(&past), executions(&past)),
        "no page reveals another EHR's task"
    );
    let stranger = lookup().indexes("3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a69");
    let unknown = query(
        &stores,
        (Compartment::Ehr(Some(&stranger)), true),
        &recheck,
        &roles,
        (None, 10),
    )
    .await;
    let none = query(
        &stores,
        (Compartment::Ehr(None), true),
        &recheck,
        &roles,
        (None, 10),
    )
    .await;
    assert_eq!(
        (0, 0, true, true),
        (
            total(&unknown),
            total(&none),
            unknown.entries.is_empty(),
            none.entries.is_empty()
        ),
        "an EHR with no task and a token with no EHR see nothing"
    );
}

#[tokio::test]
async fn a_caller_with_no_role_the_performer_names_and_no_claim_sees_nothing() {
    if !admitted("a_caller_with_no_role_the_performer_names_and_no_claim_sees_nothing") {
        return;
    }
    let (stores, _key_ids) = case().await;
    let none = page(&stores, &answers(true), &[], (None, 10)).await;
    assert_eq!(0, total(&none));
    assert_eq!(Vec::<String>::new(), executions(&none));
}

/// Stores a pending proposal on the task of `execution` with `basis`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
        "source": "assess/start",
        "transition": "commence",
        "state": "pending",
        "created_time": {"_type": "Iso8601_date_time", "value": "2026-12-11T09:40:00Z"}
    }))
    .unwrap();
    let mut proposal = proposal;
    proposal.basis = basis.map(|names| names.into_iter().map(str::to_owned).collect());
    let event: ExecutionEvent = serde_json::from_value(json!({
        "_type": "RECORD_EVENT",
        "sequence": 0,
        "time": {"_type": "Iso8601_date_time", "value": "2026-12-11T09:40:00Z"},
        "source": "system",
        "target": {"_type": "HIER_OBJECT_ID", "value": uid},
        "change": serde_json::to_value(&proposal).unwrap()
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
    let roles = [nurse_role()];
    let failing = answers(false);
    let refused = page(&stores, &failing, &roles, (None, 10)).await;
    assert_eq!(1, failing.asked.load(Ordering::SeqCst));
    assert_eq!(3, total(&refused), "a failed re-check changes no count");
    assert!(
        refused
            .entries
            .iter()
            .all(|entry| entry.pending_proposal.is_none()),
        "the proposal is withheld from the caller"
    );
    let passing = answers(true);
    let offered = page(&stores, &passing, &roles, (None, 10)).await;
    assert_eq!(3, total(&offered));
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
    let recheck = answers(false);
    let offered = page(&stores, &recheck, &[nurse_role()], (None, 10)).await;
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
async fn a_worklist_call_runs_as_many_statements_at_any_number_of_executions() {
    if !admitted("a_worklist_call_runs_as_many_statements_at_any_number_of_executions") {
        return;
    }
    let stores = stores().await;
    let plan = work_plan();
    approve(&stores, &plan).await;
    let recheck = answers(true);
    let roles = [nurse_role()];
    let mut counts = Vec::new();
    let mut seeded = 0;
    for size in [4, 24] {
        for index in seeded..size {
            execute(
                &stores.application,
                (&plan, AT),
                index,
                &format!("5c2e7b63-3d5e-4f90-8b2c-{index:012x}"),
            )
            .await;
        }
        seeded = size;
        statements::reset(stores.owner.pool()).await.unwrap();
        let found = listed(&stores, &recheck, &roles).await;
        counts.push(
            statements::count(stores.owner.pool(), "task_app")
                .await
                .unwrap(),
        );
        assert_eq!((None, size.min(20)), (found.total, found.entries.len()));
        let counted = page(&stores, &recheck, &roles, (None, 20)).await;
        assert_eq!(size, total(&counted));
    }
    assert_eq!(
        counts[0], counts[1],
        "a worklist call runs the same statements at 4 and 24 executions: {counts:?}"
    );
    statements::within("worklist_query", counts[1]).unwrap();
}

/// Seeds the executions `from..to`, 16 at a time, each for an EHR of its own.
pub(crate) async fn executed(application: &Store, from: usize, to: usize) {
    let mut running = tokio::task::JoinSet::new();
    for index in from..to {
        if running.len() >= 16 {
            running.join_next().await.unwrap().unwrap();
        }
        let application = application.clone();
        running.spawn(async move {
            execute(
                &application,
                (&work_plan(), AT),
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
    let plan = work_plan();
    approve(&stores, &plan).await;
    let recheck = answers(true);
    let roles = [nurse_role()];
    let mut counts = Vec::new();
    let mut seeded = 0;
    for size in [1_000, 10_000, 50_000] {
        executed(&stores.application, seeded, size).await;
        seeded = size;
        assert_eq!(
            size,
            total(&page(&stores, &recheck, &roles, (None, 20)).await)
        );
        statements::reset(stores.owner.pool()).await.unwrap();
        listed(&stores, &recheck, &roles).await;
        counts.push(
            statements::count(stores.owner.pool(), "task_app")
                .await
                .unwrap(),
        );
        let mut took = Vec::with_capacity(P99_SAMPLES);
        for _ in 0..P99_SAMPLES {
            let started = std::time::Instant::now();
            let found = listed(&stores, &recheck, &roles).await;
            took.push(started.elapsed());
            assert_eq!((None, 20), (found.total, found.entries.len()));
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
            deep_page_within_a_tenth(&stores, &recheck, &roles, p99).await;
        }
    }
    assert!(
        counts.iter().all(|counted| *counted == counts[0]),
        "a page runs the same statements at 1,000, 10,000 and 50,000 executions: {counts:?}"
    );
    statements::within("worklist_query", counts[0]).unwrap();
}

// NOTE: #946: a page walks the order index from its continuation, so the p99 of page 10 at 50,000 executions stays within 10% of page 1's `first`.
async fn deep_page_within_a_tenth<R: Recheck>(
    stores: &Stores,
    recheck: &R,
    roles: &[DvCodedText],
    first: std::time::Duration,
) {
    let window = |from| (from, 20);
    let mut from = None;
    for _ in 1..10 {
        from = query(
            stores,
            (Compartment::Every, false),
            recheck,
            roles,
            window(from),
        )
        .await
        .next;
        assert!(from.is_some(), "50,000 executions fill ten pages");
    }
    let mut took = Vec::with_capacity(P99_SAMPLES);
    for _ in 0..P99_SAMPLES {
        let started = std::time::Instant::now();
        let found = query(
            stores,
            (Compartment::Every, false),
            recheck,
            roles,
            window(from),
        )
        .await;
        took.push(started.elapsed());
        assert_eq!((180, 20), (found.offset, found.entries.len()));
    }
    let tenth = p99(&took).unwrap();
    eprintln!("worklist page 10 p99={tenth:?} page 1 p99={first:?}");
    assert!(
        tenth.as_secs_f64() <= first.as_secs_f64() * 1.10,
        "page 10's p99 {tenth:?} is over page 1's {first:?} by more than 10%"
    );
}
