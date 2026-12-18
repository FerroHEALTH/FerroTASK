// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sorted listings: the executions, the deployments, the operator
//! actions and the rates, by each key in either direction.

use ferrotask_operator_api::sort::{
    ActionKey, DeploymentKey, Direction, ExecutionKey, RateKey, Sort,
};
use ferrotask_store::deployment::{DeploymentId, listed};
use ferrotask_store::execution::listing;
use ferrotask_store::page::Window;
use ferrotask_store::store::Store;
use ferrotask_store::{audit, hook};

use crate::support::{admitted, login_as, migrated, run};

use super::{MODULE, PLAN, deploy, upload};

/// The executions the sort cases list, invented for them: each id with
/// its status, created a minute apart in this order.
const SORTED: [(&str, &str); 4] = [
    ("00000000-0000-4000-8000-0000000005e1", "planned"),
    ("00000000-0000-4000-8000-0000000005e2", "active"),
    ("00000000-0000-4000-8000-0000000005e3", "active"),
    ("00000000-0000-4000-8000-0000000005e4", "failed"),
];

/// Lists every execution in the order `sort` names, two to a slice, each
/// slice continuing after the last, and returns their ids.
async fn walked(store: &Store, sort: Sort<ExecutionKey>) -> Vec<String> {
    let mut conn = store.pool().acquire().await.unwrap();
    let (mut ids, mut after) = (Vec::new(), None);
    loop {
        let slice = listing::listed(&mut conn, listing::Selection::default(), sort, after, 2)
            .await
            .unwrap();
        after = slice.last().map(|row| row.place);
        let full = slice.len() == 2;
        ids.extend(slice.iter().map(|row| row.place.execution_id.to_string()));
        if !full {
            return ids;
        }
    }
}

#[tokio::test]
async fn the_executions_list_by_creation_or_status_in_either_direction_across_slices() {
    if !admitted("the_executions_list_by_creation_or_status_in_either_direction_across_slices") {
        return;
    }
    let (postgres, owner) = migrated().await;
    upload(&owner, &PLAN, "tp", "org.example::plan").await;
    for (minute, (execution, status)) in SORTED.iter().enumerate() {
        run(
            &owner,
            format!(
                "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, created_at, {deployed_columns}) \
                 VALUES ('{execution}', decode('{}', 'hex'), 'group', '{status}', '{{}}'::json, \
                 timestamptz '2026-12-01T09:00:00Z' + interval '{minute} minutes', {deployed_values})",
                hex::encode(PLAN),
                deploy = crate::records::DEPLOY,
                deployed_columns = crate::records::DEPLOYED_COLUMNS,
                deployed_values = crate::records::DEPLOYED_VALUES,
            ),
        )
        .await
        .unwrap();
    }
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let [e1, e2, e3, e4] = SORTED.map(|(execution, _)| execution.to_owned());
    for (key, direction, expected) in [
        (
            ExecutionKey::Created,
            Direction::Ascending,
            [&e1, &e2, &e3, &e4],
        ),
        (
            ExecutionKey::Created,
            Direction::Descending,
            [&e4, &e3, &e2, &e1],
        ),
        (
            ExecutionKey::Status,
            Direction::Ascending,
            [&e2, &e3, &e4, &e1],
        ),
        (
            ExecutionKey::Status,
            Direction::Descending,
            [&e1, &e4, &e3, &e2],
        ),
    ] {
        assert_eq!(
            expected.map(String::as_str).to_vec(),
            walked(&application, Sort { key, direction }).await,
            "{key:?} {direction:?}"
        );
    }
}

#[tokio::test]
async fn the_deployments_list_by_each_key_in_either_direction() {
    if !admitted("the_deployments_list_by_each_key_in_either_direction") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &MODULE, "cds", "org.example::b-module").await;
    upload(&application, &PLAN, "tp", "org.example::a-plan").await;
    let module = deploy(&application, None, None, &MODULE, "deployer-1").await;
    let plan = deploy(&application, None, None, &PLAN, "deployer-2").await;
    let (low, high) = if module.as_str() < plan.as_str() {
        (&module, &plan)
    } else {
        (&plan, &module)
    };
    let mut conn = application.pool().acquire().await.unwrap();
    for (key, direction, expected) in [
        (DeploymentKey::Deployment, Direction::Ascending, [low, high]),
        (
            DeploymentKey::Deployment,
            Direction::Descending,
            [high, low],
        ),
        (
            DeploymentKey::Definition,
            Direction::Ascending,
            [&plan, &module],
        ),
        (
            DeploymentKey::Definition,
            Direction::Descending,
            [&module, &plan],
        ),
        (DeploymentKey::Time, Direction::Ascending, [&module, &plan]),
        (DeploymentKey::Time, Direction::Descending, [&plan, &module]),
    ] {
        let got: Vec<DeploymentId> = listed(&mut conn, Sort { key, direction }, Window::ALL)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.deployment)
            .collect();
        assert_eq!(
            expected.map(Clone::clone).to_vec(),
            got,
            "{key:?} {direction:?}"
        );
    }
}

