// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watch index (PROC 2.0.0 draft, "Data requirements and change
//! detection"; `docs/architecture.md` section 9.3): a watch is armed in a
//! live scope and disarmed when it is left, a change finds the live watches
//! of its EHR and archetypes with one lookup, and a match is recorded once
//! per contribution.

use std::sync::atomic::{AtomicU64, Ordering};

use ferrotask_store::scope::{self, NewScope, ScopeId, ScopeKind, WatchId};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::watch::{self, NewWatch, WatchError, Watched};
use sqlx::PgPool;
use uuid::Uuid;

use crate::support::{admitted, migrated, run};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const OTHER_EHR: &str = "0c3f8a39-0f6b-4b1e-9d3a-7a2b1e4c5d60";
const READING: &str = "openEHR-EHR-OBSERVATION.ferrotask_reading.v1";
const PROCEDURE: &str = "openEHR-EHR-ACTION.ferrotask_procedure.v1";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// The `subject_key` id of `ehr`, made on first use.
async fn key_of(pool: &PgPool, ehr: &str) -> Uuid {
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    subject::key_for(pool, ehr, &lookup(), &kek)
        .await
        .unwrap()
        .key_id()
}

/// A work plan execution of a fresh artefact, whose canonical bytes are its
/// execution id, as `store`.
async fn instance(store: &Store) -> Uuid {
    let id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(store.pool())
        .await
        .unwrap();
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', 'plan', '1.0.0', '{id}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
             ON CONFLICT DO NOTHING; \
             {deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}', {deployed_values})",
            deploy = crate::records::DEPLOY,
            deployed_columns = crate::records::DEPLOYED_COLUMNS,
            deployed_values = crate::records::DEPLOYED_VALUES,
        ),
    )
    .await
    .unwrap();
    id
}

static NEXT_RECORD: AtomicU64 = AtomicU64::new(0x9a00);

/// A work plan scope with a task plan scope inside, committed.
async fn plan_scopes(pool: &PgPool, execution_id: Uuid) -> (ScopeId, ScopeId) {
    let mut tx = pool.begin().await.unwrap();
    let mut open = async |kind, enclosing| {
        scope::open(
            &mut tx,
            &NewScope {
                execution_id,
                kind,
                record: Uuid::from_u128(u128::from(NEXT_RECORD.fetch_add(1, Ordering::Relaxed))),
                branch: None,
                enclosing,
            },
        )
        .await
        .unwrap()
    };
    let work_plan = open(ScopeKind::WorkPlan, None).await;
    let task_plan = open(ScopeKind::TaskPlan, Some(work_plan)).await;
    tx.commit().await.unwrap();
    (work_plan, task_plan)
}

