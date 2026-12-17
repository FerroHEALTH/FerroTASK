// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator console's reads that show no instance: the deployments at
//! their latest version, the work queue depths, the acceptance and override
//! counts per artefact, and the journal's entries as operator actions.

use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{
    ActionKey, DeploymentKey, Direction, ExecutionKey, Key as _, RateKey, Sort,
};
use ferrotask_store::deployment::{DeploymentId, NewVersion, listed, lock, write};
use ferrotask_store::execution::listing;
use ferrotask_store::journal::SinkView;
use ferrotask_store::page::Window;
use ferrotask_store::signed_time::SignedTime;
use ferrotask_store::store::Store;
use ferrotask_store::{audit, hook, queue};
use serde_json::value::RawValue;

use crate::support::{admitted, login_as, migrated, run, signer};

const MODULE: [u8; 32] = crate::support::EMPTY_OBJECT;
const PLAN: [u8; 32] = crate::support::FLUID_BALANCE;

/// Stores the artefact `hash`, whose canonical bytes are `{}` for [`MODULE`]
/// and `{~}` for [`PLAN`], as `kind` under `declared_id`.
async fn upload(store: &Store, hash: &[u8; 32], kind: &str, declared_id: &str) {
    let canonical = if *hash == PLAN { "7b7e7d" } else { "7b7d" };
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{}', 'hex'), '{kind}', '{declared_id}', '1.0.0', '\\x{canonical}', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            hex::encode(hash)
        ),
    )
    .await
    .unwrap();
}

