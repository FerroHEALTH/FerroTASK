// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Safe mode is left only when the sink was read whole at the lift, its
//! journal verifies and every erasure in it is in force in the store
//! (`docs/architecture.md` sections 8.5 and 25.1, under GDPR Art 17(1)).

use ferrotask_store::erasure_replay::erasure_replay;
use ferrotask_store::journal::EntryType;
use ferrotask_store::journal::gap::{Accepted, GapError, accept_gap, find_gap};
use ferrotask_store::privacy::{Journal, Origin, request};
use ferrotask_store::sink::SINK_LOCK;
use ferrotask_testkit::containers::Postgres;
use uuid::Uuid;

use super::forks::run_owner_outbox_row;
use super::*;

const EHRS: [&str; 2] = [
    "6d1f2e3a-4b5c-4d6e-8f70-81a2b3c4d5e6",
    "7e2a3b4c-5d6e-4f70-8192-a3b4c5d6e7f8",
];

/// A store whose entry 1 is published, with the logins a restore takes.
struct Case {
    owner: Store,
    application: Store,
    privacy: Store,
    signer: Store,
    sink: Sink,
    directory: TempDir,
    _postgres: Postgres,
}

async fn case() -> Case {
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (directory, sink) = sink();
    let case = Case {
        owner,
        application,
        privacy,
        signer,
        sink,
        directory,
        _postgres: postgres,
    };
    commit(&case.application, super::application(), &setting(1), UNREAD)
        .await
        .unwrap();
    highest_after_publish(&case.application, &case.sink).await;
    case
}

