// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The restore drill (`docs/architecture.md` sections 8.5 and 25.1, the
//! procedure of `docs/backup-and-restore.md`) against the reference CDR, a
//! running sink and the store's PostgreSQL. The store is copied as a
//! database at a point, work goes on against the CDR, and the copy is then
//! restored in its place under the same name: an older store, behind the
//! CDR. The signer's `restore-anchor` enters safe mode, a restarted replica
//! and a second one stay in it, the recovery lane records the lost
//! execution and the task done in the lost window and recomputes the
//! timers, the commit lane reconciles each point by its key and writes
//! nothing, and after the lift the timers fire once and an engine commit
//! the restore dropped is adopted by its key. The lost window holds no
//! journal entry, so the lift needs no journal replay. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the plan is built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::Arc;

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument, Origin};
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, Outcome};
use ferrotask_engine::arm;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{EhrId, EngineAudit};
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::{self, Task, WorkedBy};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_server::commit::{Committer, Ended, Intent, intend};
use ferrotask_server::halt::HaltService;
use ferrotask_server::journal::Lane;
use ferrotask_server::recovery::{find_done, find_lost, lines, rearm_timers};
use ferrotask_server::scheduler::{Recorded, Scheduler, TimerEffect};
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::commit::{self as store_commit, State};
use ferrotask_store::executor;
use ferrotask_store::journal::check::Finding;
use ferrotask_store::journal::publish::SegmentPolicy;
use ferrotask_store::recovery::{self, Rearmed};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::{self, Recording, Step};
use ferrotask_store::transport::StoreOptions;
use ferrotask_testkit::containers::{CdrKind, Postgres, cdr};
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;

use crate::commit_e2e::{seeded, template};
use crate::deploy_e2e::run as sql;
use crate::halt_e2e::SignerKey;
use crate::reference_cdr_e2e::adapter;
use crate::settings_e2e::{Stores, admin, admitted, journal, runs_against, stores};

const ARTEFACT: [u8; 32] = [0xe7; 32];
const TEMPLATE_HASH: [u8; 32] = [0xf7; 32];
const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d001);
const LOST: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d002);
const POLICY: SegmentPolicy = SegmentPolicy {
    interval_months: 1,
    period_days: 1095,
};
/// The path of a commit key that names no item of the plan.
const NO_TASK: &str = "/definition/tasks/1";

fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn instant(text: &str) -> Timestamp {
    text.parse().unwrap()
}

/// The superuser's connection to the cluster's maintenance database, from
/// which a database is copied and restored.
async fn maintenance(postgres: &Postgres) -> Store {
    let url = postgres.url().replace("/ferrotask?", "/postgres?");
    let options = StoreOptions::from_url("store.owner_url", &SecretUrl::new(url))
        .unwrap()
        .with_root_certificate(postgres.ca().as_bytes().to_vec());
    Store::connect(&options, 1).await.unwrap()
}

/// Ends every other session on the store's database, which a copy and a
/// restore of it need; each pool opens a new connection on its next use.
async fn disconnect(maintenance: &Store) {
    sql(
        maintenance,
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
         WHERE datname = 'ferrotask' AND pid <> pg_backend_pid()"
            .to_owned(),
    )
    .await;
}

/// A second application connection to the store, as a restarted replica
/// or a second one opens.
async fn replica(postgres: &Postgres) -> Store {
    let url = postgres.url();
    let (_, rest) = url.split_once('@').unwrap();
    let options = StoreOptions::from_url(
        "store.url",
        &SecretUrl::new(format!("postgres://task_app:task_app@{rest}")),
    )
    .unwrap()
    .with_root_certificate(postgres.ca().as_bytes().to_vec());
    Store::connect(&options, 2).await.unwrap()
}

fn task(id: &str, member: Option<(&str, Value)>) -> Value {
    let mut task = json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true
    });
    if let Some((name, value)) = member {
        task[name] = value;
    }
    task
}

fn timeout(after: &str) -> Value {
    json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": after},
        "outcome": "fail"
    })
}

/// A plan whose parallel body holds `dose`, due 30 minutes after it is
/// reached, `review`, which times out after two hours, and `check`, which
/// times out after one.
fn plan() -> WorkPlan {
    let dose = task(
        "dose",
        Some((
            "start",
            json!({
                "_type": "START_SPEC",
                "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT30M"}}],
                "override": "prohibited",
                "confirmation": "none"
            }),
        )),
    );
    let review = task("review", Some(("timeout", timeout("PT2H"))));
    let check = task("check", Some(("timeout", timeout("PT1H"))));
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.restore_drill.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Drill"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP",
                "id": "body",
                "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"},
                "required": true,
                "ordering": "parallel",
                "join": "all",
                "members": [dose, review, check]
            }
        }]
    }))
    .unwrap()
}

