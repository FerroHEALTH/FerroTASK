// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt switches of a recall: each halt and release journalled and read
//! in force at once, a halt taken during a sink outage and in safe mode
//! while a release is not, safe mode holding the global halt, and two
//! replicas halting and releasing at once leaving the journal in commit
//! order, which a replay into another store follows to the same state.

use ferrotask_store::halt::{Change, HaltError, Halts, Scope, in_force, set};
use ferrotask_store::journal::publish::{Outcome, publish};
use ferrotask_store::journal::replay::{Replayed, replay};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::journal::{JournalError, SinkView};
use ferrotask_store::store::Store;

use crate::journal_sink::{POLICY, UNREAD, application, highest, keyring, sink};
use crate::support::{admitted, application_store, login_as, migrated, reconnect, run};

const ARTEFACT: [u8; 32] = crate::support::EMPTY_OBJECT;

async fn change(
    store: &Store,
    view: SinkView,
    scope: Scope,
    halted: bool,
    who: &str,
) -> Result<i64, HaltError> {
    let mut tx = store.pool().begin().await.unwrap();
    let appended = set(
        &mut tx,
        application(),
        view,
        Change {
            scope,
            halted,
            set_by: who,
            reason: "recall",
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(appended.seq)
}

async fn halts(store: &Store) -> Halts {
    let mut connection = store.pool().acquire().await.unwrap();
    in_force(&mut connection).await.unwrap()
}

/// Uploads the artefact a per-artefact halt names.
async fn artefact(owner: &Store) {
    run(
        owner,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, \
         uploader, journal_entry) VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'cds', 'g', '1', \
         '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_halt_and_its_release_take_effect_at_once_with_their_journal_entries() {
    if !admitted("a_halt_and_its_release_take_effect_at_once_with_their_journal_entries") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    artefact(&owner).await;
    assert!(!halts(&store).await.halts(&ARTEFACT), "nothing halted");
    change(
        &store,
        UNREAD,
        Scope::Artefact(ARTEFACT),
        true,
        "approver-1",
    )
    .await
    .unwrap();
    let held = halts(&store).await;
    assert!(held.halts(&ARTEFACT), "the artefact is halted at once");
    assert!(!held.halts(&[0xbb; 32]), "another artefact is not");
    change(&store, UNREAD, Scope::Global, true, "admin-1")
        .await
        .unwrap();
    assert!(
        halts(&store).await.halts(&[0xbb; 32]),
        "the global halt holds every artefact"
    );
    change(&store, UNREAD, Scope::Global, false, "admin-1")
        .await
        .unwrap();
    change(
        &store,
        UNREAD,
        Scope::Artefact(ARTEFACT),
        false,
        "approver-1",
    )
    .await
    .unwrap();
    assert_eq!(Halts::default(), halts(&store).await, "both released");
    let journalled: Vec<(String, bool)> = sqlx::query_as(
        "SELECT convert_from(o.entry, 'UTF8')::jsonb #>> '{entry,type}', h.halted \
         FROM halt h JOIN journal_outbox o ON o.entry_hash = h.journal_entry ORDER BY o.seq",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            ("halt".to_owned(), true),
            ("halt".to_owned(), true),
            ("halt_release".to_owned(), false),
            ("halt_release".to_owned(), false),
        ],
        journalled,
        "each halt and release names its journal entry"
    );
}

#[tokio::test]
async fn during_an_outage_and_in_safe_mode_a_halt_is_taken_and_a_release_is_not() {
    if !admitted("during_an_outage_and_in_safe_mode_a_halt_is_taken_and_a_release_is_not") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    artefact(&owner).await;
    let outage = SinkView {
        highest: None,
        writable: false,
    };
    change(&store, outage, Scope::Global, true, "admin-1")
        .await
        .expect("a halt during an outage");
    let refused = change(&store, outage, Scope::Global, false, "admin-1")
        .await
        .unwrap_err();
    assert!(
        matches!(refused, HaltError::Journal(JournalError::SinkUnavailable)),
        "{refused:?}"
    );
    change(&store, UNREAD, Scope::Global, false, "admin-1")
        .await
        .unwrap();

    enter_safe_mode(store.pool(), application(), None)
        .await
        .unwrap();
    let held = halts(&store).await;
    assert!(
        held.safe_mode && held.all(),
        "safe mode holds the global halt"
    );
    assert!(!held.global, "with its switch off");
    change(
        &store,
        UNREAD,
        Scope::Artefact(ARTEFACT),
        true,
        "approver-1",
    )
    .await
    .expect("a halt in safe mode");
    let refused = change(
        &store,
        UNREAD,
        Scope::Artefact(ARTEFACT),
        false,
        "approver-1",
    )
    .await
    .unwrap_err();
    assert!(
        matches!(refused, HaltError::Journal(JournalError::SafeMode)),
        "a release waits for the lift: {refused:?}"
    );
}

#[tokio::test]
async fn two_replicas_halting_and_releasing_at_once_leave_the_journal_in_commit_order() {
    if !admitted("two_replicas_halting_and_releasing_at_once_leave_the_journal_in_commit_order") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let one = login_as(&postgres, &owner, "ferrotask_application").await;
    let other = reconnect(&postgres, "ferrotask_application").await;
    let (_directory, sink) = sink();
    let racers: Vec<_> = (0..8)
        .map(|n| {
            let store = if n % 2 == 0 {
                one.clone()
            } else {
                other.clone()
            };
            tokio::spawn(async move {
                change(
                    &store,
                    UNREAD,
                    Scope::Global,
                    n % 3 != 0,
                    &format!("replica-{n}"),
                )
                .await
                .unwrap()
            })
        })
        .collect();
    for racer in racers {
        racer.await.unwrap();
    }
    let run_out = publish(one.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Clean, run_out.outcome);
    let in_order: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT o.seq, h.halt_id FROM halt h JOIN journal_outbox o ON o.entry_hash = h.journal_entry \
         ORDER BY o.seq",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert!(
        in_order.windows(2).all(|pair| pair[0].1 < pair[1].1),
        "journal order is commit order: {in_order:?}"
    );
    let state = halts(&one).await;
    let rows = halt_rows(&owner).await;

    // Another store, restored with none of it, replays the journal to the
    // same state.
    let (other_postgres, other_owner) = migrated().await;
    let restored = login_as(&other_postgres, &other_owner, "ferrotask_application").await;
    enter_safe_mode(restored.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let report = replay(
        restored.pool(),
        &sink,
        &keyring(),
        &crate::support::Served::default(),
    )
    .await
    .unwrap();
    assert!(
        report
            .entries
            .iter()
            .all(|(_, replayed)| *replayed == Replayed::Applied),
        "{report:?}"
    );
    assert_eq!(
        rows,
        halt_rows(&other_owner).await,
        "the same halt rows in the same order"
    );
    assert_eq!(
        state.global,
        halts(&restored).await.global,
        "the same global switch"
    );
}

async fn halt_rows(owner: &Store) -> Vec<(bool, String, Vec<u8>)> {
    sqlx::query_as("SELECT halted, set_by, journal_entry FROM halt ORDER BY halt_id")
        .fetch_all(owner.pool())
        .await
        .unwrap()
}