impl Case {
    /// Makes the key of each of [`EHRS`] and journals its erasure request
    /// under `key`, a journal key of the privacy role: entries 2 and 3,
    /// published.
    async fn requested(&self, key: &RoleKey) -> [Uuid; 2] {
        let lookup = ferrotask_store::seal::LookupKeys::new(vec![
            ferrotask_store::seal::LookupKey::new("lookup-a", &[0x6c; 32]).unwrap(),
        ])
        .unwrap();
        let kek = ferrotask_store::seal::Kek::new("kek-1", &[0x4b; 32]).unwrap();
        let mut keys = [Uuid::nil(); 2];
        for (held, ehr) in keys.iter_mut().zip(EHRS) {
            *held = ferrotask_store::subject::key_for(self.application.pool(), ehr, &lookup, &kek)
                .await
                .unwrap()
                .key_id();
            let mut tx = self.privacy.pool().begin().await.unwrap();
            let journal = Journal {
                signer: key,
                view: UNREAD,
            };
            request(&mut tx, journal, *held, Origin::PrivacyRequest)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
        highest_after_publish(&self.application, &self.sink).await;
        keys
    }

    /// Rolls the store back to just after entry 1, as a restore of a backup
    /// made then does: both subjects have their keys again.
    async fn rolled_back(&self) {
        run(
            &self.owner,
            "DELETE FROM journal_outbox WHERE seq > 1; DELETE FROM erasure_request; \
             UPDATE journal_head SET seq = 1, \
               entry_hash = (SELECT entry_hash FROM journal_outbox WHERE seq = 1)",
        )
        .await
        .unwrap();
    }

    /// Enters safe mode as a replica does that last read `sink` of the sink.
    async fn entered(&self, sink: Option<SinkHead>) {
        enter_safe_mode(self.application.pool(), super::application(), sink)
            .await
            .unwrap()
            .unwrap();
    }

    /// Writes the restore epoch, as the signer role does.
    async fn anchored(&self) {
        ferrotask_store::restore::restore_anchor(
            self.owner.pool(),
            &self.sink,
            &crate::anchor::TestKey::new(),
            signer(),
            POLICY,
        )
        .await
        .unwrap();
    }

    async fn lift(&self) -> Result<Lifted, LiftError> {
        lift(&self.application, &self.sink).await
    }

    /// Runs `erasure replay` over the erasures `keys` reads in the sink and
    /// returns whom it erased.
    async fn erased_again(&self, keys: &Keyring) -> Vec<Uuid> {
        let journal = Journal {
            signer: privacy(),
            view: SinkView {
                highest: highest(&self.sink).await,
                writable: true,
            },
        };
        let named = erasures_of(&self.sink, keys).await.unwrap();
        let mut erased = erasure_replay(self.privacy.pool(), journal, &named)
            .await
            .unwrap()
            .erased;
        erased.sort_unstable();
        erased
    }

    async fn accept(&self, sink: &Sink, by: (&str, &str)) -> Result<Accepted, GapError> {
        accept_gap(self.signer.pool(), sink, &keyring(), signer(), POLICY, by).await
    }
}

fn sorted(mut keys: [Uuid; 2]) -> Vec<Uuid> {
    keys.sort_unstable();
    keys.to_vec()
}

#[tokio::test]
async fn safe_mode_stays_while_an_erasure_of_the_lost_window_is_not_in_force() {
    if !admitted("safe_mode_stays_while_an_erasure_of_the_lost_window_is_not_in_force") {
        return;
    }
    let case = case().await;
    let keys = case.requested(privacy()).await;
    case.rolled_back().await;
    case.entered(highest(&case.sink).await).await;
    let report = replayed(case.application.pool(), &case.sink).await.unwrap();
    assert_eq!(
        vec![(2, Replayed::LeftToPrivacy), (3, Replayed::LeftToPrivacy)],
        report.entries
    );
    case.anchored().await;

    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    assert!(
        refused.to_string().contains("ferrotask erasure replay"),
        "the refusal names what to run: {refused}"
    );
    assert_eq!(sorted(keys), case.erased_again(&keyring()).await);
    case.lift()
        .await
        .expect("the lift once the erasures are in force");
}

#[tokio::test]
async fn safe_mode_entered_with_the_sink_unread_stays_for_the_fork_and_then_for_the_erasures() {
    if !admitted(
        "safe_mode_entered_with_the_sink_unread_stays_for_the_fork_and_then_for_the_erasures",
    ) {
        return;
    }
    let case = case().await;
    let keys = case.requested(privacy()).await;
    case.rolled_back().await;
    // The sink is down at the restore, so nothing says the store is behind it.
    case.entered(None).await;
    case.anchored().await;

    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Fork(2)), "{refused:?}");
    resolve_fork(case.signer.pool(), &case.sink, signer(), POLICY)
        .await
        .unwrap();
    replayed(case.application.pool(), &case.sink).await.unwrap();
    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    assert_eq!(sorted(keys), case.erased_again(&keyring()).await);
    case.lift()
        .await
        .expect("the lift once the erasures are in force");
}

#[tokio::test]
async fn an_erasure_under_a_retired_key_holds_the_lift_until_its_certificate_is_named() {
    if !admitted("an_erasure_under_a_retired_key_holds_the_lift_until_its_certificate_is_named") {
        return;
    }
    let case = case().await;
    let retired = RoleKey {
        role: SigningRole::Privacy,
        key: Key::generate(&["FerroTASK retired journal <journal@ferrotask.invalid>"]).unwrap(),
    };
    let keys = case.requested(&retired).await;
    case.rolled_back().await;
    case.entered(highest(&case.sink).await).await;
    let report = replayed(case.application.pool(), &case.sink).await.unwrap();
    assert_eq!(
        vec![
            (2, Replayed::Refused(Refusal::WrongRoleKey)),
            (3, Replayed::Refused(Refusal::WrongRoleKey))
        ],
        report.entries
    );
    case.anchored().await;

    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(
            refused,
            LiftError::Chain(ChainError::Refused {
                seq: 2,
                refusal: Refusal::WrongRoleKey
            })
        ),
        "{refused:?}"
    );
    let gap = find_gap(case.signer.pool(), &case.sink, &keyring())
        .await
        .unwrap();
    assert_eq!(
        vec![
            (2, Some(EntryType::ErasureRequest)),
            (3, Some(EntryType::ErasureRequest))
        ],
        gap.refused
            .iter()
            .map(|entry| (entry.seq, entry.claims))
            .collect::<Vec<_>>(),
        "what an acceptance would cover says that it claims to be an erasure"
    );

    let whole = keyring().with_retired(SigningRole::Privacy, retired.certificate());
    let lift = || {
        lift_safe_mode(
            case.application.pool(),
            &case.sink,
            &whole,
            super::application(),
            "operator",
        )
    };
    let refused = lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    assert_eq!(sorted(keys), case.erased_again(&whole).await);
    lift()
        .await
        .expect("the lift once the retired key's erasures are in force");
}