#[tokio::test]
async fn the_operator_actions_list_by_sequence_or_signing_role() {
    if !admitted("the_operator_actions_list_by_sequence_or_signing_role") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &MODULE, "cds", "org.example::module").await;
    deploy(&application, None, None, &MODULE, "deployer-1").await;
    deploy(&application, None, None, &MODULE, "deployer-2").await;
    let read = |key, direction| {
        let pool = application.pool().clone();
        async move {
            audit::actions(&pool, Sort { key, direction }, Window::ALL)
                .await
                .unwrap()
                .actions
                .into_iter()
                .map(|action| (action.signing_role, action.sequence))
                .collect::<Vec<_>>()
        }
    };
    let oldest = read(ActionKey::Sequence, Direction::Ascending).await;
    assert!(oldest.len() >= 2, "{oldest:?}");
    assert!(
        oldest.windows(2).all(|pair| pair[0].1 < pair[1].1),
        "{oldest:?}"
    );
    let mut newest = oldest.clone();
    newest.reverse();
    assert_eq!(
        newest,
        read(ActionKey::Sequence, Direction::Descending).await
    );
    let mut by_role = oldest.clone();
    by_role.sort();
    assert_eq!(
        by_role,
        read(ActionKey::SigningRole, Direction::Ascending).await
    );
    by_role.reverse();
    assert_eq!(
        by_role,
        read(ActionKey::SigningRole, Direction::Descending).await
    );
}

#[tokio::test]
async fn the_rates_list_by_each_key_in_either_direction() {
    if !admitted("the_rates_list_by_each_key_in_either_direction") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &MODULE, "cds", "org.example::b-module").await;
    upload(&application, &PLAN, "cds", "org.example::a-module").await;
    for (card, hash, outcome) in [
        (1, MODULE, Some("accepted")),
        (2, MODULE, Some("accepted")),
        (3, MODULE, Some("overridden")),
        (4, MODULE, None),
        (5, PLAN, Some("overridden")),
    ] {
        run(
            &application,
            format!(
                "INSERT INTO hook_card (card_uuid, decision_uid, card_name, artefact_hash, service_id, client_iss, hook_instance, cdr_subject) \
                 VALUES ('00000000-0000-4000-8000-00000000000{card}', '00000000-0000-4000-8000-0000000000a{card}', 'card', \
                 decode('{}', 'hex'), 'demo', 'https://epd.example', 'hook-{card}', 'clinician-1')",
                hex::encode(hash)
            ),
        )
        .await
        .unwrap();
        if let Some(outcome) = outcome {
            let suggestions = if outcome == "accepted" {
                "ARRAY['00000000-0000-4000-8000-0000000000b1']::uuid[]"
            } else {
                "ARRAY[]::uuid[]"
            };
            run(
                &application,
                format!(
                    "INSERT INTO hook_feedback (card_uuid, outcome, accepted_suggestions, outcome_at) \
                     VALUES ('00000000-0000-4000-8000-00000000000{card}', '{outcome}', {suggestions}, clock_timestamp())"
                ),
            )
            .await
            .unwrap();
        }
    }
    let (a, b) = ("org.example::a-module", "org.example::b-module");
    for (key, direction, expected) in [
        (RateKey::Definition, Direction::Ascending, [a, b]),
        (RateKey::Definition, Direction::Descending, [b, a]),
        (RateKey::Cards, Direction::Ascending, [a, b]),
        (RateKey::Cards, Direction::Descending, [b, a]),
        (RateKey::Accepted, Direction::Ascending, [a, b]),
        (RateKey::Accepted, Direction::Descending, [b, a]),
        (RateKey::Overridden, Direction::Ascending, [a, b]),
        (RateKey::Overridden, Direction::Descending, [b, a]),
    ] {
        let got: Vec<String> = hook::rates(application.pool(), Sort { key, direction })
            .await
            .unwrap()
            .artefacts
            .into_iter()
            .map(|rate| rate.definition)
            .collect();
        assert_eq!(expected.to_vec(), got, "{key:?} {direction:?}");
    }
}
