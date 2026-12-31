// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task transition is one transaction applied once with its
//! `TASK_TRANSITION_EVENT`, and the history it appends is a hash chain that
//! detects a removed or altered row.

use ferrotask_store::chain::ChainError;
use ferrotask_store::execution::ExecutionError;
use ferrotask_store::history::{self, EventTarget, HistoryError};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::transition::{self, Recording, Step, TransitionError};
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use uuid::Uuid;

use crate::events::{self, moved};
use crate::records::{self, pending, seed, task_of};
use crate::support::{admitted, login_as, migrated, run};

const INSTANCE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00c1);

/// The task execution `t1` of [`INSTANCE`].
fn item() -> Uuid {
    task_of(INSTANCE)
}

/// An execution of a group subject with one available task, `t1`.
async fn instance(owner: &Store) {
    seed(owner, INSTANCE, None, "available").await;
}

/// The task execution `/t1`'s events name.
const ITEM_NAMED: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d1);

const RECORDING: Recording<'static> = Recording {
    subject: None,
    service: None,
    keyring: None,
};

/// The task `t1` in `state`.
fn record(state: &str) -> openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution {
    records::task(item(), records::plan_of(INSTANCE), state, false)
}

/// A step with `events` to `to`.
fn step_with(to: &str, events: Vec<ExecutionEvent>) -> Step {
    Step {
        record: record(to),
        events: pending(events),
    }
}

/// A step by `verb` into `to`, with its event.
fn step(verb: &'static str, to: &'static str) -> Step {
    step_with(to, vec![moved(0, item(), verb, to)])
}

/// Returns once `count` application sessions wait on a row lock, as the
/// database reports it; no clock is read.
pub(crate) async fn waiting_on_the_row(owner: &Store, count: i64) {
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE datname = current_database() AND usename = 'ferrotask_application_login' \
             AND wait_event_type = 'Lock'",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap();
        if waiting == count {
            return;
        }
        tokio::task::yield_now().await;
    }
}

