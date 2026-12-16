// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timed gate of a task transition (`docs/architecture.md` section 16,
//! #97): in the perf lane alone, the p99 of a transition at 64 tasks held
//! under 50 ms; the statements of a transition are #811's count gate in the
//! store's suite. The case says it skipped and returns at once without
//! `FERROTASK_E2E=1`, and returns at once without `FERROTASK_PERF=1`.

use std::time::{Duration, Instant};

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::perform::Rights;
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_store::executor::task::Transitioning;
use ferrotask_store::executor::{self};
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::timed::{p99, timed_enabled};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;
use uuid::Uuid;

use crate::executing::{approved, kek, lookup};
use crate::settings_e2e::{Stores, admitted, stores};

/// The EHR the execution is for.
const EHR: &str = "5d2e7b63-3d5e-4f9a-8b2c-1d3e4f5a6b82";

/// The execution under test.
const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_e900);

/// A plan whose body runs 64 tasks in parallel.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn plan() -> WorkPlan {
    let members: Vec<_> = (0..64)
        .map(|n| {
            json!({
                "_type": "PERFORMABLE_TASK", "id": format!("t{n}"), "archetype_node_id": "id9",
                "name": {"_type": "DV_TEXT", "value": format!("t{n}")}, "required": true
            })
        })
        .collect();
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.wide_round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Wide round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "parallel", "join": "all",
                "members": members
            }
        }]
    }))
    .unwrap()
}

/// Creates and activates [`EXECUTION`] of `plan`, approved under its content hash,
/// each act by `act`.
async fn running<'a>(
    stores: &Stores,
    plan: &WorkPlan,
    recording: Recording<'_>,
    act: impl Fn() -> Act<'a>,
) {
    let no_parameters: [Supplied; 0] = [];
    executor::create(
        stores.application.pool(),
        &Create {
            definition: plan,
            content_hash: &hex::encode(crate::deploy_e2e::content_hash(
                &serde_json::to_vec(plan).unwrap(),
            )),
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &PartyProxy::PartySelf(PartySelf { external_ref: None }),
            ehr_id: Some(HierObjectId::new(EHR).unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &no_parameters,
            uid: EXECUTION.into(),
            history_head: Uuid::nil().into(),
            act: act(),
        },
        &crate::support::deployed(
            stores.application.pool(),
            &hex::encode(crate::deploy_e2e::content_hash(
                &serde_json::to_vec(plan).unwrap(),
            )),
        )
        .await,
        recording,
    )
    .await
    .unwrap();
    executor::activate(
        stores.application.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        None,
        plan,
        act(),
        recording,
    )
    .await
    .unwrap();
}

// NOTE: docs/architecture.md section 16 (#97): the p99 of a transition at 64 tasks stays under 50 ms on the perf lane's idle runner.
#[tokio::test]
async fn a_transition_at_64_tasks_stays_within_50_ms_at_p99() {
    if !admitted("a_transition_at_64_tasks_stays_within_50_ms_at_p99") || !timed_enabled() {
        return;
    }
    let stores = stores().await;
    let plan = plan();
    let canonical = serde_json::to_vec(&plan).unwrap();
    let hash = crate::deploy_e2e::content_hash(&canonical);
    approved(&stores, hash, "tp", &canonical).await;
    let key = subject::key_for(stores.application.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: "2026-12-11T09:30:00Z".to_owned(),
    };
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let recording = Recording {
        subject: Some(&key),
        service: Some("ferrotask-service"),
        keyring: None,
    };
    running(&stores, &plan, recording, act).await;
    let mut took = Vec::with_capacity(128);
    for (verb, from) in [
        (TaskTransition::Commence, "available"),
        (TaskTransition::Finish, "underway"),
    ] {
        let tasks: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT item_execution_id, row_version FROM item_execution \
             WHERE execution_id = $1 AND NOT is_group AND state = $2 ORDER BY item_execution_id",
        )
        .bind(EXECUTION)
        .bind(from)
        .fetch_all(stores.owner.pool())
        .await
        .unwrap();
        assert_eq!(64, tasks.len(), "every task is {from}");
        for (item, _) in tasks {
            let expected: i64 = sqlx::query_scalar(
                "SELECT row_version FROM item_execution WHERE item_execution_id = $1",
            )
            .bind(item)
            .fetch_one(stores.owner.pool())
            .await
            .unwrap();
            let started = Instant::now();
            executor::task::transition(
                stores.application.pool(),
                &FixtureCdr::default(),
                Transitioning {
                    task: item,
                    expected,
                    verb: &verb,
                    definition: &plan,
                    task_definitions: &[],
                    entries: Vec::new(),
                    rights: Rights::default(),
                    comment: None,
                    act: act(),
                },
                recording,
            )
            .await
            .unwrap();
            took.push(started.elapsed());
        }
    }
    let p99 = p99(&took).unwrap();
    assert!(
        p99 < Duration::from_millis(50),
        "p99 {p99:?} at 64 tasks over the 50 ms budget"
    );
}
