// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the arm seeds: its runtime settings, the reference load of active
//! executions and the task file the plan moves one task of per arrival.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use ehds_logging::map::CategoryMap;
use ferrotask_operator_api::settings::Group;
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::audit::AccessLog;
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::journal::Lane;
use ferrotask_server::settings::rights::Person;
use ferrotask_server::settings::service::{Committed, SettingsService};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use uuid::Uuid;

use super::audit::Discard;
use super::{ArmError, KEK, LOOKUP, WORKERS};

/// The uid of execution `n`, the same in every arm: its last group is `n`
/// in twelve decimal digits, so the executions sort by `n` in both arms.
fn execution(n: usize) -> Result<Uuid, uuid::Error> {
    Uuid::parse_str(&format!("0196f1f4-8c3a-4d2e-9b1a-{n:012}"))
}

/// The one task of the work plan every execution runs, which a nurse
/// performs.
const TASK: &str = r#"{
            "_type": "PERFORMABLE_TASK", "id": "t1", "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": "check obs"}, "required": true,
            "performer": {"_type": "PERFORMER_SPEC", "roles": [{
                "_type": "DV_CODED_TEXT", "value": "nurse",
                "defining_code": {"_type": "CODE_PHRASE",
                    "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                    "code_string": "nurse"}
            }]}
        }"#;

/// Creates and activates execution `n` of `plan` for the CDR's EHR `ehr`.
async fn seed_one(
    store: &Store,
    (plan, hash): (&WorkPlan, &str),
    keys: (&LookupKeys, &Kek),
    (n, ehr): (usize, &str),
) -> Result<(), ArmError> {
    let key = subject::key_for(store.pool(), ehr, keys.0, keys.1).await?;
    let id = execution(n).map_err(|error| ArmError::Token(Box::new(error)))?;
    let ehr = HierObjectId::new(ehr).map_err(|error| ArmError::Token(Box::new(error)))?;
    crate::definition::create_and_activate(store, (plan, hash), (id, ehr), &key)
        .await
        .map_err(|error| ArmError::Token(Box::new(error)))?;
    Ok(())
}

/// Seeds `count` executions of `plan` on [`WORKERS`] tasks, spread over
/// the CDR's EHRs `ehrs`.
pub(super) async fn seed(
    store: &Store,
    owner: &Store,
    count: usize,
    ehrs: &[String],
) -> Result<(), ArmError> {
    let plan = Arc::new(crate::definition::one_task_plan(
        "org.example.perf::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0",
        "Ward round",
        TASK,
    )?);
    let hash = Arc::<str>::from(
        crate::definition::artefact(owner, &serde_json::to_string(&*plan)?)
            .await
            .map_err(|error| ArmError::Token(Box::new(error)))?,
    );
    let keys = Arc::new((
        LookupKeys::new(vec![LookupKey::new(LOOKUP.0, &LOOKUP.1)?])?,
        Kek::new(KEK.0, &KEK.1)?,
    ));
    let mut running = tokio::task::JoinSet::new();
    for n in 0..count {
        if u32::try_from(running.len()).is_ok_and(|n| n >= WORKERS)
            && let Some(done) = running.join_next().await
        {
            done.map_err(|error| ArmError::Token(Box::new(error)))??;
        }
        let (store, plan, hash, keys) = (
            store.clone(),
            Arc::clone(&plan),
            Arc::clone(&hash),
            Arc::clone(&keys),
        );
        let ehr = ehrs.get(n % ehrs.len().max(1)).cloned().unwrap_or_default();
        running.spawn(async move {
            seed_one(&store, (&plan, &hash), (&keys.0, &keys.1), (n, &ehr)).await
        });
    }
    while let Some(done) = running.join_next().await {
        done.map_err(|error| ArmError::Token(Box::new(error)))??;
    }
    sqlx::query("ANALYZE").execute(owner.pool()).await?;
    Ok(())
}

