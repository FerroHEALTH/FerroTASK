// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Safe mode is left only when the sink was read to its last record, its
//! journal verifies and every erasure in it is in force in the store
//! (`docs/architecture.md` sections 8.5 and 25.1, under GDPR Art 17(1)).

use ferrotask_store::erasure_replay::erasure_replay;
use ferrotask_store::journal::EntryType;
use ferrotask_store::journal::gap::{Accepted, GapError, accept_gap, find_gap};
use ferrotask_store::journal::lift::UnknownKey;
use ferrotask_store::privacy::{Journal, Origin, request};
use ferrotask_testkit::containers::Postgres;
use uuid::Uuid;

use super::*;

const EHRS: [&str; 2] = [
    "6d1f2e3a-4b5c-4d6e-8f70-81a2b3c4d5e6",
    "7e2a3b4c-5d6e-4f70-8192-a3b4c5d6e7f8",
];

/// A store whose entry 1 is published, with the logins a restore takes.
pub(super) struct Case {
    pub(super) owner: Store,
    pub(super) application: Store,
    pub(super) privacy: Store,
    pub(super) signer: Store,
    pub(super) sink: Sink,
    pub(super) directory: TempDir,
    _postgres: Postgres,
}

pub(super) async fn case() -> Case {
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
    pub(super) async fn requested(&self, key: &RoleKey) -> [Uuid; 2] {
        let keys = self.committed(key).await;
        highest_after_publish(&self.application, &self.sink).await;
        keys
    }

    /// As [`Case::requested`], with neither entry published.
    pub(super) async fn committed(&self, key: &RoleKey) -> [Uuid; 2] {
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
        keys
    }

    /// Rolls the store back to just after entry 1, as a restore of a backup
    /// made then does: both subjects have their keys again.
    pub(super) async fn rolled_back(&self) {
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
    pub(super) async fn entered(&self, sink: Option<SinkHead>) {
        enter_safe_mode(self.application.pool(), application(), sink)
            .await
            .unwrap()
            .unwrap();
    }

    /// Writes the restore epoch, as the signer role does.
    pub(super) async fn anchored(&self) {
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

    pub(super) async fn lift(&self) -> Result<Lifted, LiftError> {
        lift(&self.application, &self.sink).await
    }

    /// Runs `erasure replay` over the erasures `keys` reads in the sink and
    /// returns whom it erased.
    pub(super) async fn erased_again(&self, keys: &Keyring) -> Vec<Uuid> {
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

    pub(super) async fn lift_under(&self, keys: &Keyring) -> Result<Lifted, LiftError> {
        lift_under(&self.application, &self.sink, keys).await
    }

    /// Replays the window under `keys`.
    pub(super) async fn replayed_under(&self, keys: &Keyring) -> Result<Report, ReplayError> {
        let served = crate::support::Served::default();
        replay(self.application.pool(), &self.sink, keys, &served).await
    }

    pub(super) async fn accept(&self, sink: &Sink, by: (&str, &str)) -> Result<Accepted, GapError> {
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
    let waits = replayed(case.application.pool(), &case.sink).await;
    assert!(
        matches!(&waits, Err(ReplayError::UnknownKey(at)) if at.seq == 2 && at.readable == 2),
        "{waits:?}"
    );
    case.anchored().await;

    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(
            refused,
            LiftError::UnknownKey(UnknownKey {
                seq: 2,
                readable: 2,
                ..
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
    assert_eq!(
        vec![(2, Replayed::LeftToPrivacy), (3, Replayed::LeftToPrivacy)],
        case.replayed_under(&whole).await.unwrap().entries
    );
    let refused = case.lift_under(&whole).await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    assert_eq!(sorted(keys), case.erased_again(&whole).await);
    case.lift_under(&whole)
        .await
        .expect("the lift once the retired key's erasures are in force");
}

#[tokio::test]
async fn the_erasures_behind_an_unknown_key_are_counted_and_made_again() {
    if !admitted("the_erasures_behind_an_unknown_key_are_counted_and_made_again") {
        return;
    }
    let case = case().await;
    let stray = RoleKey {
        role: SigningRole::Application,
        key: Key::generate(&["FerroTASK stray journal <journal@ferrotask.invalid>"]).unwrap(),
    };
    let view = SinkView {
        highest: highest(&case.sink).await,
        writable: true,
    };
    commit(&case.application, &stray, &global("halt"), view)
        .await
        .unwrap();
    let keys = case.requested(privacy()).await;
    case.rolled_back().await;
    case.entered(highest(&case.sink).await).await;
    let waits = UnknownKey {
        seq: 2,
        key: hex::encode(stray.fingerprint()),
        readable: 2,
    };
    let replay = replayed(case.application.pool(), &case.sink).await;
    assert!(
        matches!(&replay, Err(ReplayError::UnknownKey(at)) if *at == waits),
        "{replay:?}"
    );
    case.anchored().await;
    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(&refused, LiftError::UnknownKey(at) if *at == waits),
        "{refused:?}"
    );
    let left = lift_safe_mode(
        case.application.pool(),
        &case.sink,
        application(),
        "operator-1",
    )
    .await
    .unwrap_err()
    .to_string();
    for told in [
        "entry 2 of the journal sink",
        waits.key.as_str(),
        "2 patients",
        "journal_certificates_file",
        "ferrotask journal accept-gap --by",
        "--apply",
        "ferrotask erasure replay",
    ] {
        assert!(left.contains(told), "the lift says {told}: {left}");
    }

    case.accept(&case.sink, ("officer-1", "the key is lost"))
        .await
        .unwrap();
    assert_eq!(
        vec![
            (2, Replayed::Refused(Refusal::UnknownKey)),
            (3, Replayed::LeftToPrivacy),
            (4, Replayed::LeftToPrivacy)
        ],
        replayed(case.application.pool(), &case.sink)
            .await
            .unwrap()
            .entries
    );
    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    assert_eq!(sorted(keys), case.erased_again(&keyring()).await);
    case.lift()
        .await
        .expect("the lift once the erasures behind the entry are in force");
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

/// A halt or a halt release of every artefact as a journal entry.
pub(super) fn global(kind: &str) -> Box<RawValue> {
    RawValue::from_string(format!(
        r#"{{"type":"{kind}","scope":"global","artefact_hash":null,"set_by":"clinician-1","reason":"a recall of the guideline"}}"#
    ))
    .unwrap()
}

#[tokio::test]
async fn a_halt_under_a_retired_key_is_in_force_once_its_certificate_is_named() {
    if !admitted("a_halt_under_a_retired_key_is_in_force_once_its_certificate_is_named") {
        return;
    }
    let case = case().await;
    let retired = RoleKey {
        role: SigningRole::Application,
        key: Key::generate(&["FerroTASK retired journal <journal@ferrotask.invalid>"]).unwrap(),
    };
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let released = record(
        &retired,
        "application",
        2,
        Some(first),
        &global("halt_release"),
    );
    let halted = record(
        application(),
        "application",
        3,
        Some(released.entry_hash),
        &global("halt"),
    );
    case.sink.append(&Record::Journal(released)).await.unwrap();
    case.sink.append(&Record::Journal(halted)).await.unwrap();
    case.entered(highest(&case.sink).await).await;
    case.anchored().await;
    let waits = replayed(case.application.pool(), &case.sink).await;
    assert!(
        matches!(&waits, Err(ReplayError::UnknownKey(at)) if at.seq == 2 && at.readable == 0),
        "the replay waits for the certificate, so each change is applied in its order: {waits:?}"
    );
    let refused = case.lift().await.unwrap_err();
    assert!(
        matches!(
            refused,
            LiftError::UnknownKey(UnknownKey {
                seq: 2,
                readable: 0,
                ..
            })
        ),
        "{refused:?}"
    );

    let whole = keyring().with_retired(SigningRole::Application, retired.certificate());
    let report = case.replayed_under(&whole).await.unwrap();
    assert_eq!(
        vec![(2, Replayed::Applied), (3, Replayed::Applied)],
        report.entries
    );
    case.lift_under(&whole).await.unwrap();
    let mut connection = case.application.pool().acquire().await.unwrap();
    assert!(
        ferrotask_store::halt::in_force(&mut connection)
            .await
            .unwrap()
            .global,
        "the halt came after the release and holds again"
    );
}

#[tokio::test]
async fn the_lift_reads_the_last_record_of_the_sink_alone() {
    if !admitted("the_lift_reads_the_last_record_of_the_sink_alone") {
        return;
    }
    let case = case().await;
    for n in 2..=40 {
        commit(&case.application, application(), &setting(n), UNREAD)
            .await
            .unwrap();
    }
    let read = highest_after_publish(&case.application, &case.sink).await;
    anchor(
        case.signer.pool(),
        &case.sink,
        signer(),
        SinkView {
            highest: read,
            writable: true,
        },
        POLICY,
        None,
    )
    .await
    .unwrap();
    case.entered(highest(&case.sink).await).await;
    case.anchored().await;
    let lift = || {
        lift_safe_mode(
            case.application.pool(),
            &case.sink,
            application(),
            "operator",
        )
    };
    let refused = lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Unread), "{refused:?}");
    read_sink(case.application.pool(), &case.sink, &keyring())
        .await
        .unwrap();

    commit(&case.application, application(), &typed("halt"), UNREAD)
        .await
        .unwrap();
    highest_after_publish(&case.application, &case.sink).await;
    let refused = lift().await.unwrap_err();
    assert!(
        matches!(refused, LiftError::Unread),
        "the sink holds an entry above the one it was read to: {refused:?}"
    );
    read_sink(case.application.pool(), &case.sink, &keyring())
        .await
        .unwrap();

    // The older segment, with the 40 entries, cannot be read from here on.
    let mut segments: Vec<_> = std::fs::read_dir(case.directory.path())
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    segments.sort();
    let [older, _] = segments.as_slice() else {
        panic!("the sink has two segments: {segments:?}")
    };
    std::fs::remove_file(older).unwrap();
    std::fs::create_dir_all(older).unwrap();
    case.sink
        .records()
        .await
        .expect_err("a reading of the whole sink fails");
    lift().await.expect("the lift reads the last record alone");
}

#[tokio::test]
async fn safe_mode_stays_for_an_erasure_a_fork_superseded() {
    if !admitted("safe_mode_stays_for_an_erasure_a_fork_superseded") {
        return;
    }
    let case = case().await;
    let first = highest(&case.sink).await.unwrap().entry_hash;
    let other = record(application(), "application", 2, Some(first), &setting(2));
    case.sink.append(&Record::Journal(other)).await.unwrap();
    // The store's own requests, entries 2 and 3, never reach the sink.
    case.committed(privacy()).await;
    let run = publish(case.application.pool(), &case.sink, POLICY)
        .await
        .unwrap();
    assert_eq!(Outcome::Fork { seq: 2 }, run.outcome);
    case.entered(run.highest).await;
    resolve_fork(case.signer.pool(), &case.sink, signer(), POLICY)
        .await
        .unwrap();
    replayed(case.application.pool(), &case.sink).await.unwrap();

    let refused = case.lift().await.unwrap_err();
    assert!(matches!(refused, LiftError::Erasures(2)), "{refused:?}");
    ferrotask_store::erasure::erase_pending(case.privacy.pool())
        .await
        .unwrap();
    case.lift()
        .await
        .expect("the lift once the store's own requests are carried out");
}
