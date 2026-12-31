// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Which commit points a restore leaves in doubt (`docs/architecture.md`
//! section 9.4, "After a restore the CDR's silence is no proof"): each one
//! older than the newest epoch, until an operator releases it after that
//! epoch.

use ferrotask_store::commit::decision::{self, Decision, PointDecision};
use ferrotask_store::commit::{self, Failure, NewPoint, Owner};
use ferrotask_store::journal::{Appended, SinkView};
use serde_json::value::RawValue;

use super::*;
use crate::commit::{CALM, EXECUTION, claim_one, executions, held_decision, kek, lookup, point};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const DECISION: Uuid = Uuid::from_u128(0x0d11);

/// A store with a commit point's execution and decision record, one
/// checkpoint behind its sink.
struct Bed {
    roles: Roles,
    _directory: tempfile::TempDir,
    sink: Sink,
    key: TestKey,
}

impl Bed {
    async fn new() -> Self {
        let (roles, directory, sink, key) = restoring().await;
        executions(&roles.owner).await;
        held_decision(roles.application.pool(), DECISION).await;
        restored_behind(&roles, &sink, &key).await;
        Self {
            roles,
            _directory: directory,
            sink,
            key,
        }
    }

    /// Writes the intent of a point of `owner`.
    async fn intend(&self, owner: Owner<'_>) -> Uuid {
        let pool = self.roles.application.pool();
        let subject = subject::key_for(pool, EHR, &lookup(), &kek())
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let id = commit::record(
            &mut tx,
            &subject,
            &NewPoint {
                owner,
                ..point(EXECUTION, "k::point")
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn hold(&self, id: Uuid) {
        let mut tx = self.roles.application.pool().begin().await.unwrap();
        let failure = Failure {
            status: None,
            class: None,
            request_id: None,
        };
        commit::hold(&mut tx, id, &failure).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn release(&self, id: Uuid) -> Appended {
        let mut tx = self.roles.application.pool().begin().await.unwrap();
        let appended = decision::decide(
            &mut tx,
            application(),
            SinkView {
                highest: None,
                writable: true,
            },
            PointDecision {
                commit_id: id,
                decision: Decision::Release,
                decided_by: "operator",
                reason: "looked in the record",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        appended
    }

    /// Writes the epoch of a restore.
    async fn restore(&self) {
        restore_anchor(
            self.roles.signer.pool(),
            &self.sink,
            &self.key,
            signer(),
            POLICY,
        )
        .await
        .unwrap();
    }

    /// Whether the next claim finds its point in doubt.
    async fn in_doubt(&self) -> bool {
        let mut tx = self.roles.application.pool().begin().await.unwrap();
        let claimed = claim_one(&mut tx, &[], &CALM).await.unwrap().unwrap();
        claimed.restored
    }
}

/// An act of the decision record, whose newest input is of `caused_at`.
fn score(caused_at: Option<&str>) -> Owner<'static> {
    Owner::Decision {
        uid: DECISION,
        act: b"{}",
        caused_at: caused_at.map(|at| at.parse().unwrap()),
    }
}

#[tokio::test]
async fn a_point_not_reached_before_the_restore_is_in_doubt() {
    if !admitted("a_point_not_reached_before_the_restore_is_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    bed.intend(Owner::Execution(EXECUTION)).await;
    assert!(!bed.in_doubt().await, "no restore yet");
    bed.restore().await;
    assert!(bed.in_doubt().await);
}

#[tokio::test]
async fn a_point_released_before_the_restore_is_in_doubt() {
    if !admitted("a_point_released_before_the_restore_is_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    let id = bed.intend(Owner::Execution(EXECUTION)).await;
    bed.hold(id).await;
    bed.release(id).await;
    bed.restore().await;
    assert!(
        bed.in_doubt().await,
        "the release answers for no restore after it"
    );
}

#[tokio::test]
async fn a_release_replayed_from_the_lost_window_leaves_the_point_in_doubt() {
    if !admitted("a_release_replayed_from_the_lost_window_leaves_the_point_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    let id = bed.intend(Owner::Execution(EXECUTION)).await;
    bed.hold(id).await;
    bed.restore().await;
    let entry = RawValue::from_string(format!(
        r#"{{"type":"commit_point_decision","commit_id":"{id}","artefact_hash":"{}","decision":"release","decided_by":"operator","reason":"looked"}}"#,
        "00".repeat(32)
    ))
    .unwrap();
    let mut tx = bed.roles.application.pool().begin().await.unwrap();
    assert!(
        decision::replay(&mut tx, &entry, &[0xee; 32])
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    assert!(bed.in_doubt().await, "it was released before the restore");
}

#[tokio::test]
async fn a_point_released_after_the_restore_is_not_in_doubt() {
    if !admitted("a_point_released_after_the_restore_is_not_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    let id = bed.intend(Owner::Execution(EXECUTION)).await;
    bed.restore().await;
    let view = SinkView {
        highest: crate::journal_sink::highest(&bed.sink).await,
        writable: true,
    };
    lift_safe_mode(
        bed.roles.application.pool(),
        application(),
        view,
        "admin",
        None,
    )
    .await
    .unwrap();
    bed.hold(id).await;
    bed.release(id).await;
    assert!(!bed.in_doubt().await);
}

#[tokio::test]
async fn a_score_written_before_the_restore_is_in_doubt() {
    if !admitted("a_score_written_before_the_restore_is_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    bed.intend(score(Some("2099-01-01T00:00:00Z"))).await;
    bed.restore().await;
    assert!(bed.in_doubt().await);
}

// NOTE: docs/architecture.md section 9.4: the lost window may have written the score of data it had.
#[tokio::test]
async fn a_score_of_data_older_than_the_restore_is_in_doubt() {
    if !admitted("a_score_of_data_older_than_the_restore_is_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    bed.restore().await;
    bed.intend(score(Some("2020-01-01T00:00:00Z"))).await;
    assert!(bed.in_doubt().await);
}

#[tokio::test]
async fn a_score_of_data_of_an_unknown_time_is_in_doubt_after_a_restore() {
    if !admitted("a_score_of_data_of_an_unknown_time_is_in_doubt_after_a_restore") {
        return;
    }
    let bed = Bed::new().await;
    bed.restore().await;
    bed.intend(score(None)).await;
    assert!(bed.in_doubt().await);
}

#[tokio::test]
async fn a_score_of_data_newer_than_the_restore_is_not_in_doubt() {
    if !admitted("a_score_of_data_newer_than_the_restore_is_not_in_doubt") {
        return;
    }
    let bed = Bed::new().await;
    bed.restore().await;
    bed.intend(score(Some("2099-01-01T00:00:00Z"))).await;
    assert!(!bed.in_doubt().await);
}
