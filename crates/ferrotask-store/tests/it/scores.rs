// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! When a cause is due a score, and under which iteration
//! (`docs/architecture.md` section 9.4): never while it made the newest
//! score of its subject, module and output, and again once another score
//! has taken its place. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

use ferrotask_store::commit::score::{Due, iteration};
use ferrotask_store::commit::{self, NewPoint, Owner};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_testkit::containers::Postgres;
use uuid::Uuid;

use crate::commit::{kek, lookup};
use crate::support::{admitted, application_store, bytea, run};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const OTHER_EHR: &str = "9c5e6f70-8192-43a4-8eb5-d6f708192a3b";
const A: Uuid = Uuid::from_u128(0x0a);
const B: Uuid = Uuid::from_u128(0x0b);

/// A store with two versions of one module and a second module.
struct Bed {
    _postgres: Postgres,
    owner: Store,
    store: Store,
    subject: SubjectKey,
    first: [u8; 32],
    second: [u8; 32],
    other: [u8; 32],
}

/// Stores the decision module `declared_id` and returns its content hash.
async fn module(owner: &Store, declared_id: &str) -> [u8; 32] {
    let hash: Vec<u8> = sqlx::query_scalar(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256($1), 'cds', $2, '1.0.0', $1, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
         RETURNING content_hash",
    )
    .bind(format!(r#"{{"declared":"{declared_id}"}}"#).into_bytes())
    .bind(declared_id)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    hash.try_into().unwrap()
}

impl Bed {
    async fn new() -> Self {
        let (postgres, owner, store) = application_store().await;
        let subject = subject::key_for(store.pool(), EHR, &lookup(), &kek())
            .await
            .unwrap();
        Self {
            first: module(&owner, "org.example::risk.v1.0.0").await,
            second: module(&owner, "org.example::risk.v1.0.1").await,
            other: module(&owner, "org.example::fall.v1.0.0").await,
            _postgres: postgres,
            owner,
            store,
            subject,
        }
    }

    /// Writes the score that `cause` is due from `module` for `subject`, and
    /// returns its iteration; `None` when none is due.
    async fn scored(
        &self,
        subject: &SubjectKey,
        (module, output): (&[u8; 32], &str),
        cause: Uuid,
    ) -> Option<u32> {
        let due = Due {
            key_id: subject.key_id(),
            module,
            output,
            cause,
        };
        let iteration = iteration(self.store.pool(), due).await.unwrap()?;
        let mut tx = self.store.pool().begin().await.unwrap();
        commit::record(
            &mut tx,
            subject,
            &NewPoint {
                owner: Owner::Decision {
                    uid: Uuid::from_u128(0x0d),
                    act: b"{}",
                    caused_at: None,
                },
                artefact_hash: module,
                key: &format!("{cause}::{output}::score::{iteration}"),
                template_id: "ferrotask.risk.v1",
                ehr_id: EHR,
                composition: b"{}",
                description: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Some(iteration)
    }

    /// As [`Bed::scored`], for the output `risk` of the first version.
    async fn risk(&self, cause: Uuid) -> Option<u32> {
        self.scored(&self.subject, (&self.first, "risk"), cause)
            .await
    }
}

#[tokio::test]
async fn a_cause_that_made_the_newest_score_is_due_none() {
    if !admitted("a_cause_that_made_the_newest_score_is_due_none") {
        return;
    }
    let bed = Bed::new().await;
    assert_eq!(Some(1), bed.risk(A).await);
    assert_eq!(None, bed.risk(A).await);
}

#[tokio::test]
async fn a_cause_whose_score_another_replaced_is_due_again() {
    if !admitted("a_cause_whose_score_another_replaced_is_due_again") {
        return;
    }
    let bed = Bed::new().await;
    assert_eq!(Some(1), bed.risk(A).await);
    assert_eq!(Some(1), bed.risk(B).await);
    assert_eq!(Some(2), bed.risk(A).await);
    assert_eq!(None, bed.risk(A).await);
    assert_eq!(Some(2), bed.risk(B).await);
}

#[tokio::test]
async fn a_module_rolled_back_writes_its_score_again() {
    if !admitted("a_module_rolled_back_writes_its_score_again") {
        return;
    }
    let bed = Bed::new().await;
    let second = (&bed.second, "risk");
    assert_eq!(Some(1), bed.risk(A).await);
    assert_eq!(Some(1), bed.scored(&bed.subject, second, B).await);
    assert_eq!(Some(2), bed.risk(A).await);
}

#[tokio::test]
async fn two_versions_deployed_side_by_side_replace_no_score_of_each_other() {
    if !admitted("two_versions_deployed_side_by_side_replace_no_score_of_each_other") {
        return;
    }
    let bed = Bed::new().await;
    run(
        &bed.owner,
        format!(
            "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
             SELECT gen_random_uuid(), 1, content_hash, '{{}}', 'deployer', decode(repeat('dd', 32), 'hex') \
             FROM artefact WHERE content_hash IN ({}, {})",
            bytea(&bed.first),
            bytea(&bed.second)
        ),
    )
    .await
    .unwrap();
    let second = (&bed.second, "risk");
    assert_eq!(Some(1), bed.risk(A).await);
    assert_eq!(Some(1), bed.scored(&bed.subject, second, B).await);
    assert_eq!(None, bed.risk(A).await);
    assert_eq!(None, bed.scored(&bed.subject, second, B).await);
}

#[tokio::test]
async fn a_discarded_score_leaves_the_one_below_it_the_newest_and_stays_away() {
    if !admitted("a_discarded_score_leaves_the_one_below_it_the_newest_and_stays_away") {
        return;
    }
    let bed = Bed::new().await;
    assert_eq!(Some(1), bed.risk(A).await);
    assert_eq!(Some(1), bed.risk(B).await);
    run(
        &bed.owner,
        format!(
            "UPDATE commit_point SET commit_state = 'discarded', decided_by = 'operator', \
             decision_reason = 'wrong', decision_entry = decode(repeat('ee', 32), 'hex') \
             WHERE commit_key = '{B}::risk::score::1'"
        ),
    )
    .await
    .unwrap();
    assert_eq!(None, bed.risk(A).await, "it still stands in the record");
    assert_eq!(None, bed.risk(B).await, "an operator discarded it");
}

#[tokio::test]
async fn a_score_of_another_output_module_or_subject_replaces_none() {
    if !admitted("a_score_of_another_output_module_or_subject_replaces_none") {
        return;
    }
    let bed = Bed::new().await;
    let another = subject::key_for(bed.store.pool(), OTHER_EHR, &lookup(), &kek())
        .await
        .unwrap();
    assert_eq!(Some(1), bed.risk(A).await);
    for (subject, made) in [
        (&bed.subject, (&bed.first, "advice")),
        (&bed.subject, (&bed.other, "risk")),
        (&another, (&bed.first, "risk")),
    ] {
        assert_eq!(Some(1), bed.scored(subject, made, B).await);
    }
    assert_eq!(None, bed.risk(A).await);
}
