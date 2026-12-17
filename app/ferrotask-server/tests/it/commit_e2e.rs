// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's commit points against the store and the reference CDR
//! (`docs/architecture.md` section 9.4): the intent is written before any
//! CDR call, an attempt adopts what the CDR holds under the key or writes
//! once, a commit whose answer was lost is reconciled to exactly one
//! composition, and a refusal keeps the status, the class and the request
//! id. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`. Against EHRbase each case reads the commit key
//! through a stored query and commits a contribution, which EHRbase refuses
//! (#655, #656), so each runs under that expected-failure marker.

use std::sync::Arc;
use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument, Origin};
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, AttemptError, Outcome};
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, Commit, EhrId, EngineAudit, Template, TemplateId};
use ferrotask_server::commit::{
    CommitError, Committer, Composed, DecisionRefusal, Discarded, Ended, HeldPoints, Intent,
};
use ferrotask_server::halt::HaltService;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_store::commit::{self, State};
use ferrotask_store::halt::Scope;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::subject;
use ferrotask_testkit::containers::{Cdr, cdr};
use ferrotask_testkit::seed::{Plan, Seeded, Seeder, TEMPLATE_ID};
use ferrotask_testkit::statements;
use openehr_its::rest::client::{Credentials, RetryPolicy};
use openehr_sdt::flat::convert::composition_to_flat;
use openehr_sdt::flat::example::{DetailLevel, example_composition};
use openehr_sdt::flat::webtemplate::builder::build_web_template;
use uuid::Uuid;

use crate::deploy_e2e::{approve, run_sql};
use crate::settings_e2e::{Stores, admin, admitted, deviates_on_ehrbase, stores};

pub(crate) const ARTEFACT: [u8; 32] = crate::deploy_e2e::EMPTY_OBJECT;
const TEMPLATE_HASH: [u8; 32] = [0xd7; 32];
pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_c071);

pub(crate) fn adapter(cdr: &Cdr) -> ItsRestCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(cdr.base_url()).unwrap();
    ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )
    .unwrap()
}

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

pub(crate) async fn seeded(cdr: &Cdr) -> Seeded {
    Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 0,
            concurrency: 1,
        })
        .await
        .unwrap()
}

/// The commit template the CDR serves, and a FLAT document of it.
pub(crate) async fn template(adapter: &ItsRestCdr) -> (CommitTemplate, FlatDocument) {
    template_shaped(adapter, |example| example).await
}

/// The commit template the CDR serves, and a FLAT document of its example
/// composition, canonical JSON, as `shape` changes it.
#[expect(
    clippy::disallowed_types,
    reason = "the example composition is canonical JSON on the wire"
)]
pub(crate) async fn template_shaped(
    adapter: &ItsRestCdr,
    shape: impl FnOnce(serde_json::Value) -> serde_json::Value,
) -> (CommitTemplate, FlatDocument) {
    let Template::Adl14(xml) = adapter
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    let web = build_web_template(&openehr_its::opt14::from_xml(&xml).unwrap()).unwrap();
    let example = shape(example_composition(&web, DetailLevel::from_query(None).unwrap()).unwrap());
    let flat = composition_to_flat(&example, &web).unwrap();
    (CommitTemplate::new(web).unwrap(), flat)
}

/// An execution the points belong to.
pub(crate) async fn execution(stores: &Stores) {
    approve(stores, b"{}", &TEMPLATE_HASH, "approved").await;
    let artefact = hex::encode(ARTEFACT);
    run_sql(
        &stores.owner,
        format!(
            "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
             VALUES ('{EXECUTION}', decode('{artefact}', 'hex'), 'group', 'planned', '{{}}'::jsonb, {deployed_values})", deploy = crate::support::DEPLOY, deployed_columns = crate::support::DEPLOYED_COLUMNS, deployed_values = crate::support::DEPLOYED_VALUES
        ),
    )
    .await;
}

pub(crate) struct Case {
    pub(crate) stores: Stores,
    pub(crate) adapter: ItsRestCdr,
    pub(crate) ehr: EhrId,
    subject: SubjectKey,
    template: CommitTemplate,
    flat: FlatDocument,
    _cdr: Cdr,
}