/// Sets each runtime settings group of `values` by two administrators.
pub(super) async fn settings(
    store: &Store,
    lane: Arc<Lane>,
    values: &[(Group, String)],
) -> Result<(), ArmError> {
    let refused = |what: String| ArmError::Token(what.into());
    let log = AccessLog::new(
        Arc::new(Discard),
        CategoryMap::declare(&[], &BTreeMap::new(), &BTreeMap::new())
            .map_err(|error| refused(error.to_string()))?,
    );
    let service = SettingsService::new(
        store.clone(),
        lane,
        "perf-admin",
        CdrDeclaration::new(Declaration::Declared),
        log,
    );
    let admin = |subject: &str| Person::new(subject, [Role::Administrator]);
    for (group, value) in values {
        let mut tx = store.pool().begin().await?;
        let version = ferrotask_store::settings::current_in(&mut tx, group.name())
            .await
            .map_err(|error| refused(format!("{error:?}")))?
            .map_or(0, |row| row.id);
        drop(tx);
        match service
            .propose(&admin("perf-admin-a"), *group, version, value)
            .await
            .map_err(|error| refused(format!("{error:?}")))?
        {
            Committed::Proposed { proposal } => {
                service
                    .approve(&admin("perf-admin-b"), proposal)
                    .await
                    .map_err(|error| refused(format!("{error:?}")))?;
            }
            Committed::Approved { .. } => {}
            other => return Err(refused(format!("{other:?}"))),
        }
    }
    Ok(())
}

/// Writes the task file at `path` the plan's `task` variable reads: one
/// line per seeded execution, in the order of `n`, with the uid of its one
/// available task and the row version the seeding left, which the plan's
/// `If-Match` names.
pub(super) async fn tasks(owner: &Store, count: usize, path: &Path) -> Result<(), ArmError> {
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT item_execution_id, row_version FROM item_execution \
         WHERE NOT is_group AND state = 'available' ORDER BY execution_id",
    )
    .fetch_all(owner.pool())
    .await?;
    std::fs::write(path, lines(&rows, count)?)?;
    Ok(())
}

/// The task file of `rows`, one JSON Lines object a task
/// (`ferrohealth-perf`, per-arrival variables), refused unless it holds
/// one task for each of the `count` seeded executions.
fn lines(rows: &[(Uuid, i64)], count: usize) -> Result<String, ArmError> {
    if rows.len() != count {
        return Err(ArmError::Tasks {
            seeded: count,
            available: rows.len(),
        });
    }
    Ok(rows
        .iter()
        .map(|(id, version)| format!("{{\"id\":\"{id}\",\"version\":{version}}}\n"))
        .collect::<Vec<_>>()
        .concat())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{execution, lines};
    use crate::perf_arm::ArmError;

    #[test]
    fn the_seeded_executions_are_named_by_n() {
        assert_eq!(
            "0196f1f4-8c3a-4d2e-9b1a-000000000042",
            execution(42).unwrap().to_string()
        );
    }

    #[test]
    fn the_task_file_holds_one_line_per_execution_in_order() {
        let first = Uuid::parse_str("0196f1f4-0000-7000-8000-000000000001").unwrap();
        let second = Uuid::parse_str("0196f1f4-0000-7000-8000-000000000002").unwrap();
        assert_eq!(
            "{\"id\":\"0196f1f4-0000-7000-8000-000000000001\",\"version\":3}\n\
             {\"id\":\"0196f1f4-0000-7000-8000-000000000002\",\"version\":4}\n",
            lines(&[(first, 3), (second, 4)], 2).unwrap()
        );
    }

    #[test]
    fn a_task_file_short_of_the_seeded_executions_is_refused() {
        let only = Uuid::parse_str("0196f1f4-0000-7000-8000-000000000001").unwrap();
        assert!(
            matches!(
                lines(&[(only, 3)], 2),
                Err(ArmError::Tasks {
                    seeded: 2,
                    available: 1
                })
            ),
            "a missing task refuses the file"
        );
    }
}
