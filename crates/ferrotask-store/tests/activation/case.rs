// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The activation case.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_store::deployment::{Deployed, DeploymentId};
use ferrotask_store::executor::{self, task::Transitioning};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_store::worklist::{self, Selection, Viewing};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::support::{self, admitted, bytea, login_as, migrated, run};

/// The most statements the activation of 64 tasks may run (1,132 measured).
const STATEMENTS: i64 = 1_250;

/// The most allocations the activation of 64 tasks may make (34,442
/// measured; 148,018 while the plan and the record set were cloned).
const ALLOCATIONS: u64 = 36_000;

/// The most allocations a commence and a finish of one task of the 64 may
/// make together (2,566 measured).
const TRANSITIONS: u64 = 3_200;

/// The most bytes those two transitions may allocate (680 KB measured).
const TRANSITION_BYTES: u64 = 800_000;

/// The tasks whose two transitions are measured; the least cost counts, as
/// work off the measured task (a pool's or a container's) only adds to it.
const TRANSITION_RUNS: usize = 3;

/// The most allocations a worklist page of 20 of the tasks may make (1,086
/// measured; 1,885 while each offering copied its definition).
const PAGE: u64 = 1_150;

/// How much more the activation of 64 tasks may cost than that of 16, in
/// tenths: 4x the tasks, so 50 allows a quarter over linear growth.
const GROWTH: u64 = 50;

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

fn caller() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartyIdentified(
            PartyIdentifiedData {
                external_ref: None,
                name: Some("nurse-a".to_owned()),
                identifiers: None,
            }
            .into(),
        ),
    }
}

/// The role every task asks for and the worklist's caller holds.
fn nurse() -> Value {
    json!({
        "_type": "DV_CODED_TEXT", "value": "nurse",
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "nurse"}
    })
}

fn task(id: &str) -> Value {
    json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true,
        "performer": {"_type": "PERFORMER_SPEC", "roles": [nurse()]}
    })
}

/// A work plan of one plan whose body is a parallel group of `size` tasks.
fn fan_out(size: usize) -> WorkPlan {
    let members: Vec<Value> = (0..size).map(|n| task(&format!("t{n}"))).collect();
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": format!("org.example.hospital::openEHR-PROC-WORK_PLAN.fan_{size}.v1.0.0")
        },
        "name": {"_type": "DV_TEXT", "value": "fan out"},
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
                "ordering": "parallel",
                "join": "all",
                "members": members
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
/// Uploads and approves `plan` under its SHA-256, and returns the hash.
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

/// What one operation cost.
#[derive(Debug, Clone, Copy)]
struct Cost {
    statements: i64,
    allocations: u64,
    bytes: u64,
}

impl Cost {
    /// The most statements and the least heap of `self` and `other`.
    fn least(self, other: Self) -> Self {
        Self {
            statements: self.statements.max(other.statements),
            allocations: self.allocations.min(other.allocations),
            bytes: self.bytes.min(other.bytes),
        }
    }
}