pub(crate) async fn case() -> Case {
    let cdr = cdr().await.unwrap();
    let seed = seeded(&cdr).await;
    let adapter = adapter(&cdr);
    let (template, flat) = template(&adapter).await;
    let stores = stores().await;
    execution(&stores).await;
    let ehr = seed.ehrs[0].ehr_id.clone();
    let subject = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
        .await
        .unwrap();
    Case {
        stores,
        adapter,
        ehr,
        subject,
        template,
        flat,
        _cdr: cdr,
    }
}

/// Builds the composition of `intent` at `now` and writes its commit point
/// under `subject` in a transaction of its own, as the lanes that make
/// points do in theirs.
pub(crate) async fn intend(
    application: &ferrotask_store::store::Store,
    subject: &SubjectKey,
    intent: &Intent<'_>,
    now: jiff::Timestamp,
) -> Result<Uuid, CommitError> {
    let composed = Composed::of(intent, now)?;
    let mut tx = application.pool().begin().await?;
    let id = commit::record(&mut tx, subject, &composed.point()).await?;
    tx.commit().await?;
    Ok(id)
}

impl Case {
    pub(crate) async fn intend(&self, key: &CommitKey) -> Uuid {
        intend(
            &self.stores.application,
            &self.subject,
            &Intent {
                execution: EXECUTION,
                artefact_hash: &ARTEFACT,
                key,
                origin: &Origin::Module {
                    id: "follow_up".to_owned(),
                    hash: ARTEFACT,
                },
                ehr: &self.ehr,
                template: &self.template,
                flat: &self.flat,
                audit: &EngineAudit::new("dr-1", hex::encode(ARTEFACT)),
            },
            "2026-12-11T09:30:00Z".parse().unwrap(),
        )
        .await
        .unwrap()
    }

    pub(crate) fn committer(&self) -> Committer<ItsRestCdr> {
        Committer::new(
            self.stores.application.clone(),
            self.adapter.clone(),
            "ferrotask",
            Arc::new(kek()),
            Backoff::default(),
        )
    }
}

pub(crate) fn key(point: &str) -> CommitKey {
    CommitKey::new(EXECUTION, "/definition/tasks/1", point, 0).unwrap()
}

#[tokio::test]
async fn an_intent_is_committed_once_and_reads_back_by_its_key() {
    if !admitted("an_intent_is_committed_once_and_reads_back_by_its_key") {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "an_intent_is_committed_once_and_reads_back_by_its_key",
        async move {
            let case = case().await;
            let key = key("follow-up");
            let id = case.intend(&key).await;
            assert_eq!(id, case.intend(&key).await, "one key holds one point");
            let committer = case.committer();
            let pass = committer.pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(matches!(
                pass[0].result,
                Ok(Ended::Commit(Outcome::Committed { .. }))
            ));
            assert!(
                committer.pass().await.unwrap().is_empty(),
                "nothing is left"
            );
            let stored = commit::point(case.stores.application.pool(), id)
                .await
                .unwrap();
            assert_eq!(State::Committed, stored.state);
            assert!(stored.has_version);
            let version = commit::version(case.stores.application.pool(), &case.subject, id)
                .await
                .unwrap();
            let held = point::lookup(&case.adapter, &case.ehr, &key)
                .await
                .unwrap()
                .expect("the CDR holds the key");
            assert_eq!(held.as_str().as_bytes(), version.as_slice());
        },
    )
    .await;
}

#[tokio::test]
async fn a_killed_commit_is_reconciled_to_exactly_one_composition() {
    if !admitted("a_killed_commit_is_reconciled_to_exactly_one_composition") {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "a_killed_commit_is_reconciled_to_exactly_one_composition",
        async move {
            let case = case().await;
            let key = key("killed");
            let id = case.intend(&key).await;
            // The killed attempt: its write reached the CDR, and its transaction,
            // which held the claim, rolled back with nothing recorded.
            let mut tx = case.stores.application.pool().begin().await.unwrap();
            let (mut claimed, _until) = commit::lease::claim(
                &mut tx,
                ("killed", Duration::from_secs(60)),
                1,
                &[],
                &ferrotask_store::halt::Halts::default(),
            )
            .await
            .unwrap();
            let claimed = claimed.pop().unwrap();
            let opened = claimed.open(&mut tx, &kek()).await.unwrap();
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
            tx.rollback().await.unwrap();

            let pass = case.committer().pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(
                matches!(pass[0].result, Ok(Ended::Commit(Outcome::Adopted(_)))),
                "the next attempt adopts what the killed one wrote: {:?}",
                pass[0].result
            );
            assert_eq!(
                State::Committed,
                commit::point(case.stores.application.pool(), id)
                    .await
                    .unwrap()
                    .state
            );
            point::lookup(&case.adapter, &case.ehr, &key)
                .await
                .expect("the key reads back on exactly one composition")
                .expect("the CDR holds the key");
        },
    )
    .await;
}