/// The history rows of [`INSTANCE`] after its seeded four.
async fn moves_after_seed(store: &Store) -> Vec<history::Row> {
    history::rows(store.pool(), INSTANCE)
        .await
        .unwrap()
        .into_iter()
        .skip(4)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_transitions_on_one_task_give_one_success_and_one_conflict() {
    if !admitted("concurrent_transitions_on_one_task_give_one_success_and_one_conflict") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let task = item();

    // A third session holds the task row, so both transitions read version
    // 0, decide, and wait at their version-compared update.
    let mut holder = owner.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM item_execution WHERE item_id = 't1' FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let racer = |verb: &'static str, to: &'static str| {
        let pool = application.pool().clone();
        tokio::spawn(async move {
            transition::apply(&pool, task, 0, RECORDING, move |row| {
                assert_eq!(0, row.row_version);
                Ok::<_, std::io::Error>(step(verb, to))
            })
            .await
        })
    };
    let one = racer("commence", "underway");
    let two = racer("commence", "underway");
    waiting_on_the_row(&owner, 2).await;
    holder.commit().await.unwrap();
    let outcomes = [one.await.unwrap(), two.await.unwrap()];

    let applied: Vec<_> = outcomes.iter().filter_map(|o| o.as_ref().ok()).collect();
    assert_eq!(1, applied.len(), "one transition applies: {outcomes:?}");
    assert_eq!(
        1,
        outcomes
            .iter()
            .filter(|o| matches!(o, Err(TransitionError::Conflict { expected: 0 })))
            .count(),
        "the other is refused with a conflict"
    );
    assert_eq!(1, applied[0].row_version);
    assert_eq!(5, applied[0].head.seq);

    let rows = moves_after_seed(&owner).await;
    assert_eq!(1, rows.len(), "the history records the one transition");
    let state: (String, i64) = sqlx::query_as("SELECT state, row_version FROM item_execution")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(("underway".to_owned(), 1), state);
    assert_eq!(
        Some(moved(5, item(), "commence", "underway")),
        history::decode(&rows[0].event_kind, &rows[0].body).unwrap(),
        "the event records the move that applied"
    );

    // Two transitions racing from version 1, in whatever order they run.
    let (one, two) = tokio::join!(
        transition::apply(application.pool(), task, 1, RECORDING, |_| {
            Ok::<_, std::io::Error>(step("suspend", "suspended"))
        }),
        transition::apply(application.pool(), task, 1, RECORDING, |_| {
            Ok::<_, std::io::Error>(step("finish", "completed"))
        }),
    );
    let outcomes = [one, two];
    assert_eq!(
        1,
        outcomes.iter().filter(|o| o.is_ok()).count(),
        "{outcomes:?}"
    );
    assert_eq!(
        1,
        outcomes
            .iter()
            .filter(|o| matches!(o, Err(TransitionError::Conflict { expected: 1 })))
            .count()
    );
    assert_eq!(2, moves_after_seed(&owner).await.len());
    history::verify(owner.pool(), INSTANCE).await.unwrap();

    // A stale version is refused before anything is decided.
    let behind = transition::apply(
        application.pool(),
        task,
        0,
        RECORDING,
        |_| -> Result<Step, std::io::Error> { panic!("a stale transition decides nothing") },
    )
    .await;
    assert!(matches!(
        behind,
        Err(TransitionError::Conflict { expected: 0 })
    ));
}

#[tokio::test]
async fn a_refused_or_failed_transition_stores_nothing() {
    if !admitted("a_refused_or_failed_transition_stores_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let task = item();
    let refused = transition::apply(
        application.pool(),
        task,
        0,
        RECORDING,
        |_| -> Result<Step, _> { Err(std::io::Error::other("the verb is not in the table")) },
    )
    .await;
    assert!(matches!(refused, Err(TransitionError::Refused(_))));
    // A history row the store refuses rolls the state change back.
    run(
        &owner,
        "ALTER TABLE history ADD CONSTRAINT refuse_every_row CHECK (false) NOT VALID",
    )
    .await
    .unwrap();
    let failed = transition::apply(application.pool(), task, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step("commence", "underway"))
    })
    .await;
    run(
        &owner,
        "ALTER TABLE history DROP CONSTRAINT refuse_every_row",
    )
    .await
    .unwrap();
    assert!(matches!(
        failed,
        Err(TransitionError::Write(ExecutionError::History(_)))
    ));
    // An event that records another move than the one applied is refused.
    let mismatch = transition::apply(application.pool(), task, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step_with(
            "underway",
            vec![moved(0, item(), "enable", "available")],
        ))
    })
    .await;
    assert!(matches!(
        mismatch,
        Err(TransitionError::Write(ExecutionError::Mismatch))
    ));
    // An event of another task execution's move is refused.
    let elsewhere = transition::apply(application.pool(), task, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step_with(
            "underway",
            vec![moved(0, ITEM_NAMED, "commence", "underway")],
        ))
    })
    .await;
    assert!(matches!(
        elsewhere,
        Err(TransitionError::Write(ExecutionError::Mismatch))
    ));
    // A state change with no event, or with no event of its move, is
    // refused.
    let silent = transition::apply(application.pool(), task, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step_with("underway", Vec::new()))
    })
    .await;
    assert!(matches!(
        silent,
        Err(TransitionError::Write(ExecutionError::Unrecorded))
    ));
    let unmoved = transition::apply(application.pool(), task, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step_with("underway", vec![events::context(0, "lactate")]))
    })
    .await;
    assert!(matches!(
        unmoved,
        Err(TransitionError::Write(ExecutionError::Mismatch))
    ));
    // A move of a task execution to a state the record does not reach is
    // refused.
    let unwritten = transition::apply(application.pool(), task, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step_with(
            "available",
            vec![moved(0, item(), "commence", "underway")],
        ))
    })
    .await;
    assert!(matches!(
        unwritten,
        Err(TransitionError::Write(ExecutionError::Mismatch))
    ));
    let missing = transition::apply(application.pool(), ITEM_NAMED, 0, RECORDING, |_| {
        Ok::<_, std::io::Error>(step("commence", "underway"))
    })
    .await;
    assert!(matches!(missing, Err(TransitionError::NotFound)));
    let version: i64 = sqlx::query_scalar("SELECT row_version FROM item_execution")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(0, version, "the task did not move");
    assert_eq!(Vec::<history::Row>::new(), moves_after_seed(&owner).await);
}

