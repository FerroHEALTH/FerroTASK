// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The first page of 20 of the execution listing costs the same at 200
//! executions as at 50,000 (#1023).

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_operator_api::sort::{ExecutionKey, Key as _};
use ferrotask_store::deployment::{Deployed, DeploymentId};
use ferrotask_store::execution;
use ferrotask_store::executor;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;
use uuid::Uuid;

use crate::support::{admitted, bytea, login_as, migrated, run};

/// The executions created and activated through the executor.
const SEEDED: u128 = 200;

/// The executions at the reference load, the rest added as rows after the
/// seeded ones.
const LOAD: i64 = 50_000;

/// The page the listing answers.
const PAGE: usize = 20;

/// The most statements one page of 20 may run (1 measured; one statement
/// per execution and the whole table before).
const STATEMENTS: i64 = 1;

/// The most allocations one page of 20 may make (412 measured).
const ALLOCATIONS: u64 = 500;

/// The plan every execution runs: one task.
#[expect(
    clippy::disallowed_types,
    reason = "the case's plan is a canonical JSON fixture"
)]
fn plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.listing.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "listing"},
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
                    "name": {"_type": "DV_TEXT", "value": "t1"}, "required": true
                }]
            }
        }]
    }))
    .unwrap()
}

/// A deployment of the artefact whose content hash is the hexadecimal
/// `hash`, at its first version, as the `deployment` table holds it.
async fn deployed(store: &Store, hash: &str) -> Deployed {
    let id: String = sqlx::query_scalar(
        "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
         VALUES (gen_random_uuid(), 1, decode($1, 'hex'), $2::jsonb, 'deployer', decode(repeat('dd', 32), 'hex')) \
         RETURNING deployment_id::text",
    )
    .bind(hash)
    .bind(
        r#"{"_type": "DEPLOYMENT", "definition": "plan", "data_category": {"terminology_id": "local", "code_string": "default"}}"#,
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    Deployed {
        deployment: DeploymentId::new(id),
        version: 1,
    }
}
/// Uploads and approves `plan`, and returns its hash in hexadecimal.
async fn approved(owner: &Store, plan: &WorkPlan) -> String {
    let canonical = bytea(&serde_json::to_vec(plan).unwrap());
    run(
        owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256({canonical}), 'tp', 'plan', '1.0.0', {canonical}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (sha256({canonical}), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
        ),
    )
    .await
    .unwrap();
    let hash: Vec<u8> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT sha256({canonical})")))
            .fetch_one(owner.pool())
            .await
            .unwrap();
    hex::encode(hash)
}

/// Creates and activates execution `n` of `plan` under `key`.
async fn execute(
    store: &Store,
    (plan, hash, deployment): (&WorkPlan, &str, &Deployed),
    key: &SubjectKey,
    n: u128,
) {
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    };
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let recording = || Recording {
        subject: Some(key),
        service: None,
        keyring: None,
    };
    let none: [Supplied; 0] = [];
    let id = Uuid::from_u128(0x0a00 + n);
    executor::create(
        store.pool(),
        &Create {
            definition: plan,
            content_hash: hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &PartyProxy::PartySelf(PartySelf { external_ref: None }),
            ehr_id: Some(HierObjectId::new("7d44b88c-4199-4bad-97dc-d78268e01398").unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &none,
            uid: id.into(),
            history_head: Uuid::nil().into(),
            act: act(),
        },
        deployment,
        recording(),
    )
    .await
    .unwrap();
    executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        id,
        None,
        plan,
        act(),
        recording(),
    )
    .await
    .unwrap();
}

/// The statements the application's role ran since the last reset.
async fn statements(owner: &Store) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(s.calls), 0)::bigint FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid WHERE r.rolname = 'ferrotask_application_login'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

/// Reads and opens the first page of 20, and returns its statements and
/// allocations.
async fn page((owner, store): (&Store, &Store), key: &SubjectKey) -> (i64, u64) {
    run(owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let before = dhat::HeapStats::get().total_blocks;
    let mut conn = store.pool().acquire().await.unwrap();
    let rows = execution::listing::listed(
        &mut conn,
        execution::listing::Selection::default(),
        ExecutionKey::DEFAULT,
        None,
        PAGE,
    )
    .await
    .unwrap();
    drop(conn);
    assert_eq!(PAGE, rows.len());
    for row in rows {
        row.open(Some(key)).unwrap();
    }
    let allocations = dhat::HeapStats::get().total_blocks - before;
    (statements(owner).await, allocations)
}

#[tokio::test]
async fn the_first_page_of_the_listing_costs_the_same_at_200_and_at_50_000_executions() {
    if !admitted("the_first_page_of_the_listing_costs_the_same_at_200_and_at_50_000_executions") {
        return;
    }
    let (postgres, owner) = migrated().await;
    run(&owner, "CREATE EXTENSION pg_stat_statements")
        .await
        .unwrap();
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let kek = Kek::new("kek-suite", &[0x4b; 32]).unwrap();
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap();
    let key = subject::key_for(store.pool(), "ehr-listing", &lookup, &kek)
        .await
        .unwrap();
    let plan = plan();
    let hash = approved(&owner, &plan).await;
    let deployment = deployed(&owner, &hash).await;
    for n in 0..SEEDED {
        execute(&store, (&plan, &hash, &deployment), &key, n).await;
    }
    let _profiler = dhat::Profiler::builder().testing().build();
    let small = page((&owner, &store), &key).await;
    run(
        &owner,
        format!(
            "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, key_id, record_sealed, seal_algorithm, created_at, deployment_id, deployment_version, data_category) \
             SELECT gen_random_uuid(), w.artefact_hash, w.subject_kind, w.status, w.key_id, w.record_sealed, w.seal_algorithm, \
                    clock_timestamp() + n * interval '1 millisecond', w.deployment_id, w.deployment_version, w.data_category \
             FROM (SELECT * FROM work_plan_execution LIMIT 1) w CROSS JOIN generate_series(1, {}) AS n; ANALYZE work_plan_execution",
            LOAD - i64::try_from(SEEDED).unwrap()
        ),
    )
    .await
    .unwrap();
    let large = page((&owner, &store), &key).await;
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT execution_id FROM work_plan_execution \
         ORDER BY created_at, execution_id LIMIT 20",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    eprintln!("a page of 20 at {SEEDED}: {small:?}; at {LOAD}: {large:?}; plan {plan:?}");
    assert!(
        plan.iter()
            .any(|line| line.contains("work_plan_execution_listing")),
        "the listing walks its index: {plan:?}"
    );
    assert!(
        large.0 <= STATEMENTS,
        "a page of 20 ran {} statements",
        large.0
    );
    assert_eq!(
        small.0, large.0,
        "the statements stay flat in the executions"
    );
    assert!(
        large.1 <= ALLOCATIONS,
        "a page of 20 made {} allocations",
        large.1
    );
    assert!(
        large.1 * 10 <= small.1 * 11,
        "the allocations stay flat in the executions: {small:?} then {large:?}"
    );
}