/// Writes a version of `deployment` binding `hash`, set by `set_by`.
async fn deploy(
    store: &Store,
    deployment: Option<&DeploymentId>,
    preceding: Option<i32>,
    hash: &[u8; 32],
    set_by: &str,
) -> DeploymentId {
    let settings = RawValue::from_string(
        r#"{"_type":"DEPLOYMENT","definition":"demo","data_category":{"terminology_id":{"value":"local"},"code_string":"demo"}}"#
            .to_owned(),
    )
    .unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    lock(&mut tx).await.unwrap();
    let written = write(
        &mut tx,
        &NewVersion {
            deployment,
            preceding,
            artefact_hash: hash,
            settings: &settings,
            set_by,
            withdrawn: false,
        },
        signer().as_ref(),
        SinkView {
            highest: None,
            writable: true,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    written.deployment
}

#[tokio::test]
async fn each_deployment_is_listed_once_at_its_latest_version_by_id() {
    if !admitted("each_deployment_is_listed_once_at_its_latest_version_by_id") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &MODULE, "cds", "org.example::module").await;
    upload(&application, &PLAN, "tp", "org.example::plan").await;
    let module = deploy(&application, None, None, &MODULE, "deployer-1").await;
    deploy(&application, Some(&module), Some(1), &MODULE, "deployer-2").await;
    let plan = deploy(&application, None, None, &PLAN, "deployer-3").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let every = listed(&mut conn, DeploymentKey::DEFAULT, Window::ALL)
        .await
        .unwrap();
    let mut expected = vec![
        (
            module.clone(),
            ArtefactKind::Cds,
            "org.example::module",
            2,
            "deployer-2",
        ),
        (
            plan.clone(),
            ArtefactKind::Tp,
            "org.example::plan",
            1,
            "deployer-3",
        ),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    let got: Vec<_> = every
        .iter()
        .map(|row| {
            (
                row.deployment.clone(),
                row.kind,
                row.declared_id.as_str(),
                row.current.version,
                row.current.set_by.as_str(),
            )
        })
        .collect();
    assert_eq!(expected, got);
    let second = listed(&mut conn, DeploymentKey::DEFAULT, Window::new(1, 5))
        .await
        .unwrap();
    assert_eq!(1, second.len(), "the window skips the first deployment");
    assert_eq!(expected[1].0, second[0].deployment);
}

#[tokio::test]
async fn the_journal_reads_newest_first_as_operator_actions() {
    if !admitted("the_journal_reads_newest_first_as_operator_actions") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &MODULE, "cds", "org.example::module").await;
    let first = deploy(&application, None, None, &MODULE, "deployer-1").await;
    let second = deploy(&application, None, None, &MODULE, "deployer-2").await;
    let page = audit::actions(application.pool(), ActionKey::DEFAULT, Window::ALL)
        .await
        .unwrap();
    let shown: Vec<_> = page
        .actions
        .iter()
        .map(|action| {
            (
                action.entry_type.as_str(),
                action.signing_role.as_str(),
                action.actor.as_deref(),
                action.deployment.as_deref(),
                action.artefact.clone(),
            )
        })
        .collect();
    assert_eq!(
        vec![
            (
                "deployment",
                "application",
                Some("deployer-2"),
                Some(second.as_str()),
                Some(hex::encode(MODULE))
            ),
            (
                "deployment",
                "application",
                Some("deployer-1"),
                Some(first.as_str()),
                Some(hex::encode(MODULE))
            ),
        ],
        shown
    );
    assert!(page.actions[0].sequence > page.actions[1].sequence);
    let made: Vec<SignedTime> = page
        .actions
        .iter()
        .map(|action| action.made_at.parse().unwrap())
        .collect();
    assert!(made[0] >= made[1], "the newer change was made no earlier");
    let older = audit::actions(application.pool(), ActionKey::DEFAULT, Window::new(1, 1))
        .await
        .unwrap();
    assert_eq!(
        vec![page.actions[1].clone()],
        older.actions,
        "the window pages the entries"
    );
}

#[tokio::test]
async fn the_queues_of_an_idle_store_are_empty_and_the_outbox_counts_its_entries() {
    if !admitted("the_queues_of_an_idle_store_are_empty_and_the_outbox_counts_its_entries") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let idle = queue::depths(application.pool()).await.unwrap();
    assert_eq!(
        (0, 0, 0, None),
        (
            idle.commit_points.intent,
            idle.commit_points.commit_pending,
            idle.commit_points.held,
            idle.commit_points.next_attempt
        )
    );
    assert_eq!(
        (0, 0, 0, 0),
        (
            idle.dispatch.due,
            idle.dispatch.held,
            idle.dispatch.open,
            idle.dispatch.cancellations_owed
        )
    );
    assert_eq!(
        (0, 0, 0, None, 0),
        (
            idle.deliveries.failing,
            idle.scheduler.armed,
            idle.scheduler.overdue,
            idle.scheduler.oldest_overdue,
            idle.scheduler.firing
        )
    );
    assert!(idle.measured_at.ends_with('Z'), "{}", idle.measured_at);
    let before = idle.journal.unpublished;
    upload(&application, &MODULE, "cds", "org.example::module").await;
    deploy(&application, None, None, &MODULE, "deployer-1").await;
    assert_eq!(
        before + 1,
        queue::depths(application.pool())
            .await
            .unwrap()
            .journal
            .unpublished,
        "a deployment's entry waits in the outbox until the sink takes it"
    );
}

#[tokio::test]
async fn each_module_counts_its_cards_and_the_cards_accepted_or_overridden() {
    if !admitted("each_module_counts_its_cards_and_the_cards_accepted_or_overridden") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application, &MODULE, "cds", "org.example::module").await;
    for card in 1..=4 {
        run(
            &application,
            format!(
                "INSERT INTO hook_card (card_uuid, decision_uid, card_name, artefact_hash, service_id, client_iss, hook_instance, cdr_subject) \
                 VALUES ('00000000-0000-4000-8000-00000000000{card}', '00000000-0000-4000-8000-0000000000a{card}', 'card', \
                 decode('{}', 'hex'), 'demo', 'https://epd.example', 'hook-{card}', 'clinician-1')",
                hex::encode(MODULE)
            ),
        )
        .await
        .unwrap();
    }
    for (card, outcome) in [
        (1, "accepted"),
        (1, "accepted"),
        (2, "accepted"),
        (3, "overridden"),
    ] {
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
    let rates = hook::rates(application.pool(), RateKey::DEFAULT)
        .await
        .unwrap();
    assert_eq!(1, rates.artefacts.len());
    let rate = &rates.artefacts[0];
    assert_eq!(
        ("org.example::module", hex::encode(MODULE), 4, 2, 1),
        (
            rate.definition.as_str(),
            rate.content_hash.clone(),
            rate.cards,
            rate.accepted,
            rate.overridden
        ),
        "a card accepted twice counts once, and a card with no feedback counts as issued"
    );
}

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

/// The executions the attention cases count, invented for them: each id
/// with its status and subject kind, created a minute apart in this order.
const ATTENDED: [(&str, &str, &str); 8] = [
    ("00000000-0000-4000-8000-0000000a7e01", "active", "group"),
    ("00000000-0000-4000-8000-0000000a7e02", "active", "group"),
    ("00000000-0000-4000-8000-0000000a7e03", "active", "group"),
    ("00000000-0000-4000-8000-0000000a7e04", "suspended", "group"),
    ("00000000-0000-4000-8000-0000000a7e05", "completed", "group"),
    ("00000000-0000-4000-8000-0000000a7e06", "completed", "group"),
    ("00000000-0000-4000-8000-0000000a7e07", "active", "group"),
    (
        "00000000-0000-4000-8000-0000000a7e08",
        "active",
        "individual",
    ),
];

/// Writes [`ATTENDED`] with what each needs or does not need attention
/// for: a failed item (1), a failed item a retry answers (2), a pending
/// proposal (3), an overdue timer (4), a held commit point of an ended
/// execution (5), a pending proposal of an ended execution (6), nothing (7)
/// and a failed item under a subject key an erasure destroyed (8).
async fn attended(owner: &Store) {
    upload(owner, &PLAN, "tp", "org.example::plan").await;
    for (minute, (execution, status, kind)) in ATTENDED.iter().enumerate() {
        let (record, sealed) = if *kind == "individual" {
            (
                "NULL",
                "decode(repeat('ab', 29), 'hex'), '00000000-0000-4000-8000-00000000dead', 'aes-256-gcm'",
            )
        } else {
            ("'{}'::json", "NULL, NULL, NULL")
        };
        run(
            owner,
            format!(
                "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, \
                 record_sealed, key_id, seal_algorithm, created_at, {deployed_columns}) \
                 VALUES ('{execution}', decode('{}', 'hex'), '{kind}', '{status}', {record}, {sealed}, \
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
    let [e1, e2, e3, e4, e5, e6, _, e8] = ATTENDED.map(|(execution, _, _)| execution);
    for (n, execution) in [(1, e1), (2, e2), (8, e8)] {
        run(
            owner,
            format!(
                "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, execution_number, status, record) \
                 VALUES ('00000000-0000-4000-8000-0000000b7e0{n}', '{execution}', 'p1', 1, 'active', '{{}}'::json); \
                 INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record) \
                 VALUES ('00000000-0000-4000-8000-0000000c7e0{n}', '{execution}', '00000000-0000-4000-8000-0000000b7e0{n}', false, 't1', 1, 'failed', '{{}}'::json)"
            ),
        )
        .await
        .unwrap();
    }
    run(
        owner,
        format!(
            "INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record, retry_of) \
             VALUES ('00000000-0000-4000-8000-0000000d7e02', '{e2}', '00000000-0000-4000-8000-0000000b7e02', false, 't1', 2, 'underway', '{{}}'::json, \
             '00000000-0000-4000-8000-0000000c7e02'); \
             INSERT INTO proposal (proposal_id, execution_id, target, move, proposal_state, record) \
             VALUES ('proposal-3', '{e3}', 't1', 'start', 'pending', '{{}}'::jsonb), \
             ('proposal-6', '{e6}', 't1', 'start', 'pending', '{{}}'::jsonb); \
             INSERT INTO scope (scope_id, execution_id, kind, record_uid) \
             VALUES ('00000000-0000-4000-8000-0000000e7e04', '{e4}', 'work_plan', '{e4}'); \
             INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, idempotency_key) \
             VALUES ('00000000-0000-4000-8000-0000000f7e04', '{e4}', '00000000-0000-4000-8000-0000000e7e04', 'due', \
             clock_timestamp() - interval '1 hour', 'attention-4'); \
             INSERT INTO commit_point (commit_id, execution_id, artefact_hash, commit_key, template_id, key_id, \
             ehr_id_sealed, composition_sealed, commit_state, seal_algorithm) \
             VALUES ('00000000-0000-4000-8000-000000107e05', '{e5}', decode('{}', 'hex'), 'commit-5', 'org.example.note.v1', \
             '00000000-0000-4000-8000-00000000beef', decode(repeat('ab', 29), 'hex'), decode(repeat('ab', 29), 'hex'), 'held', 'aes-256-gcm')",
            hex::encode(PLAN)
        ),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn the_executions_that_need_attention_are_listed_by_creation() {
    if !admitted("the_executions_that_need_attention_are_listed_by_creation") {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let rows = listing::listed(
        &mut conn,
        listing::Selection {
            statuses: None,
            attention: true,
        },
        ExecutionKey::DEFAULT,
        None,
        10,
    )
    .await
    .unwrap();
    let [e1, _, e3, e4, e5, _, _, e8] = ATTENDED.map(|(execution, _, _)| execution);
    assert_eq!(
        vec![e1, e3, e4, e5, e8],
        rows.iter()
            .map(|row| row.place.execution_id.to_string())
            .collect::<Vec<_>>(),
        "a failed item, a pending proposal, an overdue timer and a held point need attention; \
         a retried item, an ended execution's proposal and an idle execution do not \
         (the erased subject's execution is left out by the API, which holds no key for it)"
    );
    let active: Vec<String> = vec![String::from("active")];
    let only_active = listing::listed(
        &mut conn,
        listing::Selection {
            statuses: Some(&active),
            attention: true,
        },
        ExecutionKey::DEFAULT,
        None,
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        vec![e1, e3, e8],
        only_active
            .iter()
            .map(|row| row.place.execution_id.to_string())
            .collect::<Vec<_>>(),
        "the status filter narrows the attention filter"
    );
}

#[tokio::test]
async fn the_execution_counts_name_active_attention_and_ended_and_leave_out_an_erased_subject() {
    if !admitted(
        "the_execution_counts_name_active_attention_and_ended_and_leave_out_an_erased_subject",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let today = listing::counted(&mut conn, None).await.unwrap();
    assert_eq!(
        (4, 4, 2),
        (today.active, today.attention, today.ended),
        "{today:?}"
    );
    assert!(
        today.ended_since.ends_with("T00:00:00.000000Z"),
        "{today:?}"
    );
    assert!(today.measured_at.ends_with('Z'), "{today:?}");
    let later: jiff::Timestamp = "2999-01-01T00:00:00Z".parse().unwrap();
    let none_since = listing::counted(&mut conn, Some(later.as_microsecond()))
        .await
        .unwrap();
    assert_eq!(
        0, none_since.ended,
        "nothing ended after an instant to come"
    );
    assert_eq!(4, none_since.active);
    let ended: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT ended_at::text FROM work_plan_execution WHERE execution_id = $1), \
         (SELECT ended_at::text FROM work_plan_execution WHERE execution_id = $2)",
    )
    .bind(uuid::Uuid::parse_str(ATTENDED[0].0).unwrap())
    .bind(uuid::Uuid::parse_str(ATTENDED[4].0).unwrap())
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert!(ended.0.is_none(), "an active execution has no end");
    assert!(ended.1.is_some(), "a completed execution records its end");
}

#[tokio::test]
async fn an_end_is_kept_and_a_recorded_end_without_a_terminal_status_is_refused() {
    if !admitted("an_end_is_kept_and_a_recorded_end_without_a_terminal_status_is_refused") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    attended(&owner).await;
    let e5 = ATTENDED[4].0;
    let first: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT ended_at::text FROM work_plan_execution WHERE execution_id = '{e5}'"
    )))
    .fetch_one(owner.pool())
    .await
    .unwrap();
    run(
        &owner,
        format!(
            "UPDATE work_plan_execution SET status = 'entered_in_error' WHERE execution_id = '{e5}'"
        ),
    )
    .await
    .unwrap();
    let kept: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT ended_at::text FROM work_plan_execution WHERE execution_id = '{e5}'"
    )))
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        first, kept,
        "a terminal status moving to another keeps its end"
    );
    let e1 = ATTENDED[0].0;
    run(
        &owner,
        format!("ALTER TABLE work_plan_execution DISABLE TRIGGER work_plan_execution_records_end; \
                 UPDATE work_plan_execution SET ended_at = clock_timestamp() WHERE execution_id = '{e1}'"),
    )
    .await
    .unwrap_err();
}
