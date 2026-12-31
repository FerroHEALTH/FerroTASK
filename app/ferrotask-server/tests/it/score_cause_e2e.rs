// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One cause gives one unattended score (`docs/architecture.md` section
//! 9.4, "An unattended score"), against the reference CDR.
//!
//! The module reads every note of the EHR and writes a note itself, so its
//! own score stands among the entries it reads. Each case says it skipped
//! and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the module's variant is built on its JSON form"
)]

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{EhrId, VersionUid};
use ferrotask_operator_api::settings::Group;
use ferrotask_server::commit::Ended;
use ferrotask_server::halt::HaltService;
use ferrotask_server::recovery::{find_done, find_lost, rearm_timers};
use ferrotask_server::reevaluate::Reevaluator;
use ferrotask_store::reevaluation;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use ferrotask_testkit::containers::{Cdr, CdrKind, cdr};
use ferrotask_testkit::seed::{COMPOSITION_ARCHETYPE, Seeder, TEMPLATE_ID};
use serde_json::Value;

use crate::access::memory;
use crate::deploy_e2e::run_sql;
use crate::executing::{executing, kek, lookup};
use crate::hooks_e2e::set;
use crate::hooks_module::{SCORE_OUTPUT, a2b};
use crate::reevaluate_e2e::{committer, deployed, reevaluator};
use crate::reference_cdr_e2e::{adapter, seeded};
use crate::restore_drill_e2e::{POLICY, anchored, certified, privacy_key, signer};
use crate::restored::{copy, maintenance, restore};
use crate::settings_e2e::{Stores, admin, admitted, runs_against};

const NOW: &str = "2026-12-11T10:00:00+00:00[UTC]";

