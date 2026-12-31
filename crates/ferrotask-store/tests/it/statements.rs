// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The statements one task transition runs stay flat as its execution
//! grows: a `commence` and a `finish` of one task in a parallel group with
//! 1, 16 and 64 other tasks, counted by `pg_stat_statements` for the
//! application's role. The count is the perf gate's measure; no
//! specification governs it: our own design. A warm read of an execution's
//! definitions finds them parsed and reads no canonical bytes. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrotask_engine::execution::{Act, Loaded};
use ferrotask_engine::phase::Create;
use ferrotask_store::executor::task::Transitioning;
use ferrotask_store::executor::{self};
use ferrotask_store::library;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timing;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use uuid::Uuid;

use crate::executor::{
    EXECUTION, activate, at, create, group, nurse, recording, refining, task, task_definition,
    work_plan,
};
use crate::records::EHR;
use crate::support::{admitted, bytea, login_as, migrated, run};

/// The most statements one transition may run, at any size.
const BOUND: i64 = 25;

/// The other tasks in the parallel group of the task that moves.
const OTHERS: [usize; 3] = [1, 16, 64];

/// A work plan of one parallel group of `size` tasks.
fn fan_out(size: usize) -> WorkPlan {
    let members: Vec<_> = (0..size).map(|n| task(&format!("t{n}"))).collect();
    work_plan(&group("body", "parallel", &members))
}

/// Uploads and approves `plan` under its SHA-256, and returns the hash.
async fn approved(owner: &Store, plan: &WorkPlan) -> String {
    let canonical = bytea(&serde_json::to_vec(plan).unwrap());
    run(
        owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256({canonical}), 'tp', 'plan', '1.0.0', {canonical}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) ON CONFLICT DO NOTHING; \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (sha256({canonical}), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[]) ON CONFLICT DO NOTHING"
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

/// Creates and activates the execution `id` of `plan`.
async fn started(store: &Store, plan: &WorkPlan, hash: &str, (id, key): (Uuid, &SubjectKey)) {
    let (caller, at) = (nurse(), at());
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    executor::create(
        store.pool(),
        &Create {
            definition: plan,
            content_hash: hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &subject,
            ehr_id: Some(HierObjectId::new(EHR).unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &[crate::executor::volume()],
            uid: id.into(),
            history_head: Uuid::nil().into(),
            act: act(),
        },
        &crate::records::deployed_hex(store, hash).await,
        recording(key),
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
        recording(key),
    )
    .await
    .unwrap();
}

/// Moves the first task of `execution` in `from` by `verb`, and returns
/// the statements the application's role ran for it, but for what a new
/// pooled connection runs on `pg_catalog`.
async fn counted(
    (owner, store): (&Store, &Store),
    plan: &WorkPlan,
    (execution, key): (Uuid, &SubjectKey),
    verb: &TaskTransition,
    from: &str,
) -> i64 {
    let (task, row_version): (Uuid, i64) = sqlx::query_as(
        "SELECT item_execution_id, row_version FROM item_execution \
         WHERE execution_id = $1 AND NOT is_group AND state = $2 \
         ORDER BY item_execution_id LIMIT 1",
    )
    .bind(execution)
    .bind(from)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    run(owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let (caller, at) = (nurse(), at());
    executor::task::transition(
        store.pool(),
        &FixtureCdr::default(),
        Transitioning {
            task,
            expected: row_version,
            verb,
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
        recording(key),
    )
    .await
    .unwrap();
    sqlx::query_scalar(
        "SELECT coalesce(sum(s.calls), 0)::bigint FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid WHERE r.rolname = 'ferrotask_application_login' \
         AND s.query NOT LIKE '%pg_catalog.%'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_transition_runs_as_many_statements_at_every_size() {
    if !admitted("a_transition_runs_as_many_statements_at_every_size") {
        return;
    }
    let (postgres, owner) = migrated().await;
    run(&owner, "CREATE EXTENSION pg_stat_statements")
        .await
        .unwrap();
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let mut ids = (0x0f10_u128..).map(Uuid::from_u128);
    for (verb, from) in [
        (TaskTransition::Commence, "available"),
        (TaskTransition::Finish, "underway"),
    ] {
        let mut counts = Vec::new();
        for others in OTHERS {
            let plan = fan_out(others + 1);
            let hash = approved(&owner, &plan).await;
            let execution = ids.next().unwrap();
            started(&store, &plan, &hash, (execution, &key)).await;
            if from == "underway" {
                counted(
                    (&owner, &store),
                    &plan,
                    (execution, &key),
                    &TaskTransition::Commence,
                    "available",
                )
                .await;
            }
            counts.push((
                others,
                counted((&owner, &store), &plan, (execution, &key), &verb, from).await,
            ));
        }
        let most = counts.iter().map(|(_, count)| *count).max().unwrap();
        let least = counts.iter().map(|(_, count)| *count).min().unwrap();
        assert!(most <= BOUND, "{verb:?} ran {counts:?} statements");
        assert!(
            (most - least) * 10 <= most,
            "{verb:?} ran {counts:?} statements"
        );
    }
}

#[tokio::test]
async fn a_warm_read_finds_its_definitions_parsed_and_reads_no_canonical_bytes() {
    if !admitted("a_warm_read_finds_its_definitions_parsed_and_reads_no_canonical_bytes") {
        return;
    }
    let (postgres, owner) = migrated().await;
    run(&owner, "CREATE EXTENSION pg_stat_statements")
        .await
        .unwrap();
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    task_definition(&store, "cached_check", "urgent").await;
    let key = crate::support::subject_key(&store).await;
    let plan = work_plan(&group(
        "body",
        "parallel",
        &[refining("checked", "cached_check"), task("bare")],
    ));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let mut conn = store.pool().acquire().await.unwrap();
    let named = ["org.example.ward::openEHR-PROC-TASK_DEFINITION.cached_check.v1.0.0".to_owned()];
    let first = library::task_definitions(&mut conn, &named).await.unwrap();
    run(&owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let again = library::task_definitions(&mut conn, &named).await.unwrap();
    let (_, plan_again) = library::work_plan_of(&mut conn, EXECUTION)
        .await
        .unwrap()
        .unwrap();
    let refined = timing::task_definitions(&mut conn, &[&*plan_again])
        .await
        .unwrap();
    let canonical_reads: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(s.calls), 0)::bigint FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid \
         WHERE r.rolname = 'ferrotask_application_login' AND s.query LIKE '%canonical FROM artefact%'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(0, canonical_reads, "a warm read fetched canonical bytes");
    assert_eq!(1, again.len());
    assert!(
        first.iter().zip(&again).all(|(a, b)| Arc::ptr_eq(a, b)),
        "the task definition was parsed again"
    );
    assert_eq!(1, refined.len());
}
