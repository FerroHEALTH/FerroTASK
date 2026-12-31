// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit lane's leases against the store and the reference CDR
//! (`docs/architecture.md` section 9.4): no transaction is open while the
//! lane calls the CDR, it keeps its bound of attempts in flight and claims
//! again as each ends, and a replica that dies mid-call leaves its point to
//! the next claim once the lease ends. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::point::{self, Outcome};
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, Commit, EhrId, Template, TemplateId};
use ferrotask_server::commit::{Committer, Ended};
use ferrotask_store::commit::State;

use crate::commit_e2e::{Case, case, key};
use crate::deploy_e2e::run_sql;
use crate::executing::kek;
use crate::settings_e2e::{admitted, deviates_on_ehrbase};
use ferrotask_testkit::timed::timed_enabled;

/// The CDR port the lane calls, held back `delay` at each call, and for
/// each call the count of the application role's transactions that were
/// open both when it was made and when its hold ended.
#[derive(Clone)]
struct Watched {
    port: ItsRestCdr,
    owner: ferrotask_store::store::Store,
    delay: Duration,
    open: Arc<std::sync::Mutex<Vec<usize>>>,
}

impl Watched {
    /// The application role's open transactions on the case's own
    /// database, each as its backend and the instant it began.
    async fn transactions(&self) -> Vec<(i32, String)> {
        sqlx::query_as(
            "SELECT pid, xact_start::text FROM pg_stat_activity \
             WHERE datname = current_database() AND usename = 'task_app' \
             AND xact_start IS NOT NULL",
        )
        .fetch_all(self.owner.pool())
        .await
        .unwrap()
    }

    // NOTE: no specification governs this: our own design; a sibling attempt's short claim or record runs beside a call, so only a transaction spanning the hold is the caller's.
    async fn watch(&self) {
        let before = self.transactions().await;
        tokio::time::sleep(self.delay).await;
        let after = self.transactions().await;
        let spanning = before.iter().filter(|one| after.contains(one)).count();
        self.open.lock().unwrap().push(spanning);
    }
}

impl CdrPort for Watched {
    type Error = ferrotask_cdr::error::CdrError;

    async fn ehr_of(
        &self,
        subject: &ferrotask_engine::cdr::Subject,
    ) -> Result<Option<EhrId>, Self::Error> {
        self.watch().await;
        self.port.ehr_of(subject).await
    }

    async fn reads_ehr(&self, ehr: &EhrId) -> Result<bool, Self::Error> {
        self.watch().await;
        self.port.reads_ehr(ehr).await
    }

    async fn register_query(
        &self,
        query: &ferrotask_engine::cdr::StoredQuery,
    ) -> Result<(), Self::Error> {
        self.watch().await;
        self.port.register_query(query).await
    }

    async fn query(
        &self,
        request: &ferrotask_engine::cdr::QueryRequest,
    ) -> Result<ferrotask_engine::cdr::Rows, Self::Error> {
        self.watch().await;
        self.port.query(request).await
    }

    async fn composition(
        &self,
        ehr: &EhrId,
        version: &ferrotask_engine::cdr::VersionUid,
    ) -> Result<Option<ferrotask_engine::cdr::CompositionVersion>, Self::Error> {
        self.watch().await;
        self.port.composition(ehr, version).await
    }

    async fn version(
        &self,
        ehr: &EhrId,
        at: &ferrotask_engine::cdr::VersionAt,
    ) -> Result<Option<ferrotask_engine::cdr::StoredVersion>, Self::Error> {
        self.watch().await;
        self.port.version(ehr, at).await
    }

    async fn template(&self, id: &TemplateId) -> Result<Template, Self::Error> {
        self.watch().await;
        self.port.template(id).await
    }

    async fn commit(
        &self,
        ehr: &EhrId,
        commit: &Commit,
    ) -> Result<ferrotask_engine::cdr::ContributionUid, Self::Error> {
        self.watch().await;
        self.port.commit(ehr, commit).await
    }
}