#[tokio::test]
async fn a_refused_attempt_keeps_the_status_class_and_request_id_and_stays_for_the_next() {
    if !admitted("a_refused_attempt_keeps_the_status_class_and_request_id_and_stays_for_the_next") {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "a_refused_attempt_keeps_the_status_class_and_request_id_and_stays_for_the_next",
        async move {
            let mut case = case().await;
            // An EHR the CDR does not hold: the key query reads nothing and the
            // commit is refused.
            case.ehr = EhrId::new("00000000-0000-4000-8000-0000000000e7");
            case.subject = subject::key_for(
                case.stores.application.pool(),
                case.ehr.as_str(),
                &lookup(),
                &kek(),
            )
            .await
            .unwrap();
            let id = case.intend(&key("refused")).await;
            let pass = case.committer().pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(pass[0].result.is_err(), "{:?}", pass[0].result);
            let stored = commit::point(case.stores.application.pool(), id)
                .await
                .unwrap();
            assert_eq!(State::Intent, stored.state, "the point is kept");
            assert_eq!(1, stored.attempts);
            assert!(stored.cdr_status.is_some(), "{stored:?}");
            assert!(stored.refusal_class.is_some(), "{stored:?}");
            assert!(stored.request_id.is_some(), "{stored:?}");
            assert!(!stored.has_version);
        },
    )
    .await;
}

/// The adapter over a CDR stub that answers `503` to every call.
async fn down() -> (wiremock::MockServer, ItsRestCdr) {
    let stub = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(wiremock::ResponseTemplate::new(503))
        .mount(&stub)
        .await;
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(&format!("{}/openehr/v1", stub.uri())).unwrap();
    let adapter = ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )
    .unwrap();
    (stub, adapter)
}

async fn attempts_in_history(case: &Case, id: Uuid) -> usize {
    ferrotask_store::history::rows(case.stores.application.pool(), id)
        .await
        .unwrap()
        .iter()
        .filter(|row| row.event_kind == commit::COMMIT_ATTEMPT)
        .count()
}

#[tokio::test]
async fn an_outage_backs_off_moves_the_point_to_commit_pending_and_loses_nothing() {
    if !admitted("an_outage_backs_off_moves_the_point_to_commit_pending_and_loses_nothing") {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "an_outage_backs_off_moves_the_point_to_commit_pending_and_loses_nothing",
        async move {
            let case = case().await;
            let key = key("outage");
            let id = case.intend(&key).await;
            let (_stub, adapter) = down().await;
            let backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(60), 3).unwrap();
            let outage = Committer::new(
                case.stores.application.clone(),
                adapter,
                "ferrotask",
                Arc::new(kek()),
                backoff,
            )
            .with_draw(|| 0.0);
            let pool = case.stores.application.pool();
            for made in 1_usize..=3 {
                let pass = outage.pass().await.unwrap();
                assert_eq!(1, pass.len(), "attempt {made}");
                let AttemptError::Cdr(error) = pass[0].result.as_ref().unwrap_err() else {
                    panic!("a CDR failure: {:?}", pass[0].result);
                };
                assert_eq!(Some(http::StatusCode::SERVICE_UNAVAILABLE), error.status());
                let point = commit::point(pool, id).await.unwrap();
                assert_eq!(made, usize::try_from(point.attempts).unwrap());
                assert_eq!(Some(503), point.cdr_status);
                assert!(point.request_id.is_some());
                let expected = if made < 3 {
                    State::Intent
                } else {
                    State::CommitPending
                };
                assert_eq!(expected, point.state, "after attempt {made}");
                assert_eq!(made, attempts_in_history(&case, id).await);
            }
            assert!(
                outage.pass().await.unwrap().is_empty(),
                "a point in commit pending waits the backoff's cap"
            );
            let wait: f64 = sqlx::query_scalar(
                "SELECT extract(epoch FROM next_attempt_at - clock_timestamp())::float8 \
         FROM commit_point WHERE commit_id = $1",
            )
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
            assert!(
                (50.0..=60.0).contains(&wait),
                "the wait is bounded by the cap: {wait}"
            );

            assert!(
                commit::retry_now(pool, id).await.unwrap(),
                "an operator's retry"
            );
            let pass = case.committer().pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(
                matches!(pass[0].result, Ok(Ended::Commit(Outcome::Committed { .. }))),
                "{:?}",
                pass[0].result
            );
            assert_eq!(
                State::Committed,
                commit::point(pool, id).await.unwrap().state
            );
            assert_eq!(
                4,
                attempts_in_history(&case, id).await,
                "every attempt is in the history"
            );
            point::lookup(&case.adapter, &case.ehr, &key)
                .await
                .expect("the key reads back on exactly one composition")
                .expect("the CDR holds the key");
        },
    )
    .await;
}