/// The A2b module whose score is the evaluation's time zone, which a
/// setting changes and no data does.
fn zoned(module: &mut Value) {
    a2b(module);
    let score = module["outputs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|output| output["name"] == SCORE_OUTPUT)
        .unwrap();
    score["expression"] = "time_zone()".into();
}

/// A deployed module over one EHR of two notes, and its commit lane.
struct Bed {
    cdr: Cdr,
    stores: Stores,
    keyring: Keyring,
    module: [u8; 32],
    ehr: EhrId,
    notes: Vec<VersionUid>,
    key: SubjectKey,
}

impl Bed {
    /// Deploys the module `change` makes, or says the case was skipped.
    async fn new(case: &str, change: fn(&mut Value)) -> Option<Self> {
        if !admitted(case) || !runs_against(CdrKind::Reference, case) {
            return None;
        }
        let cdr = cdr().await.unwrap();
        let mut seed = seeded(&cdr, 1, 2).await;
        let seeded = seed.ehrs.remove(0);
        let (stores, signed, module) = Box::pin(deployed(&adapter(&cdr), change)).await;
        let key = subject::key_for(
            stores.application.pool(),
            seeded.ehr_id.as_str(),
            &lookup(),
            &kek(),
        )
        .await
        .unwrap();
        Some(Self {
            cdr,
            stores,
            keyring: signed.keyring,
            module,
            ehr: seeded.ehr_id,
            notes: seeded.versions,
            key,
        })
    }

    fn port(&self) -> ItsRestCdr {
        adapter(&self.cdr)
    }

    /// Sets the time zone every evaluation runs in.
    async fn in_zone(&self, zone: &str) {
        let locale =
            format!(r#"{{"default_language":"en","time_zone":"{zone}","territory":"NL"}}"#);
        set(&self.stores, Group::Locale, &locale).await;
    }

    /// Marks the module for the EHR, as a change of its data does.
    async fn change_read(&self) {
        let mut tx = self.stores.application.pool().begin().await.unwrap();
        reevaluation::mark(&mut tx, &[(self.key.key_id(), &self.module)])
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// Marks every module for the EHR, as a new task does.
    async fn task_made(&self) {
        run_sql(
            &self.stores.owner,
            format!(
                "INSERT INTO reevaluation (key_id) VALUES ('{}')",
                self.key.key_id()
            ),
        )
        .await;
    }

    async fn replica(&self) -> Reevaluator {
        reevaluator(&self.stores, self.port(), self.keyring.clone(), memory().0).await
    }

    /// Evaluates what is marked at `now` and returns how many scores it
    /// intended.
    async fn intended(&self, now: &str) -> usize {
        let drained = self
            .replica()
            .await
            .drain(&now.parse().unwrap())
            .await
            .unwrap();
        assert_eq!(0, drained.left, "{drained:?}");
        drained.intended
    }

    /// Runs the commit lane once and returns how each point it attempted
    /// ended: written, or held.
    async fn written(&self) -> Vec<bool> {
        committer(&self.stores, memory().0, self.port())
            .pass()
            .await
            .unwrap()
            .into_iter()
            .map(|attempted| matches!(attempted.result.unwrap(), Ended::Commit(_)))
            .collect()
    }

    /// The versions the points name as committed, by when each was written.
    async fn scores(&self) -> Vec<VersionUid> {
        let sealed: Vec<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT seal_algorithm, composition_uid_sealed FROM commit_point \
             WHERE commit_state = 'committed' ORDER BY created_at",
        )
        .fetch_all(self.stores.application.pool())
        .await
        .unwrap();
        sealed
            .into_iter()
            .map(|(algorithm, uid)| {
                let uid = self
                    .key
                    .open(ferrotask_store::commit::VERSION_COLUMN, &algorithm, &uid)
                    .unwrap();
                VersionUid::new(String::from_utf8(uid.to_vec()).unwrap())
            })
            .collect()
    }

    async fn delete(&self, version: &VersionUid) {
        Seeder::new(self.cdr.base_url())
            .unwrap()
            .delete(&self.ehr, version)
            .await
            .unwrap();
    }

    /// How many notes stand in the record: the two seeded and the scores.
    async fn notes_held(&self) -> usize {
        use ferrotask_engine::cdr::{CdrPort as _, StoredQuery};
        let query = StoredQuery::named(format!(
            "SELECT c/uid/value FROM EHR e CONTAINS COMPOSITION c[{COMPOSITION_ARCHETYPE}] \
             WHERE e/ehr_id/value = '{}'",
            self.ehr.as_str()
        ));
        let port = self.port();
        port.register_query(&query).await.unwrap();
        let request = ferrotask_engine::cdr::QueryRequest::new(query.query().clone());
        port.query(&request).await.unwrap().rows.len()
    }

    /// Puts the copy of the store back, and lifts the safe mode it starts
    /// in once the recovery lane has read the lost window.
    async fn restored(&self) {
        let maintenance = maintenance(&self.stores.postgres).await;
        restore(&maintenance).await;
        let signer = signer();
        let lane = anchored(&self.stores, &signer).await;
        let (port, templates) = (self.port(), [TEMPLATE_ID.to_owned()].into());
        let store = &self.stores.application;
        let (mut read, mut finished, mut rearmed) = (None, None, None);
        find_lost(store, &port, &templates, &mut read)
            .await
            .unwrap();
        find_done(store, &port, &templates, &kek(), &mut finished)
            .await
            .unwrap();
        rearm_timers(store, &Arc::new(kek()), &mut rearmed)
            .await
            .unwrap();
        lane.read_sink(&certified(&privacy_key(), &signer))
            .await
            .unwrap();
        HaltService::new(store.clone(), lane, memory().0)
            .lift_safe_mode(&admin("admin-1"))
            .await
            .unwrap();
    }

    /// Copies the store as a backup does.
    async fn backed_up(&self) {
        let lane = self.stores.lane(&self.stores.application);
        lane.pass(POLICY).await.unwrap();
        copy(&maintenance(&self.stores.postgres).await).await;
    }
}

#[tokio::test]
async fn a_change_read_twice_writes_one_score() {
    let Some(bed) = Bed::new("a_change_read_twice_writes_one_score", a2b).await else {
        return;
    };
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    bed.change_read().await;
    assert_eq!(0, bed.intended(NOW).await, "the same data, the same value");
    assert_eq!(1, bed.scores().await.len());
}

#[tokio::test]
async fn a_new_task_over_the_same_data_writes_no_second_score() {
    let case = "a_new_task_over_the_same_data_writes_no_second_score";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    Box::pin(executing(&bed.stores, bed.ehr.as_str(), &bed.key)).await;
    assert_eq!(0, bed.intended(NOW).await);
}

#[tokio::test]
async fn two_replicas_that_evaluate_at_once_write_one_score() {
    let case = "two_replicas_that_evaluate_at_once_write_one_score";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.change_read().await;
    bed.task_made().await;
    let (one, two) = (bed.replica().await, bed.replica().await);
    let now = NOW.parse().unwrap();
    let (first, second) = tokio::join!(one.drain(&now), two.drain(&now));
    let left = first.unwrap().left + second.unwrap().left;
    assert!(left <= 1, "one replica's score is refused at most");
    // The mark of a replica that lost is evaluated again, and finds the score made.
    assert_eq!(0, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    assert_eq!(3, bed.notes_held().await, "two notes and one score");
}

#[tokio::test]
async fn another_value_of_the_same_data_is_another_score_and_so_is_the_first_one_again() {
    let case = "another_value_of_the_same_data_is_another_score_and_so_is_the_first_one_again";
    let Some(bed) = Bed::new(case, zoned).await else {
        return;
    };
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    bed.in_zone("Europe/Lisbon").await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    assert_eq!(2, bed.scores().await.len());

    bed.in_zone("Europe/Amsterdam").await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await, "the first value is due again");
    assert_eq!(vec![true], bed.written().await);
    assert_eq!(5, bed.notes_held().await, "two notes and three scores");
    bed.delete(&bed.scores().await[2]).await;
    bed.change_read().await;
    assert_eq!(0, bed.intended(NOW).await, "it is the newest, and deleted");
}

#[tokio::test]
async fn a_score_a_person_deleted_comes_back_only_when_its_data_changes() {
    let case = "a_score_a_person_deleted_comes_back_only_when_its_data_changes";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    bed.delete(&bed.scores().await[0]).await;
    bed.change_read().await;
    assert_eq!(0, bed.intended(NOW).await, "its deletion is no new data");
    bed.delete(&bed.notes[0]).await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await, "a note deleted is new data");
}

#[tokio::test]
async fn a_score_deleted_in_the_lost_window_stays_deleted_after_a_restore() {
    let case = "a_score_deleted_in_the_lost_window_stays_deleted_after_a_restore";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.backed_up().await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    bed.delete(&bed.scores().await[0]).await;
    assert_eq!(2, bed.notes_held().await);
    Box::pin(bed.restored()).await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await, "the store lost the point");
    assert_eq!(
        vec![true],
        bed.written().await,
        "the deleted one is adopted"
    );
    assert_eq!(2, bed.notes_held().await, "nothing is written");
}