impl Case {
    fn watched(&self, delay: Duration) -> Watched {
        Watched {
            port: self.adapter.clone(),
            owner: self.stores.owner.clone(),
            delay,
            open: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn committer_over(&self, port: Watched, in_flight: usize) -> Committer<Watched> {
        Committer::new(
            self.stores.application.clone(),
            port,
            "ferrotask",
            Arc::new(kek()),
            Backoff::default(),
        )
        .with_in_flight(in_flight)
    }
}

#[tokio::test]
async fn no_transaction_is_open_while_the_lane_calls_the_cdr() {
    if !admitted("no_transaction_is_open_while_the_lane_calls_the_cdr") {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "no_transaction_is_open_while_the_lane_calls_the_cdr",
        async move {
            let case = case().await;
            for n in 0..3 {
                case.intend(&key(&format!("open-{n}"))).await;
            }
            let watched = case.watched(Duration::from_millis(300));
            let pass = case
                .committer_over(watched.clone(), 3)
                .pass()
                .await
                .unwrap();
            assert_eq!(3, pass.len());
            assert!(
                pass.iter()
                    .all(|one| matches!(one.result, Ok(Ended::Commit(Outcome::Committed { .. })))),
                "{pass:?}"
            );
            let open = watched.open.lock().unwrap().clone();
            assert!(!open.is_empty(), "the lane called the CDR");
            assert!(
                open.iter().all(|count| *count == 0),
                "no transaction of the application role spanned a CDR call: {open:?}"
            );
        },
    )
    .await;
}

/// A CDR that registers any query, keeps each composition it is sent and
/// finds a commit key in the compositions it keeps, and holds every commit
/// at a gate the test opens one permit at a time.
#[derive(Clone)]
pub(crate) struct Gated {
    kept: Arc<std::sync::Mutex<Vec<String>>>,
    pub(crate) gate: Arc<tokio::sync::Semaphore>,
    held: Arc<std::sync::atomic::AtomicUsize>,
    commits: Arc<std::sync::atomic::AtomicUsize>,
}

impl Gated {
    pub(crate) fn new() -> Self {
        Self {
            kept: Arc::default(),
            gate: Arc::new(tokio::sync::Semaphore::new(0)),
            held: Arc::default(),
            commits: Arc::default(),
        }
    }

    pub(crate) fn held(&self) -> usize {
        self.held.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn commits(&self) -> usize {
        self.commits.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until `holds` says the stub is in the state the test expects,
    /// at most a minute.
    pub(crate) async fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        tokio::time::timeout(Duration::from_secs(60), async {
            while !holds(self) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "{what}: {} commits held, {} made",
                self.held(),
                self.commits()
            )
        });
    }
}

impl CdrPort for Gated {
    type Error = ferrotask_cdr::error::CdrError;

    async fn ehr_of(
        &self,
        _subject: &ferrotask_engine::cdr::Subject,
    ) -> Result<Option<EhrId>, Self::Error> {
        tokio::task::yield_now().await;
        Ok(None)
    }

    async fn reads_ehr(&self, _ehr: &EhrId) -> Result<bool, Self::Error> {
        tokio::task::yield_now().await;
        Ok(true)
    }

    async fn register_query(
        &self,
        _query: &ferrotask_engine::cdr::StoredQuery,
    ) -> Result<(), Self::Error> {
        tokio::task::yield_now().await;
        Ok(())
    }

    async fn query(
        &self,
        request: &ferrotask_engine::cdr::QueryRequest,
    ) -> Result<ferrotask_engine::cdr::Rows, Self::Error> {
        tokio::task::yield_now().await;
        let keys: Vec<String> = request
            .parameters
            .values()
            .filter_map(|parameter| match parameter {
                ferrotask_engine::cdr::Parameter::Text(text) if text.contains("::") => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect();
        let found = self
            .kept
            .lock()
            .unwrap()
            .iter()
            .position(|kept| keys.iter().any(|key| kept.contains(key.as_str())));
        Ok(ferrotask_engine::cdr::Rows {
            columns: Vec::new(),
            rows: found
                .map(|at| {
                    vec![
                        serde_json::value::to_raw_value(&format!("gated-{at}::gated.test::1"))
                            .unwrap(),
                    ]
                })
                .into_iter()
                .collect(),
        })
    }

    async fn composition(
        &self,
        _ehr: &EhrId,
        _version: &ferrotask_engine::cdr::VersionUid,
    ) -> Result<Option<ferrotask_engine::cdr::CompositionVersion>, Self::Error> {
        tokio::task::yield_now().await;
        Ok(None)
    }

    async fn version(
        &self,
        _ehr: &EhrId,
        _at: &ferrotask_engine::cdr::VersionAt,
    ) -> Result<Option<ferrotask_engine::cdr::StoredVersion>, Self::Error> {
        tokio::task::yield_now().await;
        Ok(None)
    }

    async fn template(&self, _id: &TemplateId) -> Result<Template, Self::Error> {
        tokio::task::yield_now().await;
        Ok(Template::Adl14(String::new()))
    }

    async fn commit(
        &self,
        _ehr: &EhrId,
        commit: &Commit,
    ) -> Result<ferrotask_engine::cdr::ContributionUid, Self::Error> {
        use std::sync::atomic::Ordering::SeqCst;
        self.held.fetch_add(1, SeqCst);
        let permit = self.gate.acquire().await.unwrap();
        permit.forget();
        self.held.fetch_sub(1, SeqCst);
        self.commits.fetch_add(1, SeqCst);
        let mut kept = self.kept.lock().unwrap();
        for composition in &commit.compositions {
            kept.push(serde_json::to_string(composition).unwrap());
        }
        Ok(ferrotask_engine::cdr::ContributionUid::new(format!(
            "gated-contribution-{}",
            kept.len()
        )))
    }
}

// NOTE: no specification governs this: our own design; the commits a second the bound gives are #97's time gate on the idle runner, so the suite asserts the mechanism exactly.
#[tokio::test]
async fn the_lane_keeps_its_bound_of_attempts_in_flight_and_claims_as_each_ends() {
    if !admitted("the_lane_keeps_its_bound_of_attempts_in_flight_and_claims_as_each_ends") {
        return;
    }
    let case = case().await;
    for n in 0..16 {
        case.intend(&key(&format!("window-{n}"))).await;
    }
    let cdr = Gated::new();
    let committer = Committer::new(
        case.stores.application.clone(),
        cdr.clone(),
        "ferrotask",
        Arc::new(kek()),
        Backoff::default(),
    )
    .with_in_flight(8);
    let drive = async {
        cdr.until("eight attempts hold their CDR call at once", |cdr| {
            cdr.held() == 8
        })
        .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            8,
            cdr.held(),
            "no ninth point is attempted while eight are in flight"
        );
        assert_eq!(0, cdr.commits());
        cdr.gate.add_permits(1);
        cdr.until("the ended attempt's place is claimed again", |cdr| {
            cdr.commits() == 1 && cdr.held() == 8
        })
        .await;
        cdr.gate.add_permits(15);
    };
    let (pass, ()) = tokio::join!(committer.pass(), drive);
    let pass = pass.unwrap();
    assert_eq!(16, pass.len());
    assert!(
        pass.iter()
            .all(|one| matches!(one.result, Ok(Ended::Commit(Outcome::Committed { .. })))),
        "{pass:?}"
    );
    assert_eq!(16, cdr.commits());
}

#[tokio::test]
async fn a_replica_that_dies_mid_call_leaves_the_point_to_the_next_claim_after_its_lease() {
    if !admitted("a_replica_that_dies_mid_call_leaves_the_point_to_the_next_claim_after_its_lease")
    {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "a_replica_that_dies_mid_call_leaves_the_point_to_the_next_claim_after_its_lease",
        async move {
            let case = case().await;
            let key = key("dead");
            let id = case.intend(&key).await;
            // The dead replica: its lease committed, its write reached the CDR,
            // and it died before it recorded the outcome.
            let mut tx = case.stores.application.pool().begin().await.unwrap();
            let (mut claimed, _until) = ferrotask_store::commit::lease::claim(
                &mut tx,
                ("dead-replica", Duration::from_secs(600)),
                1,
                &[],
                &ferrotask_store::halt::Halts::default(),
            )
            .await
            .unwrap();
            let claimed = claimed.pop().unwrap();
            let opened = claimed.open(&mut tx, &kek()).await.unwrap();
            tx.commit().await.unwrap();
            let composition: Box<serde_json::value::RawValue> =
                serde_json::from_slice(&opened.composition).unwrap();
            case.adapter
                .commit(
                    &case.ehr,
                    &Commit {
                        compositions: vec![composition],
                        committer: serde_json::from_str(r#"{"_type":"PARTY_SELF"}"#).unwrap(),
                        description: None,
                    },
                )
                .await
                .unwrap();
            assert!(
                case.committer().pass().await.unwrap().is_empty(),
                "the lease keeps the point from the other replicas"
            );
            // The lease runs out: the owner moves its end into the past.
            run_sql(
                &case.stores.owner,
                format!(
                    "UPDATE commit_point SET claimed_until = clock_timestamp() - interval '1 second' \
                     WHERE commit_id = '{id}'"
                ),
            )
            .await;
            let pass = case.committer().pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(
                matches!(pass[0].result, Ok(Ended::Commit(Outcome::Adopted(_)))),
                "the next claim adopts the CDR's version: {:?}",
                pass[0].result
            );
            assert_eq!(State::Committed, case.state(id).await);
            case.adapter
                .register_query(&point::key_query(point::Reads::Every))
                .await
                .unwrap();
            assert!(
                point::lookup(&case.adapter, &case.ehr, &key, point::Reads::Every)
                    .await
                    .unwrap()
                    .is_some(),
                "one composition holds the key"
            );
        },
    )
    .await;
}

// NOTE: docs/architecture.md section 16 (#97, #817): with a CDR answering each call in 50 ms, 8 attempts in flight commit at least 6 times the points a second of 1, on the perf lane's idle runner.
#[tokio::test]
async fn eight_attempts_in_flight_commit_six_times_the_points_a_second_of_one() {
    if !admitted("eight_attempts_in_flight_commit_six_times_the_points_a_second_of_one")
        || !timed_enabled()
    {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "eight_attempts_in_flight_commit_six_times_the_points_a_second_of_one",
        async move {
            let case = case().await;
            let points: u32 = 48;
            let mut rates = Vec::new();
            for in_flight in [1, 8] {
                for n in 0..points {
                    case.intend(&key(&format!("rate-{in_flight}-{n}"))).await;
                }
                let committer =
                    case.committer_over(case.watched(Duration::from_millis(50)), in_flight);
                let started = std::time::Instant::now();
                let mut ended = 0;
                while ended < points {
                    let pass = committer.pass().await.unwrap();
                    assert!(!pass.is_empty(), "a pass commits a due point");
                    ended += u32::try_from(pass.len()).unwrap();
                }
                rates.push(f64::from(points) / started.elapsed().as_secs_f64());
            }
            assert!(
                rates[1] >= 6.0 * rates[0],
                "points a second at 1 and 8 in flight: {rates:?}"
            );
        },
    )
    .await;
}
