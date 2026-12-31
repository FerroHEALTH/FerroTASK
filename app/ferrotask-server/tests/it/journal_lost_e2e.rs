// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A journal sink that is lost or an older copy, seen by a server
//! (`docs/architecture.md` sections 8.5 and 25.1): the check at its start
//! enters safe mode, and a running server's lift reads the sink as it is
//! then. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use std::path::Path;
use std::sync::Arc;

use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::halt::{HaltService, Refusal};
use ferrotask_server::journal::Lane;
use ferrotask_server::settings::rights::Person;
use ferrotask_store::halt::Scope;
use ferrotask_store::journal::check::{Finding, Restore};
use ferrotask_store::journal::gap::accept_gap;
use ferrotask_store::journal::lift::LiftError;

use crate::restore_drill_e2e::{POLICY, certified, file_sink, privacy_key, signer};
use crate::settings_e2e::{Stores, admin, admitted, seeded};

/// Removes every file of the sink at `directory`.
fn emptied(directory: &Path) {
    for file in std::fs::read_dir(directory).unwrap() {
        std::fs::remove_file(file.unwrap().path()).unwrap();
    }
}

/// Commits a global halt for `reason` and publishes it.
async fn published_halt(stores: &Stores, lane: &Arc<Lane>, reason: &str) {
    HaltService::new(
        stores.application.clone(),
        Arc::clone(lane),
        crate::access::memory().0,
    )
    .halt(
        &Person::new("clinician-1", [Role::ClinicalApprover]),
        Scope::Global,
        reason,
    )
    .await
    .unwrap();
    lane.pass(POLICY).await.unwrap();
}

#[tokio::test]
async fn a_server_that_starts_beside_an_empty_sink_enters_safe_mode() {
    if !admitted("a_server_that_starts_beside_an_empty_sink_enters_safe_mode") {
        return;
    }
    let stores = seeded().await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let published = lane.view().highest.unwrap().seq;
    emptied(stores.sink.path());

    let checked = stores.lane(&stores.application).check().await.unwrap();
    assert_eq!(
        Finding::Restore(Restore::JournalLost {
            published,
            sink: None
        }),
        checked.finding
    );
    assert!(checked.entered.is_some(), "the server enters safe mode");
}

#[tokio::test]
async fn a_server_that_starts_beside_an_older_copy_of_the_sink_enters_safe_mode() {
    if !admitted("a_server_that_starts_beside_an_older_copy_of_the_sink_enters_safe_mode") {
        return;
    }
    let stores = seeded().await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let older = lane.view().highest.unwrap().seq;
    let copy: Vec<_> = std::fs::read_dir(stores.sink.path())
        .unwrap()
        .map(|file| file.unwrap().path())
        .map(|path| (path.clone(), std::fs::read(path).unwrap()))
        .collect();
    published_halt(&stores, &lane, "a recall of the guideline").await;
    emptied(stores.sink.path());
    for (path, bytes) in copy {
        std::fs::write(path, bytes).unwrap();
    }

    let checked = stores.lane(&stores.application).check().await.unwrap();
    assert_eq!(
        Finding::Restore(Restore::JournalLost {
            published: older + 1,
            sink: Some(older)
        }),
        checked.finding
    );
    assert!(checked.entered.is_some(), "the server enters safe mode");
}

#[tokio::test]
async fn a_lift_reads_the_sink_as_it_is_then_and_the_lane_goes_on_from_there() {
    if !admitted("a_lift_reads_the_sink_as_it_is_then_and_the_lane_goes_on_from_there") {
        return;
    }
    let stores = seeded().await;
    let lane = stores.lane(&stores.application);
    published_halt(&stores, &lane, "a recall of the guideline").await;
    let (privacy, signer) = (privacy_key(), signer());
    let keys = certified(&privacy, &signer);
    ferrotask_store::restore::restore_anchor(
        stores.owner.pool(),
        &file_sink(&stores),
        &signer,
        &signer,
        POLICY,
    )
    .await
    .unwrap();
    lane.check().await.unwrap();
    // The sink is lost under the running server, which read it whole before.
    emptied(stores.sink.path());
    let halts = HaltService::new(
        stores.application.clone(),
        Arc::clone(&lane),
        crate::access::memory().0,
    );
    let unread = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(
        matches!(unread, Refusal::Journal(LiftError::Unread)),
        "no server read the sink since: {unread:?}"
    );
    let read = lane.read_sink(&keys).await;
    assert!(matches!(read, Err(LiftError::Lost { .. })), "{read:?}");
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(
        matches!(refused, Refusal::Journal(LiftError::Refused(_)))
            && refused.to_string().contains("ferrotask journal accept-gap"),
        "the lift says what the reading found and what to run: {refused:?}"
    );

    accept_gap(
        stores.owner.pool(),
        &file_sink(&stores),
        &keys,
        &signer,
        POLICY,
        ("officer-1", "the disk is gone"),
    )
    .await
    .unwrap();
    lane.read_sink(&keys).await.unwrap();
    let lifted = halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    assert_eq!(
        Some(lifted - 1),
        lane.view().highest.map(|head| head.seq),
        "the lane takes what the lift read"
    );
    let released = halts
        .release(&admin("admin-1"), Scope::Global, "the recall is over")
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();
    assert_eq!(
        (lifted + 1, Some(released)),
        (released, lane.view().highest.map(|head| head.seq)),
        "the journal goes on in the sink"
    );
}