#[tokio::test]
async fn safe_mode_stays_for_an_erasure_that_was_queued_when_the_backup_was_made() {
    if !admitted("safe_mode_stays_for_an_erasure_that_was_queued_when_the_backup_was_made") {
        return;
    }
    let case = case().await;
    // The backup holds both requests, still queued; they ran after it.
    let keys = case.requested(privacy()).await;
    case.entered(highest(&case.sink).await).await;
    case.anchored().await;

    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    assert_eq!(sorted(keys), case.erased_again(&keyring()).await);
    case.lift()
        .await
        .expect("the lift once the queue is drained");
}

#[tokio::test]
async fn safe_mode_stays_for_an_erase_event_that_waits_for_the_journal() {
    if !admitted("safe_mode_stays_for_an_erase_event_that_waits_for_the_journal") {
        return;
    }
    let case = case().await;
    let keys = case.requested(privacy()).await;
    assert_eq!(
        2,
        ferrotask_store::erasure::erase_pending(case.privacy.pool())
            .await
            .unwrap()
            .len()
    );
    let lookup = ferrotask_store::seal::LookupKeys::new(vec![
        ferrotask_store::seal::LookupKey::new("lookup-a", &[0x6c; 32]).unwrap(),
    ])
    .unwrap();
    let kek = ferrotask_store::seal::Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let parked = ferrotask_store::subject::key_for(case.owner.pool(), EHRS[0], &lookup, &kek)
        .await
        .unwrap()
        .key_id();
    assert!(
        !keys.contains(&parked),
        "the EHR has a key of its own again"
    );
    run(
        &case.owner,
        format!(
            "INSERT INTO erase_event_pending (feed_domain, feed_seq, key_id) \
             VALUES ('ehr', 7, '{parked}')"
        ),
    )
    .await
    .unwrap();
    case.entered(highest(&case.sink).await).await;
    case.anchored().await;

    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(1)), "{refused:?}");
    let mut tx = case.privacy.pool().begin().await.unwrap();
    let journal = Journal {
        signer: privacy(),
        view: SinkView {
            highest: highest(&case.sink).await,
            writable: true,
        },
    };
    request(&mut tx, journal, parked, Origin::PrivacyRequest)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    ferrotask_store::erasure::erase_pending(case.privacy.pool())
        .await
        .unwrap();
    case.lift().await.expect("the lift once the key is gone");
}