#[tokio::test]
async fn a_score_of_the_lost_window_is_not_written_a_second_time() {
    let case = "a_score_of_the_lost_window_is_not_written_a_second_time";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.backed_up().await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
    Box::pin(bed.restored()).await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await, "the store lost the point");
    assert_eq!(vec![true], bed.written().await);
    assert_eq!(3, bed.notes_held().await, "two notes and one score");
}

#[tokio::test]
async fn a_score_of_data_older_than_the_restore_waits_for_an_operator() {
    let case = "a_score_of_data_older_than_the_restore_waits_for_an_operator";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.backed_up().await;
    Box::pin(bed.restored()).await;
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![false], bed.written().await, "it is held");
    let class: Option<String> = sqlx::query_scalar("SELECT refusal_class FROM commit_point")
        .fetch_one(bed.stores.application.pool())
        .await
        .unwrap();
    assert_eq!(Some("restored"), class.as_deref());
    assert_eq!(2, bed.notes_held().await);
}

#[tokio::test]
async fn a_score_of_data_newer_than_the_restore_is_written() {
    let case = "a_score_of_data_newer_than_the_restore_is_written";
    let Some(bed) = Bed::new(case, a2b).await else {
        return;
    };
    bed.backed_up().await;
    Box::pin(bed.restored()).await;
    Seeder::new(bed.cdr.base_url())
        .unwrap()
        .commit(&bed.ehr, &ferrotask_testkit::seed::note(9))
        .await
        .unwrap();
    bed.change_read().await;
    assert_eq!(1, bed.intended(NOW).await);
    assert_eq!(vec![true], bed.written().await);
}
