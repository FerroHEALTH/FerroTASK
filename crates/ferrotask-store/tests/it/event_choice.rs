// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Event choice groups (PROC 2.0.0 draft, `CHOICE_GROUP` with
//! `choice_kind` `event`, "Aggregate state"; `docs/architecture.md` section
//! 7.4): reaching the group arms each branch's event in that branch's
//! scope, the first event to occur chooses its branch, and choosing leaves
//! the other branches' scopes, which disarms their events. Each case says
//! it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the plans are built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::Arc;

use ferrotask_store::execution;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use serde_json::{Value, json};

use crate::control::{coded, notify};
use crate::executor::{EXECUTION, group, task, work_plan};
use crate::support::admitted;
use crate::timing::{activated, fire};

/// A branch `id` whose event is `event` and whose body is the task
/// `{id}_task`.
fn branch(id: &str, event: &Value) -> Value {
    json!({
        "_type": "CHOICE_BRANCH",
        "id": id,
        "is_default": false,
        "event": event,
        "body": task(&format!("{id}_task"))
    })
}

fn after(duration: &str) -> Value {
    json!({
        "_type": "DURATION_EVENT",
        "duration": {"_type": "Iso8601_duration", "value": duration}
    })
}

/// A plan whose body is the event choice group `pick` over `branches`.
fn choosing(branches: &[Value]) -> WorkPlan {
    let pick = json!({
        "_type": "CHOICE_GROUP",
        "id": "pick",
        "archetype_node_id": "id5",
        "name": {"_type": "DV_TEXT", "value": "pick"},
        "required": true,
        "choice_kind": "event",
        "branches": branches,
        "override": "prohibited",
        "confirmation": "none"
    });
    work_plan(&group("body", "sequential", &[pick]))
}

/// The branch the group `pick` chose, and the items reached, with state.
async fn chosen(store: &Store, key: &SubjectKey) -> (Option<String>, Vec<(String, String)>) {
    let mut conn = store.pool().acquire().await.unwrap();
    let records = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap();
    let mut branch = None;
    let mut reached = Vec::new();
    for stored in records {
        match stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == "pick" => {
                branch = group.chosen_branch;
            }
            ItemExecution::TaskExecution(task) => {
                reached.push((task.item_id, task.state.as_str().to_owned()));
            }
            ItemExecution::GroupExecution(_) => {}
        }
    }
    reached.sort();
    (branch, reached)
}

/// The live armed timers of the execution, by kind.
async fn armed(owner: &Store) -> Vec<String> {
    let mut kinds: Vec<String> = sqlx::query_scalar(
        "SELECT t.kind FROM timer t JOIN scope s ON s.scope_id = t.scope_id \
         WHERE t.execution_id = $1 AND t.fired_at IS NULL AND s.left_at_seq IS NULL",
    )
    .bind(EXECUTION)
    .fetch_all(owner.pool())
    .await
    .unwrap();
    kinds.sort();
    kinds
}

// NOTE: PROC 2.0.0 draft, CHOICE_GROUP: an event choice takes the branch whose event occurs first.
#[tokio::test]
async fn the_branch_whose_timer_event_occurs_first_is_chosen_and_the_other_disarmed() {
    const CASE: &str = "the_branch_whose_timer_event_occurs_first_is_chosen_and_the_other_disarmed";
    if !admitted(CASE) {
        return;
    }
    let plan = choosing(&[
        branch("soon", &after("PT30M")),
        branch("late", &after("PT2H")),
    ]);
    let (owner, application, key, _postgres) = activated(&plan).await;
    assert_eq!((None, Vec::new()), chosen(&application, &key).await);
    assert_eq!(vec!["branch/0", "branch/1"], armed(&owner).await);

    let key = Arc::new(key);
    assert_eq!(
        vec!["branch/0"],
        fire(&application, &key, "replica-a", "2027-01-04T12:30:00Z").await
    );
    assert_eq!(
        (
            Some("soon".to_owned()),
            vec![("soon_task".to_owned(), "available".to_owned())]
        ),
        chosen(&application, &key).await
    );
    assert_eq!(
        Vec::<String>::new(),
        armed(&owner).await,
        "the late branch's timer is disarmed"
    );
    assert_eq!(
        Vec::<String>::new(),
        fire(&application, &key, "replica-a", "2027-01-04T14:00:00Z").await,
        "the late branch's event never fires"
    );
}

#[tokio::test]
async fn the_branch_whose_notification_occurs_first_is_chosen_and_the_timer_disarmed() {
    const CASE: &str =
        "the_branch_whose_notification_occurs_first_is_chosen_and_the_timer_disarmed";
    if !admitted(CASE) {
        return;
    }
    let called = json!({
        "_type": "NOTIFICATION_EVENT",
        "kind": coded("at1"),
        "from": {"_type": "PERFORMER_SPEC", "roles": [coded("at10")]}
    });
    let plan = choosing(&[branch("called", &called), branch("lapsed", &after("PT2H"))]);
    let (owner, application, key, _postgres) = activated(&plan).await;
    assert_eq!(vec!["branch/1"], armed(&owner).await);

    notify(&application, &key, "at1", &[coded("at10")])
        .await
        .unwrap();
    assert_eq!(
        (
            Some("called".to_owned()),
            vec![("called_task".to_owned(), "available".to_owned())]
        ),
        chosen(&application, &key).await
    );
    assert_eq!(
        Vec::<String>::new(),
        armed(&owner).await,
        "the lapse branch's timer is disarmed"
    );
    let key = Arc::new(key);
    assert_eq!(
        Vec::<String>::new(),
        fire(&application, &key, "replica-a", "2027-01-04T14:00:00Z").await
    );
}