#[tokio::test]
async fn an_event_built_for_another_sequence_number_is_refused() {
    if !admitted("an_event_built_for_another_sequence_number_is_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut tx = application.pool().begin().await.unwrap();
    let renumbered = history::append_event(
        &mut tx,
        EventTarget {
            instance_id: INSTANCE,
            data_category: history::Category::Named("default"),
            subject: None,
        },
        |sequence| events::context(sequence + 1, "lactate"),
    )
    .await;
    assert!(matches!(
        renumbered,
        Err(HistoryError::Sequence {
            expected: 1,
            found: 2
        })
    ));
}

const EHR: &str = records::EHR;

/// Appends the execution's creation, sealed under `key`, a move and a
/// context change, both in the clear.
async fn three_rows(application: &Store, key: &SubjectKey) {
    let mut tx = application.pool().begin().await.unwrap();
    let target = EventTarget {
        instance_id: INSTANCE,
        data_category: history::Category::Named("default"),
        subject: Some(key),
    };
    history::append_event(&mut tx, target, |sequence| {
        events::created(sequence, INSTANCE, EHR, None)
    })
    .await
    .unwrap();
    history::append_event(&mut tx, target, |sequence| {
        moved(sequence, ITEM_NAMED, "enable", "available")
    })
    .await
    .unwrap();
    history::append_event(&mut tx, target, |sequence| {
        events::context(sequence, "risk")
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn history_rows_carry_the_proc_events_and_verify() {
    if !admitted("history_rows_carry_the_proc_events_and_verify") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&application).await;
    three_rows(&application, &key).await;
    let rows = history::rows(application.pool(), INSTANCE).await.unwrap();
    assert_eq!(
        vec!["RECORD_EVENT", "TASK_TRANSITION_EVENT", "RECORD_EVENT"],
        rows.iter()
            .map(|row| row.event_kind.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        Some(key.key_id()),
        rows[0].key_id,
        "the creation names the subject"
    );
    assert_eq!(Some("aes-256-gcm"), rows[0].seal_algorithm.as_deref());
    let opened = key
        .open(history::BODY_COLUMN, "aes-256-gcm", &rows[0].body)
        .unwrap();
    assert_eq!(
        Some(events::created(1, INSTANCE, EHR, None)),
        history::decode(&rows[0].event_kind, &opened).unwrap()
    );
    assert_eq!(
        Some(moved(2, ITEM_NAMED, "enable", "available")),
        history::decode(&rows[1].event_kind, &rows[1].body).unwrap()
    );
    assert_eq!(None, rows[2].key_id, "a context change names no subject");
    assert!(rows.iter().all(|row| row.hash_algorithm == "sha-256"));
    let head = history::verify(application.pool(), INSTANCE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((3, rows[2].chain_hash), (head.seq, head.chain_hash));
}

async fn chain_error(store: &Store) -> ChainError {
    match history::verify(store.pool(), INSTANCE).await {
        Err(HistoryError::Chain(error)) => error,
        other => panic!("the chain check fails: {other:?}"),
    }
}

#[tokio::test]
async fn a_removed_or_altered_history_row_is_detected_by_the_chain_check() {
    if !admitted("a_removed_or_altered_history_row_is_detected_by_the_chain_check") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    three_rows(
        &application,
        &crate::support::subject_key(&application).await,
    )
    .await;

    // A history row is never changed, so an alteration is a removal and a
    // forged insert, done here with the triggers off.
    run(
        &owner,
        format!(
            "ALTER TABLE history DISABLE TRIGGER history_immutable; \
             UPDATE history SET body = '\\x7b7d' WHERE instance_id = '{INSTANCE}' AND seq = 2; \
             ALTER TABLE history ENABLE TRIGGER history_immutable"
        ),
    )
    .await
    .unwrap();
    assert_eq!(ChainError::Altered { seq: 2 }, chain_error(&owner).await);

    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{INSTANCE}' AND seq = 2"),
    )
    .await
    .unwrap();
    assert_eq!(
        ChainError::Gap {
            expected: 2,
            found: 3
        },
        chain_error(&owner).await
    );

    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{INSTANCE}' AND seq = 1"),
    )
    .await
    .unwrap();
    assert_eq!(
        ChainError::Gap {
            expected: 1,
            found: 3
        },
        chain_error(&owner).await
    );
}

#[tokio::test]
async fn the_chain_check_refuses_a_row_under_an_algorithm_it_does_not_accept() {
    if !admitted("the_chain_check_refuses_a_row_under_an_algorithm_it_does_not_accept") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    three_rows(
        &application,
        &crate::support::subject_key(&application).await,
    )
    .await;
    // A row a later build wrote under SHA-384, which this build refuses.
    run(
        &owner,
        format!(
            "ALTER TABLE history DROP CONSTRAINT history_hash_algorithm; \
             ALTER TABLE history DISABLE TRIGGER history_immutable; \
             UPDATE history SET hash_algorithm = 'sha-384' WHERE instance_id = '{INSTANCE}' AND seq = 3; \
             ALTER TABLE history ENABLE TRIGGER history_immutable"
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        ChainError::UnknownAlgorithm { seq: 3 },
        chain_error(&owner).await
    );
}