#[tokio::test]
async fn a_lost_sink_is_passed_only_by_an_acceptance_with_a_name_and_a_reason() {
    if !admitted("a_lost_sink_is_passed_only_by_an_acceptance_with_a_name_and_a_reason") {
        return;
    }
    let mut case = case().await;
    commit(&case.application, super::application(), &setting(2), UNREAD)
        .await
        .unwrap();
    highest_after_publish(&case.application, &case.sink).await;
    let (_empty, lost) = sink();
    case.sink = lost;
    case.entered(None).await;
    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(refused, LiftError::Lost { published: 2 }),
        "{refused:?}"
    );
    assert!(
        refused.to_string().contains("ferrotask journal accept-gap"),
        "the refusal names the act that accepts the gap: {refused}"
    );

    let nameless = case.accept(&case.sink, (" ", "the disk is gone")).await;
    assert!(matches!(nameless, Err(GapError::NoName)), "{nameless:?}");
    let reasonless = case.accept(&case.sink, ("officer-1", " ")).await;
    assert!(
        matches!(reasonless, Err(GapError::NoReason)),
        "{reasonless:?}"
    );
    let accepted = case
        .accept(&case.sink, ("officer-1", "the disk is gone"))
        .await
        .unwrap();
    assert_eq!(
        2, accepted.begun_with,
        "the journal begins with what is held"
    );
    assert_eq!(Outcome::Clean, accepted.published.outcome);
    let report = ferrotask_store::recovery::report(case.application.pool())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        vec![(accepted.entry, "officer-1", "the disk is gone")],
        report
            .accepted_gaps
            .iter()
            .map(|gap| (gap.seq, gap.accepted_by.as_str(), gap.reason.as_str()))
            .collect::<Vec<_>>(),
        "the acceptance stands in the journal and the restore report"
    );
    let again = find_gap(case.signer.pool(), &case.sink, &keyring()).await;
    assert!(matches!(again, Err(GapError::NoGap)), "{again:?}");
    case.anchored().await;
    case.lift()
        .await
        .expect("the lift once the gap is accepted by name");
}

#[tokio::test]
async fn an_acceptance_counts_for_the_safe_mode_it_was_made_in() {
    if !admitted("an_acceptance_counts_for_the_safe_mode_it_was_made_in") {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let stray = RoleKey {
        role: SigningRole::Application,
        key: Key::generate(&["FerroTASK stray journal <journal@ferrotask.invalid>"]).unwrap(),
    };
    case.sink
        .append(&Record::Journal(record(
            &stray,
            "application",
            2,
            Some(first),
            &setting(2),
        )))
        .await
        .unwrap();
    case.entered(highest(&case.sink).await).await;
    replayed(case.application.pool(), &case.sink).await.unwrap();
    case.anchored().await;
    let unread = |refused: &LiftError| {
        matches!(
            refused,
            LiftError::Chain(ChainError::Refused { seq: 2, .. })
        )
    };
    let refused = case.lift().await.unwrap_err();
    assert!(unread(&refused), "{refused:?}");
    let accepted = case
        .accept(&case.sink, ("officer-1", "read by hand"))
        .await
        .unwrap();
    assert_eq!(0, accepted.begun_with, "the sink lacks nothing");
    case.lift()
        .await
        .expect("the lift once the entry is accepted by name");
    let lifted = highest_after_publish(&case.application, &case.sink).await;

    case.entered(lifted).await;
    case.anchored().await;
    let refused = case.lift().await.unwrap_err();
    assert!(unread(&refused), "a later restore asks again: {refused:?}");
}

#[tokio::test]
async fn a_publish_beside_the_read_is_no_gap() {
    if !admitted("a_publish_beside_the_read_is_no_gap") {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let second = record(
        super::application(),
        "application",
        2,
        Some(first),
        &setting(2),
    );
    run_owner_outbox_row(&case.owner, 2, &second).await;
    // Another process publishes entry 2, holding the sink lock over both writes.
    let mut publisher = case.application.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *publisher)
        .await
        .unwrap();
    let (pool, sink) = (
        case.signer.pool().clone(),
        Sink::File(FileSink::new(case.directory.path())),
    );
    let reading = tokio::spawn(async move { find_gap(&pool, &sink, &keyring()).await });
    waits(&case.owner).await;
    case.sink.append(&Record::Journal(second)).await.unwrap();
    sqlx::query("UPDATE journal_outbox SET published_at = clock_timestamp() WHERE seq = 2")
        .execute(&mut *publisher)
        .await
        .unwrap();
    publisher.commit().await.unwrap();
    let found = reading.await.unwrap();
    assert!(matches!(found, Err(GapError::NoGap)), "{found:?}");
}

/// Returns once a session waits for another's lock.
async fn waits(owner: &Store) {
    for _ in 0..100_000 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE cardinality(pg_blocking_pids(pid)) > 0",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the read does not wait for the publisher");
}