fn nurse() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartyIdentified(
            PartyIdentifiedData {
                external_ref: None,
                name: Some("nurse-a".to_owned()),
                identifiers: None,
            }
            .into(),
        ),
    }
}

fn recording(key: &SubjectKey) -> Recording<'_> {
    Recording {
        data_category: "default",
        subject: Some(key),
    }
}

/// Stores the plan as its artefact's canonical bytes, approves it, and
/// creates and activates [`EXECUTION`] at noon for `ehr`; `check` is then
/// offered.
async fn activated(stores: &Stores, ehr: &EhrId, key: &SubjectKey, cdr: &ItsRestCdr) {
    let plan = plan();
    let canonical = hex::encode(serde_json::to_vec(&plan).unwrap());
    let (artefact, template) = (hex::encode(ARTEFACT), hex::encode(TEMPLATE_HASH));
    sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{artefact}', 'hex'), 'tp', 'restore_drill', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{artefact}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{template}', 'hex')])"
        ),
    )
    .await;
    let (caller, at) = (
        nurse(),
        Iso8601DateTime {
            value: "2027-01-04T12:00:00Z".to_owned(),
        },
    );
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let parameters: [Supplied; 0] = [];
    executor::create(
        stores.application.pool(),
        &Create {
            definition: &plan,
            content_hash: &artefact,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &subject,
            ehr_id: Some(HierObjectId::new(ehr.as_str()).unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &parameters,
            uid: EXECUTION.into(),
            history_head: Uuid::nil().into(),
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(key),
    )
    .await
    .unwrap();
    executor::activate(
        stores.application.pool(),
        cdr,
        EXECUTION,
        &plan,
        None,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(key),
    )
    .await
    .unwrap();
    offer(stores, key, "check").await;
}

/// Makes the planned task `item` of [`EXECUTION`] available, the engine's
/// availability move.
async fn offer(stores: &Stores, key: &SubjectKey, item: &str) {
    let (id, row_version): (Uuid, i64) = sqlx::query_as(
        "SELECT item_execution_id, row_version FROM item_execution \
         WHERE execution_id = $1 AND item_id = $2",
    )
    .bind(EXECUTION)
    .bind(item)
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    let now = instant("2027-01-04T12:05:00Z").in_tz("UTC").unwrap();
    transition::apply(
        stores.application.pool(),
        id,
        row_version,
        recording(key),
        |stored| {
            let ItemExecution::TaskExecution(task) = &stored.record else {
                panic!("a task");
            };
            let facts = Task {
                worked_by: WorkedBy::Person,
                commits: lifecycle::Commits::ToEhr,
            };
            arm::enable(task, facts, Attribution::system(), &now).map(|(task, event)| Step {
                record: ItemExecution::TaskExecution(Box::new(task)),
                events: vec![event],
            })
        },
    )
    .await
    .unwrap();
}

/// The engine commits of one case: the CDR, the subject and the template.
struct Commits {
    adapter: ItsRestCdr,
    ehr: EhrId,
    subject: SubjectKey,
    template: CommitTemplate,
    flat: FlatDocument,
}

impl Commits {
    /// Writes the commit point of `key` for `execution` in `store`.
    async fn intend(&self, store: &Store, execution: Uuid, key: &CommitKey) -> Uuid {
        intend(
            store,
            &self.subject,
            &Intent {
                execution,
                artefact_hash: &ARTEFACT,
                key,
                origin: &Origin::Module {
                    id: "restore_drill".to_owned(),
                    hash: ARTEFACT,
                },
                ehr: &self.ehr,
                template: &self.template,
                flat: &self.flat,
                audit: &EngineAudit::new("dr-1", hex::encode(ARTEFACT)),
            },
            "2027-01-04T12:10:00Z".parse().unwrap(),
        )
        .await
        .unwrap()
    }

    /// Runs one pass of the commit lane over `store` and returns what each
    /// point it attempted ended as.
    async fn pass(&self, store: &Store) -> Vec<(Uuid, String)> {
        Committer::new(
            store.clone(),
            self.adapter.clone(),
            Arc::new(kek()),
            Backoff::default(),
        )
        .pass()
        .await
        .unwrap()
        .into_iter()
        .map(|attempted| {
            let ended = match attempted.result {
                Ok(Ended::Commit(Outcome::Committed { .. })) => "committed",
                Ok(Ended::Commit(Outcome::Adopted(_))) => "adopted",
                Ok(Ended::Held) => "held",
                Err(error) => panic!("an attempt failed: {error:?}"),
            };
            (attempted.commit_id, ended.to_owned())
        })
        .collect()
    }

    /// Whether the CDR holds a composition under `key`; a key on two
    /// compositions fails the read.
    async fn held(&self, key: &CommitKey) -> bool {
        point::lookup(&self.adapter, &self.ehr, key)
            .await
            .unwrap()
            .is_some()
    }
}

fn key(execution: Uuid, path: &str, point: &str) -> CommitKey {
    CommitKey::new(execution, path, point, 1).unwrap()
}

/// A scheduler of the replica on `store` over `lane`.
fn scheduler(store: &Store, lane: &Arc<Lane>, claimant: &str) -> Scheduler {
    let effect: Arc<dyn TimerEffect> = Arc::new(Recorded::new(claimant));
    Scheduler::new(
        store.clone(),
        SettingsCache::new(store.clone()),
        Arc::clone(lane),
        claimant.to_owned(),
        effect,
    )
}

/// Ticks `scheduler` at 18:00, after every timer of the plan is due, and
/// returns the kinds it fired in due order.
async fn fired(scheduler: &Scheduler) -> Vec<String> {
    let (_stop, running) = watch::channel(false);
    scheduler
        .tick(ClaimInstant::At(instant("2027-01-04T18:00:00Z")), &running)
        .await
        .fired
        .into_iter()
        .map(|due| due.kind)
        .collect()
}

/// The live timers of [`EXECUTION`]: kind and due instant, by due instant.
async fn live_timers(owner: &Store) -> Vec<(String, Timestamp)> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT kind, (extract(epoch FROM due_at) * 1000000)::bigint FROM timer \
         WHERE execution_id = $1 AND disarmed_at IS NULL AND fired_at IS NULL ORDER BY due_at",
    )
    .bind(EXECUTION)
    .fetch_all(owner.pool())
    .await
    .unwrap();
    rows.into_iter()
        .map(|(kind, micros)| (kind, Timestamp::from_microsecond(micros).unwrap()))
        .collect()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_older_store_restored_recovers_in_safe_mode_and_lifts() {
    let case = "an_older_store_restored_recovers_in_safe_mode_and_lifts";
    if !admitted(case) || !runs_against(CdrKind::Reference, case) {
        return;
    }
    let cdr = cdr().await.unwrap();
    let seed = seeded(&cdr).await;
    let adapter = adapter(&cdr);
    let (template, flat) = template(&adapter).await;
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let ehr = seed.ehrs[0].ehr_id.clone();
    let subject = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek())
        .await
        .unwrap();
    activated(&stores, &ehr, &subject, &adapter).await;
    let commits = Commits {
        adapter,
        ehr,
        subject,
        template,
        flat,
    };
    let half_past = instant("2027-01-04T12:30:00Z");
    let two = instant("2027-01-04T14:00:00Z");

    // Before the copy: one point committed and one written and not yet
    // attempted; the journal is published.
    let committed = key(EXECUTION, NO_TASK, "committed");
    let unmarked = key(EXECUTION, NO_TASK, "unmarked");
    let committed_id = commits
        .intend(&stores.application, EXECUTION, &committed)
        .await;
    assert_eq!(
        vec![(committed_id, "committed".to_owned())],
        commits.pass(&stores.application).await
    );
    let unmarked_id = commits
        .intend(&stores.application, EXECUTION, &unmarked)
        .await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    disconnect(&maintenance).await;
    sql(
        &maintenance,
        "CREATE DATABASE ferrotask_copy TEMPLATE ferrotask".to_owned(),
    )
    .await;
    // The lost window: the unmarked point commits, `check` is done by an
    // engine commit, another point commits, and an execution the copy does
    // not hold commits.
    assert_eq!(
        vec![(unmarked_id, "committed".to_owned())],
        commits.pass(&stores.application).await
    );
    let done = key(EXECUTION, "check", "done");
    let dropped = key(EXECUTION, NO_TASK, "dropped");
    for key in [&done, &dropped] {
        commits.intend(&stores.application, EXECUTION, key).await;
    }
    sql(
        &stores.owner,
        format!(
            "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record) \
             VALUES ('{LOST}', decode('{}', 'hex'), 'group', 'planned', '{{}}'::jsonb)",
            hex::encode(ARTEFACT)
        ),
    )
    .await;
    commits
        .intend(&stores.application, LOST, &key(LOST, NO_TASK, "lost"))
        .await;
    assert_eq!(3, commits.pass(&stores.application).await.len());

    // The restore: the copy replaces the store under its name.
    disconnect(&maintenance).await;
    sql(
        &maintenance,
        "DROP DATABASE ferrotask WITH (FORCE)".to_owned(),
    )
    .await;
    sql(
        &maintenance,
        "CREATE DATABASE ferrotask TEMPLATE ferrotask_copy".to_owned(),
    )
    .await;

    // The signer runs restore-anchor before the server starts.
    let signer = SignerKey(
        ferrohealth_openpgp_pq::key::Key::generate(&[
            "FerroTASK signer <signer@ferrotask.invalid>",
        ])
        .unwrap(),
    );
    let sink = || Sink::File(FileSink::new(stores.sink.path()));
    ferrotask_store::restore::restore_anchor(
        stores.owner.pool(),
        &sink(),
        &signer,
        &signer,
        POLICY,
    )
    .await
    .unwrap();

    // The server starts in safe mode, and so do a restarted replica and a
    // second one: each reads the stored row.
    let first = Lane::new(stores.application.clone(), sink(), journal());
    let restarted = replica(&stores.postgres).await;
    let second = replica(&stores.postgres).await;
    let lanes = [
        Arc::clone(&first),
        Lane::new(restarted.clone(), sink(), journal()),
        Lane::new(second.clone(), sink(), journal()),
    ];
    for lane in &lanes {
        assert!(
            matches!(lane.check().await.unwrap().finding, Finding::SafeMode(_)),
            "every replica reads safe mode from the store"
        );
    }
    let schedulers = [
        scheduler(&stores.application, &lanes[0], "replica-a"),
        scheduler(&restarted, &lanes[1], "replica-b"),
        scheduler(&second, &lanes[2], "replica-c"),
    ];
    for scheduler in &schedulers {
        assert!(
            fired(scheduler).await.is_empty(),
            "no timer fires before the lift"
        );
    }

    // The commit lane reconciles each point by its key and writes nothing.
    assert_eq!(
        vec![(unmarked_id, "adopted".to_owned())],
        commits.pass(&stores.application).await,
        "the point the lost window committed is adopted by its key"
    );
    assert!(
        commits.held(&unmarked).await,
        "the adopted point reads back on one composition"
    );

    // The recovery lane: the lost execution, the task done in the window,
    // then the timers from state.
    let (mut read, mut finished, mut rearmed) = (None, None, None);
    assert_eq!(
        Some(vec![LOST]),
        find_lost(&stores.application, &commits.adapter, &mut read)
            .await
            .unwrap()
    );
    let recorded = find_done(&stores.application, &commits.adapter, &kek(), &mut finished)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        1,
        recorded.len(),
        "only `check` is an open task a key names"
    );
    assert_eq!(
        Some(Rearmed {
            executions: 1,
            timers: 2
        }),
        rearm_timers(&stores.application, &kek(), &mut rearmed)
            .await
            .unwrap()
    );
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past),
            ("timeout".to_owned(), two)
        ],
        live_timers(&stores.owner).await,
        "the scope `check` left in the lost window holds no timer"
    );
    let report = recovery::report(stores.application.pool())
        .await
        .unwrap()
        .unwrap();
    assert!(report.replayed, "the lost window holds no journal entry");
    assert_eq!(vec![LOST], report.lost_executions);
    assert_eq!(Vec::<Uuid>::new(), report.held_commit_points);
    let printed = lines(&report).join("\n");
    assert!(
        printed.contains("2 timers armed over 1 executions"),
        "{printed}"
    );

    // The lift, after which the timers fire once across the replicas.
    HaltService::new(stores.application.clone(), Arc::clone(&first))
        .lift_safe_mode(&admin("admin-1"))
        .await
        .unwrap();
    let mut after = Vec::new();
    for scheduler in &schedulers {
        after.extend(fired(scheduler).await);
    }
    after.sort();
    assert_eq!(vec!["start/0".to_owned(), "timeout".to_owned()], after);

    // An engine commit the restore dropped: deriving its key again adopts
    // the composition the CDR holds, and nothing is written twice.
    assert!(commits.held(&dropped).await);
    let again = commits
        .intend(&stores.application, EXECUTION, &dropped)
        .await;
    assert_eq!(
        vec![(again, "adopted".to_owned())],
        commits.pass(&stores.application).await
    );
    assert!(
        commits.held(&dropped).await,
        "the key reads back on exactly one composition"
    );
    assert_eq!(
        State::Committed,
        store_commit::point(stores.application.pool(), again)
            .await
            .unwrap()
            .state
    );
    assert!(commits.held(&committed).await);
}