impl Case {
    fn halts(&self) -> HaltService {
        HaltService::new(
            self.stores.application.clone(),
            self.stores.lane(&self.stores.application),
            crate::access::memory().0,
        )
    }

    fn held(&self) -> HeldPoints<ItsRestCdr> {
        HeldPoints::new(
            self.stores.application.clone(),
            self.stores.lane(&self.stores.application),
            self.adapter.clone(),
            Arc::new(kek()),
        )
    }

    pub(crate) async fn state(&self, id: Uuid) -> State {
        commit::point(self.stores.application.pool(), id)
            .await
            .unwrap()
            .state
    }

    async fn held_by_the_cdr(&self, key: &CommitKey) -> bool {
        point::lookup(&self.adapter, &self.ehr, key)
            .await
            .unwrap()
            .is_some()
    }
}

#[tokio::test]
async fn a_halt_holds_the_artefacts_points_and_only_an_operator_decides_them_after_the_lift() {
    if !admitted(
        "a_halt_holds_the_artefacts_points_and_only_an_operator_decides_them_after_the_lift",
    ) {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "a_halt_holds_the_artefacts_points_and_only_an_operator_decides_them_after_the_lift",
        async move {
            let case = case().await;
            let operator = admin("approver-1");
            let (first, second) = (key("halted-1"), key("halted-2"));
            let first_id = case.intend(&first).await;
            case.halts()
                .halt(&operator, Scope::Artefact(ARTEFACT), "recall")
                .await
                .unwrap();
            // A point made while the artefact is halted is held as well.
            let second_id = case.intend(&second).await;
            let pass = case.committer().pass().await.unwrap();
            assert_eq!(2, pass.len());
            assert!(pass.iter().all(|one| matches!(one.result, Ok(Ended::Held))));
            for (id, key) in [(first_id, &first), (second_id, &second)] {
                assert_eq!(State::Held, case.state(id).await);
                assert!(!case.held_by_the_cdr(key).await, "nothing reaches the CDR");
            }
            assert!(
                case.committer().pass().await.unwrap().is_empty(),
                "a held point is not attempted"
            );
            assert!(matches!(
                case.held().release(&operator, first_id, "checked").await,
                Err(DecisionRefusal::Halted)
            ));
            assert!(matches!(
                case.held().discard(&operator, second_id, "recalled").await,
                Err(DecisionRefusal::Halted)
            ));

            case.halts()
                .release(&operator, Scope::Artefact(ARTEFACT), "fixed")
                .await
                .unwrap();
            assert!(
                case.committer().pass().await.unwrap().is_empty(),
                "lifting a halt commits nothing by itself"
            );
            assert_eq!(State::Held, case.state(first_id).await);
            assert!(!case.held_by_the_cdr(&first).await);
            assert!(matches!(
                case.held()
                    .release(
                        &Person::new("o1", [Role::PrivacyOfficer]),
                        first_id,
                        "checked"
                    )
                    .await,
                Err(DecisionRefusal::Forbidden)
            ));
            assert!(matches!(
                case.held().release(&operator, first_id, " ").await,
                Err(DecisionRefusal::NoReason)
            ));

            case.held()
                .release(&operator, first_id, "checked")
                .await
                .unwrap();
            let pass = case.committer().pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(matches!(
                pass[0].result,
                Ok(Ended::Commit(Outcome::Committed { .. }))
            ));
            assert_eq!(State::Committed, case.state(first_id).await);
            assert!(case.held_by_the_cdr(&first).await);

            assert!(matches!(
                case.held().discard(&operator, second_id, "recalled").await,
                Ok(Discarded::Discarded(_))
            ));
            assert_eq!(State::Discarded, case.state(second_id).await);
            assert!(!case.held_by_the_cdr(&second).await);
            let decisions =
                ferrotask_store::history::rows(case.stores.application.pool(), second_id)
                    .await
                    .unwrap()
                    .iter()
                    .filter(|row| row.event_kind == commit::COMMIT_DECISION)
                    .count();
            assert_eq!(1, decisions, "the decision is in the point's history");
            assert!(matches!(
                case.held().release(&operator, second_id, "again").await,
                Err(DecisionRefusal::NotHeld)
            ));
        },
    )
    .await;
}