/// Arms a watch on `archetype` for `variable`, committed.
async fn arm(
    pool: &PgPool,
    execution_id: Uuid,
    scope: ScopeId,
    key_id: Uuid,
    archetype: &str,
    template: Option<&str>,
) -> Result<WatchId, WatchError> {
    let mut tx = pool.begin().await.unwrap();
    let armed = watch::arm(
        &mut tx,
        &NewWatch {
            execution_id,
            scope,
            key_id,
            archetype_id: archetype,
            template_id: template,
            variable: "pressure",
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(armed)
}

async fn matching(pool: &PgPool, ehr: &str, archetypes: &[&str], template: &str) -> Vec<Watched> {
    let mut tx = pool.begin().await.unwrap();
    let archetypes: Vec<String> = archetypes.iter().map(|id| (*id).to_owned()).collect();
    watch::matching(&mut tx, &lookup().indexes(ehr), &archetypes, Some(template))
        .await
        .unwrap()
}

async fn live(pool: &PgPool) -> i64 {
    watch::live(&mut pool.acquire().await.unwrap())
        .await
        .unwrap()
}

async fn leave(pool: &PgPool, scope: ScopeId) -> scope::Left {
    let version: i64 = sqlx::query_scalar("SELECT row_version FROM scope WHERE scope_id = $1")
        .bind(scope.0)
        .fetch_one(pool)
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let left = scope::leave(&mut tx, scope, version, 1).await.unwrap();
    tx.commit().await.unwrap();
    left
}

#[tokio::test]
async fn a_change_finds_the_live_watches_of_its_ehr_and_archetype_only() {
    if !admitted("a_change_finds_the_live_watches_of_its_ehr_and_archetype_only") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let key = key_of(&pool, EHR).await;
    key_of(&pool, OTHER_EHR).await;
    let reading = arm(&pool, id, task_plan, key, READING, None).await.unwrap();
    let narrow = arm(
        &pool,
        id,
        task_plan,
        key,
        READING,
        Some("ferrotask.narrow.v1"),
    )
    .await
    .unwrap();
    let found = |watched: Vec<Watched>| watched.into_iter().map(|one| one.id).collect::<Vec<_>>();
    assert_eq!(
        vec![reading],
        found(matching(&pool, EHR, &[READING], "ferrotask.wide.v1").await)
    );
    let mut both = vec![reading, narrow];
    both.sort();
    assert_eq!(
        both,
        found(matching(&pool, EHR, &[READING, PROCEDURE], "ferrotask.narrow.v1").await)
    );
    assert!(
        matching(&pool, EHR, &[PROCEDURE], "ferrotask.wide.v1")
            .await
            .is_empty(),
        "no watch names the procedure"
    );
    assert!(
        matching(&pool, OTHER_EHR, &[READING], "ferrotask.wide.v1")
            .await
            .is_empty(),
        "no watch reads the other EHR"
    );
}

#[tokio::test]
async fn leaving_the_scope_disarms_its_watches_so_they_stay_bounded_by_open_items() {
    if !admitted("leaving_the_scope_disarms_its_watches_so_they_stay_bounded_by_open_items") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let key = key_of(&pool, EHR).await;
    for round in 1..=3_i64 {
        let id = instance(&owner).await;
        let (_, task_plan) = plan_scopes(&pool, id).await;
        let armed = arm(&pool, id, task_plan, key, READING, None).await.unwrap();
        assert_eq!(
            1,
            live(&pool).await,
            "round {round}: one open item, one watch"
        );
        let left = leave(&pool, task_plan).await;
        assert_eq!(vec![armed], left.disarmed_watches);
        assert_eq!(0, live(&pool).await, "round {round}");
        assert_eq!(
            Vec::<Watched>::new(),
            matching(&pool, EHR, &[READING], "ferrotask.wide.v1").await
        );
        let refused = arm(&pool, id, task_plan, key, READING, None).await;
        assert!(
            matches!(refused, Err(WatchError::ScopeLeft)),
            "nothing arms in a left scope: {refused:?}"
        );
    }
}

#[tokio::test]
async fn a_scope_left_by_hand_with_a_live_watch_is_refused_at_commit() {
    if !admitted("a_scope_left_by_hand_with_a_live_watch_is_refused_at_commit") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let key = key_of(&pool, EHR).await;
    arm(&pool, id, task_plan, key, READING, None).await.unwrap();
    let refused = run(
        &owner,
        format!(
            "UPDATE scope SET left_at_seq = 1 WHERE scope_id = '{}'",
            task_plan.0
        ),
    )
    .await
    .unwrap_err();
    let constraint = refused
        .as_database_error()
        .and_then(|error| error.constraint());
    assert_eq!(Some("scope_outlived"), constraint, "{refused}");
}

#[tokio::test]
async fn a_match_is_recorded_once_per_contribution() {
    if !admitted("a_match_is_recorded_once_per_contribution") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let key = key_of(&pool, EHR).await;
    arm(&pool, id, task_plan, key, READING, None).await.unwrap();
    let [watched] = matching(&pool, EHR, &[READING], "ferrotask.wide.v1")
        .await
        .try_into()
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let at = Some("2027-01-04T12:00:00Z");
    assert!(
        watch::note(&mut tx, &watched, "c1::ferroehr.test::1", at)
            .await
            .unwrap()
    );
    assert!(
        !watch::note(&mut tx, &watched, "c1::ferroehr.test::1", at)
            .await
            .unwrap()
    );
    assert!(
        watch::note(&mut tx, &watched, "c2::ferroehr.test::1", at)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let rereads = watch::rereads(&mut pool.acquire().await.unwrap(), id)
        .await
        .unwrap();
    assert_eq!(
        vec!["c1::ferroehr.test::1", "c2::ferroehr.test::1"],
        rereads
            .iter()
            .map(|reread| reread.contribution.as_str())
            .collect::<Vec<_>>()
    );
    assert!(rereads.iter().all(|reread| reread.variable == "pressure"));
}