/// The heap counters now.
fn heap() -> (u64, u64) {
    let stats = dhat::HeapStats::get();
    (stats.total_blocks, stats.total_bytes)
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

/// Creates the execution `id` of a parallel group of `size` tasks, then
/// activates it and returns what the activation cost.
async fn activation(
    (owner, store): (&Store, &Store),
    size: usize,
    (id, key): (Uuid, &SubjectKey),
) -> Cost {
    let plan = fan_out(size);
    let hash = approved(owner, &plan).await;
    let (caller, at) = (caller(), at());
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let recording = || Recording {
        subject: Some(key),
        service: Some(support::SERVICE),
        keyring: None,
    };
    let none: [Supplied; 0] = [];
    executor::create(
        store.pool(),
        &Create {
            definition: &plan,
            content_hash: &hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &subject,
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
        &deployed(store, &hash).await,
        recording(),
    )
    .await
    .unwrap();
    run(owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let before = heap();
    executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        id,
        None,
        &plan,
        act(),
        recording(),
    )
    .await
    .unwrap();
    let after = heap();
    Cost {
        statements: statements(owner).await,
        allocations: after.0 - before.0,
        bytes: after.1 - before.1,
    }
}

/// Reads the first worklist page of 20 open tasks a nurse sees, and
/// returns what it cost.
async fn page((owner, store): (&Store, &Store), kek: &Kek) -> Cost {
    const OPEN: [TaskState; 3] = [
        TaskState::Available,
        TaskState::Underway,
        TaskState::Suspended,
    ];
    let definitions = worklist::definitions(store.pool(), &OPEN).await.unwrap();
    let filter: WorklistFilter =
        serde_json::from_value(json!({"_type": "WORKLIST_FILTER"})).unwrap();
    let viewing = Viewing::new(
        kek,
        &caller().actor,
        &[serde_json::from_value(nurse()).unwrap()],
    )
    .unwrap();
    run(owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let before = heap();
    let read = worklist::page(
        store.pool(),
        &definitions,
        &Selection {
            filter: &filter,
            states: &OPEN,
            viewing: &viewing,
            kek,
            compartment: None,
            after: None,
            limit: 20,
            count: false,
        },
    )
    .await
    .unwrap();
    let after = heap();
    assert_eq!(
        20,
        read.order.len(),
        "the page is full: {} tasks",
        read.order.len()
    );
    Cost {
        statements: statements(owner).await,
        allocations: after.0 - before.0,
        bytes: after.1 - before.1,
    }
}

/// Commences and finishes the first available task of the execution `id`
/// of `plan` and returns what the two transitions cost.
async fn transitions(
    (owner, store): (&Store, &Store),
    plan: &WorkPlan,
    (id, key): (Uuid, &SubjectKey),
) -> Cost {
    let task: Uuid = sqlx::query_scalar(
        "SELECT item_execution_id FROM item_execution \
         WHERE execution_id = $1 AND NOT is_group AND state = 'available' \
         ORDER BY item_execution_id LIMIT 1",
    )
    .bind(id)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    let (caller, at) = (caller(), at());
    run(owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let before = heap();
    for verb in [TaskTransition::Commence, TaskTransition::Finish] {
        let expected: i64 = sqlx::query_scalar(
            "SELECT row_version FROM item_execution WHERE item_execution_id = $1",
        )
        .bind(task)
        .fetch_one(owner.pool())
        .await
        .unwrap();
        executor::task::transition(
            store.pool(),
            &FixtureCdr::default(),
            Transitioning {
                task,
                expected,
                verb: &verb,
                definition: plan,
                task_definitions: &[],
                entries: Vec::new(),
                rights: ferrotask_engine::perform::Rights::default(),
                comment: None,
                act: Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
            },
            Recording {
                subject: Some(key),
                service: Some(support::SERVICE),
                keyring: None,
            },
        )
        .await
        .unwrap();
    }
    let after = heap();
    Cost {
        statements: statements(owner).await,
        allocations: after.0 - before.0,
        bytes: after.1 - before.1,
    }
}

#[tokio::test]
async fn an_activation_of_64_tasks_stays_under_its_bounds() {
    if !admitted("an_activation_of_64_tasks_stays_under_its_bounds") {
        return;
    }
    let (postgres, owner) = migrated().await;
    run(&owner, "CREATE EXTENSION pg_stat_statements")
        .await
        .unwrap();
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let kek = Kek::new("kek-suite", &[0x4b; 32]).unwrap();
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap();
    let key = subject::key_for(store.pool(), "ehr-activation", &lookup, &kek)
        .await
        .unwrap();
    let _profiler = dhat::Profiler::builder().testing().build();
    let small = activation((&owner, &store), 16, (Uuid::from_u128(0x0a16), &key)).await;
    let large = activation((&owner, &store), 64, (Uuid::from_u128(0x0a64), &key)).await;
    let plan = fan_out(64);
    let mut moved = None::<Cost>;
    for _ in 0..TRANSITION_RUNS {
        let cost = transitions((&owner, &store), &plan, (Uuid::from_u128(0x0a64), &key)).await;
        moved = Some(moved.map_or(cost, |least| least.least(cost)));
    }
    let moved = moved.unwrap();
    let listed = page((&owner, &store), &kek).await;
    eprintln!(
        "activation of 16: {small:?}; of 64: {large:?}; two transitions of 64: {moved:?}; \
         a worklist page of 20: {listed:?}"
    );
    assert!(
        listed.allocations <= PAGE,
        "a worklist page of 20 tasks made {} allocations",
        listed.allocations
    );
    assert!(
        moved.allocations <= TRANSITIONS,
        "a commence and a finish of one task of 64 made {} allocations",
        moved.allocations
    );
    assert!(
        moved.bytes <= TRANSITION_BYTES,
        "a commence and a finish of one task of 64 allocated {} bytes",
        moved.bytes
    );
    assert!(
        large.statements <= STATEMENTS,
        "64 tasks ran {} statements",
        large.statements
    );
    assert!(
        large.allocations <= ALLOCATIONS,
        "64 tasks made {} allocations",
        large.allocations
    );
    assert!(
        large.allocations * 10 <= small.allocations * GROWTH,
        "allocations grew from {small:?} to {large:?}"
    );
    assert!(
        u64::try_from(large.statements).unwrap() * 10
            <= u64::try_from(small.statements).unwrap() * GROWTH,
        "statements grew from {small:?} to {large:?}"
    );
}