#[tokio::test]
async fn an_intent_point_the_cdr_already_holds_is_recorded_committed_when_the_halt_reaches_it() {
    if !admitted(
        "an_intent_point_the_cdr_already_holds_is_recorded_committed_when_the_halt_reaches_it",
    ) {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "an_intent_point_the_cdr_already_holds_is_recorded_committed_when_the_halt_reaches_it",
        async move {
            let case = case().await;
            let key = key("in-flight");
            let id = case.intend(&key).await;
            let mut tx = case.stores.application.pool().begin().await.unwrap();
            let claimed = commit::lock(&mut tx, id).await.unwrap().unwrap();
            let opened = claimed.open(&mut tx, &kek()).await.unwrap();
            let composition: Box<serde_json::value::RawValue> =
                serde_json::from_slice(&opened.composition).unwrap();
            tx.rollback().await.unwrap();
            // The call in flight when the halt is set reaches the CDR.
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
            case.halts()
                .halt(&admin("approver-1"), Scope::Global, "recall")
                .await
                .unwrap();
            let pass = case.committer().pass().await.unwrap();
            assert_eq!(1, pass.len());
            assert!(
                matches!(pass[0].result, Ok(Ended::Commit(Outcome::Adopted(_)))),
                "{:?}",
                pass[0].result
            );
            assert_eq!(State::Committed, case.state(id).await, "never held");
        },
    )
    .await;
}

#[tokio::test]
async fn a_performers_commit_during_a_halt_reaches_the_cdr_and_is_never_a_commit_point() {
    if !admitted("a_performers_commit_during_a_halt_reaches_the_cdr_and_is_never_a_commit_point") {
        return;
    }
    deviates_on_ehrbase(
        &[655, 656],
        "a_performers_commit_during_a_halt_reaches_the_cdr_and_is_never_a_commit_point",
        async move {
            let case = case().await;
            case.halts()
                .halt(&admin("approver-1"), Scope::Global, "recall")
                .await
                .unwrap();
            let key = key("performer");
            let composition = case
                .template
                .compose(
                    &case.flat,
                    &key,
                    &Origin::Task,
                    "2026-12-11T09:30:00Z".parse().unwrap(),
                )
                .unwrap();
            case.adapter
                .register_query(&point::key_query())
                .await
                .unwrap();
            // A performer's commit is made in the performer's own request, through
            // the attempt with no store, under the performer's identity.
            let outcome = point::attempt(
                &case.adapter,
                point::Attempt {
                    ehr: &case.ehr,
                    key: &key,
                    composition: serde_json::value::to_raw_value(&composition).unwrap(),
                    committer: &serde_json::from_str(r#"{"_type":"PARTY_SELF"}"#).unwrap(),
                    description: None,
                },
            )
            .await
            .unwrap();
            assert!(matches!(outcome, Outcome::Committed { .. }));
            let points: i64 = sqlx::query_scalar("SELECT count(*) FROM commit_point")
                .fetch_one(case.stores.application.pool())
                .await
                .unwrap();
            assert_eq!(0, points, "a performer's commit is never stored");
        },
    )
    .await;
}

#[tokio::test]
async fn a_commit_pass_stays_within_its_statements() {
    if !admitted("a_commit_pass_stays_within_its_statements") {
        return;
    }
    for (points, gate) in [(1, "commit_pass_1"), (4, "commit_pass_4")] {
        // NOTE: no specification governs this: our own design; each gate runs in a store of its own, so a pass counts only its own points.
        let case = case().await;
        let committer = case.committer();
        for n in 0..points {
            case.intend(&key(&format!("{gate}-{n}"))).await;
        }
        statements::reset(case.stores.owner.pool()).await.unwrap();
        let pass = committer.pass().await.unwrap();
        let counted = statements::count(case.stores.owner.pool(), "task_app")
            .await
            .unwrap();
        assert_eq!(points, pass.len());
        statements::within(gate, counted).unwrap();
    }
}
