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
//! the restore dropped is adopted by its key.
//!
//! The other cases restore a lost window that holds journal entries: the
//! recovery lane replays a halt, a retirement and an artefact upload from
//! the sink before the lift (step 2); `erasure replay` erases a subject the
//! window erased, whose point the reconciliation never commits (steps 3 and
//! 4); a restore between a commit and its mark replays only the later
//! entries and stays lifted; an `erase` event parked during a sink outage
//! is read again from the positioned feed; and on a CDR that serves only
//! after its cursor the poll reads the lost window again from the restore
//! point. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the plan is built as canonical JSON, the wire seam of the generated model"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument, Origin};
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, Outcome};
use ferrotask_cdr::feed::{ItsRestFeed, Reader as FeedReader};
use ferrotask_engine::arm;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort as _, EhrId, EngineAudit, Template, TemplateId};
use ferrotask_engine::change::FeedDomain;
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::{self, Task, WorkedBy};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_server::change::ChangeLane;
use ferrotask_server::commit::{Committer, Ended, Intent, intend};
use ferrotask_server::config::keys::{JournalKey, journal_user_id};
use ferrotask_server::halt::{HaltService, Refusal as HaltRefusal};
use ferrotask_server::journal::Lane;
use ferrotask_server::recovery::{find_done, find_lost, lines, rearm_timers, replay_window};
use ferrotask_server::scheduler::{Recorded, Scheduler, TimerEffect};
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_store::artefact::{ApprovalState, Retirement, retire, state};
use ferrotask_store::commit::{self as store_commit, State};
use ferrotask_store::erasure::{self, Erasure};
use ferrotask_store::erasure_replay::erasure_replay;
use ferrotask_store::executor;
use ferrotask_store::feed::{self, Erasures};
use ferrotask_store::halt::Scope;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::journal::SigningRole;
use ferrotask_store::journal::check::Finding;
use ferrotask_store::journal::publish::{Outcome as Published, SegmentPolicy};
use ferrotask_store::journal::replay::{Keyring, Replayed, Report};
use ferrotask_store::privacy::Journal as PrivacyJournal;
use ferrotask_store::recovery::{self, Rearmed};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::{self, Recording, Step};
use ferrotask_store::transport::StoreOptions;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_testkit::containers::{CdrKind, CdrOptions, cdr, cdr_with};
use ferrotask_testkit::seed::TEMPLATE_ID;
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
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::change_e2e::{READ as FEED, RUN, page, result_set};
use crate::commit_e2e::{seeded, template};
use crate::deploy_e2e::run as sql;
use crate::halt_e2e::SignerKey;
use crate::recovery_e2e::adapter as stub_adapter;
use crate::reference_cdr_e2e::{READER, adapter, reading, seeded as reference_seeded};
use crate::restored::{copy, maintenance, restore};
use crate::settings_e2e::{
    Stores, admin, admitted, journal, key as journal_key, offered, runs_against, stores,
};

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

/// A connection to the store as the login role `role`, whose password is
/// its name: `task_app` as a restarted replica or a second one opens.
async fn login(stores: &Stores, role: &str) -> Store {
    let url = stores.postgres.url();
    let (_, rest) = url.split_once('@').unwrap();
    let options = StoreOptions::from_url(
        "store.url",
        &SecretUrl::new(format!("postgres://{role}:{role}@{rest}")),
    )
    .unwrap()
    .with_root_certificate(stores.postgres.ca().as_bytes().to_vec());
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
        service: Some("ferrotask"),
    }
}

/// Stores the plan as its artefact's canonical bytes and approves it.
async fn approved(stores: &Stores) {
    let canonical = hex::encode(serde_json::to_vec(&plan()).unwrap());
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
}

/// Stores and approves the plan, and creates and activates [`EXECUTION`]
/// at noon for `ehr`; `check` is then offered.
async fn activated(stores: &Stores, ehr: &EhrId, key: &SubjectKey, cdr: &ItsRestCdr) {
    approved(stores).await;
    let plan = plan();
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
            content_hash: &hex::encode(ARTEFACT),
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
            "ferrotask",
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
    copy(&maintenance).await;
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
    restore(&maintenance).await;

    // The signer runs restore-anchor before the server starts.
    let signer =
        SignerKey(Key::generate(&["FerroTASK signer <signer@ferrotask.invalid>"]).unwrap());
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
    let restarted = login(&stores, "task_app").await;
    let second = login(&stores, "task_app").await;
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

/// The sink of the case.
fn file_sink(stores: &Stores) -> Sink {
    Sink::File(FileSink::new(stores.sink.path()))
}

/// The signer role's key, named as the journal certificates name it.
fn signer() -> SignerKey {
    SignerKey(Key::generate(&[journal_user_id(SigningRole::Signer).as_str()]).unwrap())
}

/// A privacy role's key.
fn privacy_key() -> Key {
    Key::generate(&[journal_user_id(SigningRole::Privacy).as_str()]).unwrap()
}

/// The three roles' journal certificates the recovery lane verifies the
/// window against.
fn keyring(privacy: &Key, signer: &SignerKey) -> Keyring {
    Keyring::new(
        journal_key().certificate().clone(),
        privacy.certificate().clone(),
        signer.0.certificate().clone(),
    )
}

/// Runs the signer's `restore-anchor` on the restored store, then the
/// check of a starting server, which finds safe mode; returns its lane.
async fn anchored(stores: &Stores, signer: &SignerKey) -> Arc<Lane> {
    ferrotask_store::restore::restore_anchor(
        stores.owner.pool(),
        &file_sink(stores),
        signer,
        signer,
        POLICY,
    )
    .await
    .unwrap();
    let lane = stores.lane(&stores.application);
    assert!(
        matches!(lane.check().await.unwrap().finding, Finding::SafeMode(_)),
        "the server starts in safe mode"
    );
    lane
}

/// What each replayed window entry did.
fn kinds(report: &Report) -> Vec<Replayed> {
    report
        .entries
        .iter()
        .map(|(_, replayed)| *replayed)
        .collect()
}

/// The privacy role's connection, with its login role made first.
async fn privacy_store(stores: &Stores) -> Store {
    sql(
        &stores.owner,
        "CREATE ROLE task_privacy LOGIN PASSWORD 'task_privacy' IN ROLE ferrotask_privacy"
            .to_owned(),
    )
    .await;
    login(stores, "task_privacy").await
}

/// The journal lane of a privacy-role job on `store`.
fn privacy_lane(stores: &Stores, store: &Store, key: &Key) -> Arc<Lane> {
    Lane::new(
        store.clone(),
        file_sink(stores),
        Arc::new(
            JournalKey::from_key(key)
                .unwrap()
                .into_role(SigningRole::Privacy),
        ),
    )
}

/// Runs `erasure replay` as the privacy role, as the job does, and returns
/// the subjects it erased.
async fn erasure_replayed(lane: &Lane, store: &Store) -> Vec<Uuid> {
    lane.pass(POLICY).await.unwrap();
    let replayed = erasure_replay(
        store.pool(),
        PrivacyJournal {
            signer: lane.signer(),
            view: lane.view(),
        },
    )
    .await
    .unwrap();
    lane.pass(POLICY).await.unwrap();
    replayed.erased
}

/// Counts the rows `statement` selects, as the owner.
async fn count(stores: &Stores, statement: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(statement.to_owned()))
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

fn clinician() -> Person {
    Person::new("clinician-1", [Role::ClinicalApprover])
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn a_halt_a_retirement_and_an_upload_of_the_lost_window_are_replayed_before_the_lift() {
    let case = "a_halt_a_retirement_and_an_upload_of_the_lost_window_are_replayed_before_the_lift";
    if !admitted(case) || !runs_against(CdrKind::Reference, case) {
        return;
    }
    let cdr = cdr().await.unwrap();
    seeded(&cdr).await;
    let adapter = adapter(&cdr);
    let Template::Adl14(opt) = adapter
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    approved(&stores).await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: a global halt, the plan retired and an artefact
    // uploaded against the template the CDR serves, each published.
    let halts = HaltService::new(stores.application.clone(), Arc::clone(&lane));
    halts
        .halt(&clinician(), Scope::Global, "a recall of the guideline")
        .await
        .unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    retire(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Retirement {
            artefact: &ARTEFACT,
            retirer: "approver-2",
            role: "clinical-approver",
            reason: "superseded",
            risk_reference: "risk-2",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    let uploaded = upload(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Upload {
            kind: ArtefactKind::Tp,
            declared_id: "lost_window",
            version_label: "1.0.0",
            canonical: br#"{"declared_id":"lost_window"}"#,
            authors: &["author".to_owned()],
            uploader: "uploader",
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: opt.as_bytes(),
            }],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    assert_eq!(
        0,
        count(
            &stores,
            "SELECT count(*) FROM artefact WHERE declared_id = 'lost_window'"
        )
        .await,
        "the restored store lost the upload"
    );
    let signer = signer();
    let lane = anchored(&stores, &signer).await;
    let halts = HaltService::new(stores.application.clone(), Arc::clone(&lane));
    let refused = halts.lift_safe_mode(&admin("admin-1")).await.unwrap_err();
    assert!(matches!(refused, HaltRefusal::ReplayPending), "{refused:?}");

    // The recovery lane replays the window from the sink, the upload
    // checked against the template the CDR serves.
    let privacy = privacy_key();
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &adapter,
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the three changes");
    assert_eq!(vec![Replayed::Applied; 3], kinds(&report));
    assert!(
        recovery::report(stores.application.pool())
            .await
            .unwrap()
            .unwrap()
            .replayed
    );
    let mut connection = stores.application.pool().acquire().await.unwrap();
    assert_eq!(
        ApprovalState::Retired,
        state(&mut connection, &ARTEFACT).await.unwrap(),
        "the retirement holds again"
    );
    assert_eq!(
        ApprovalState::Draft,
        state(&mut connection, &uploaded).await.unwrap(),
        "the upload is stored again, awaiting approval"
    );
    drop(connection);
    assert_eq!(
        1,
        count(
            &stores,
            &format!("SELECT count(*) FROM template WHERE template_id = '{TEMPLATE_ID}'")
        )
        .await,
        "its template is stored again from the CDR's bytes"
    );

    halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    let in_force = halts.in_force().await.unwrap();
    assert!(!in_force.safe_mode);
    assert!(
        in_force.global,
        "the replayed halt stays on until it is released"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_erasure_of_the_lost_window_is_replayed_and_its_subject_never_committed_again() {
    let case = "an_erasure_of_the_lost_window_is_replayed_and_its_subject_never_committed_again";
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
    // Before the copy: a point written and not yet attempted.
    let pending = key(EXECUTION, NO_TASK, "pending");
    let pending_id = commits
        .intend(&stores.application, EXECUTION, &pending)
        .await;
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: the privacy role erases the subject.
    let privacy_store = privacy_store(&stores).await;
    let privacy = privacy_key();
    let erasing = privacy_lane(&stores, &privacy_store, &privacy);
    erasing.pass(POLICY).await.unwrap();
    let erased = erasure::erase_ehr(
        privacy_store.pool(),
        commits.ehr.as_str(),
        &lookup(),
        PrivacyJournal {
            signer: erasing.signer(),
            view: erasing.view(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(erased, Erasure::Erased { .. }), "{erased:?}");
    erasing.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    let held_keys = "SELECT count(*) FROM subject_key";
    assert_eq!(
        1,
        count(&stores, held_keys).await,
        "the restore brought the key back"
    );
    let signer = signer();
    let lane = anchored(&stores, &signer).await;

    // Step 2 leaves the privacy entry to the privacy role.
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &commits.adapter,
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the erasure request");
    assert_eq!(vec![Replayed::LeftToPrivacy], kinds(&report));

    // Step 4 before step 3: the point the CDR lacks is held, never written.
    assert_eq!(
        vec![(pending_id, "held".to_owned())],
        commits.pass(&stores.application).await
    );
    assert!(!commits.held(&pending).await);

    // Step 3: `erasure replay` erases the subject again, its point with it.
    let replaying = privacy_lane(&stores, &privacy_store, &privacy);
    assert_eq!(
        vec![commits.subject.key_id()],
        erasure_replayed(&replaying, &privacy_store).await
    );
    assert_eq!(
        0,
        count(&stores, held_keys).await,
        "the key is destroyed again"
    );
    assert_eq!(
        0,
        count(&stores, "SELECT count(*) FROM commit_point").await,
        "the erased subject's point went with its erasure"
    );

    lane.pass(POLICY).await.unwrap();
    HaltService::new(stores.application.clone(), Arc::clone(&lane))
        .lift_safe_mode(&admin("admin-1"))
        .await
        .unwrap();
    assert!(
        commits.pass(&stores.application).await.is_empty(),
        "the reconciliation attempts nothing for the erased subject"
    );
    assert!(
        !commits.held(&pending).await,
        "the CDR never receives a composition of the erased subject"
    );
}

/// The journal sequences the store holds, in order.
async fn outbox(stores: &Stores) -> Vec<i64> {
    sqlx::query_scalar("SELECT seq FROM journal_outbox ORDER BY seq")
        .fetch_all(stores.owner.pool())
        .await
        .unwrap()
}

/// Whether the store marks entry `seq` published.
async fn marked(stores: &Stores, seq: i64) -> bool {
    sqlx::query_scalar("SELECT published_at IS NOT NULL FROM journal_outbox WHERE seq = $1")
        .bind(seq)
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_restore_between_a_commit_and_its_mark_replays_the_later_entries_and_stays_lifted() {
    if !admitted(
        "a_restore_between_a_commit_and_its_mark_replays_the_later_entries_and_stays_lifted",
    ) {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let lane = stores.lane(&stores.application);
    lane.pass(POLICY).await.unwrap();
    let halts = HaltService::new(stores.application.clone(), Arc::clone(&lane));
    let halted = halts
        .halt(&clinician(), Scope::Global, "a recall of the guideline")
        .await
        .unwrap();
    // The restore point lies after the halt's commit and before its mark.
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;
    lane.pass(POLICY).await.unwrap();
    let released = halts
        .release(&clinician(), Scope::Global, "the recall is withdrawn")
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();

    restore(&maintenance).await;
    assert!(
        !marked(&stores, halted).await,
        "the restored store holds the halt unmarked"
    );
    let signer = signer();
    let lane = anchored(&stores, &signer).await;
    lane.pass(POLICY).await.unwrap();
    assert!(
        marked(&stores, halted).await,
        "the publisher marks the row the sink holds"
    );
    let before = outbox(&stores).await;

    let server = MockServer::start().await;
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy_key(), &signer),
        &stub_adapter(&server),
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the release");
    assert_eq!(
        vec![(released, Replayed::Applied)],
        report.entries,
        "the release is applied under its original sequence"
    );
    let mut expected = before.clone();
    expected.push(released);
    expected.sort_unstable();
    assert_eq!(
        expected,
        outbox(&stores).await,
        "the replay writes no new journal entry"
    );

    let halts = HaltService::new(stores.application.clone(), Arc::clone(&lane));
    halts.lift_safe_mode(&admin("admin-1")).await.unwrap();
    let pass = lane.pass(POLICY).await.unwrap();
    assert_eq!(
        None, pass.entered,
        "the next publisher run finds no restore"
    );
    assert!(
        matches!(pass.published.outcome, Published::Clean),
        "{:?}",
        pass.published.outcome
    );
    assert!(!matches!(
        lane.check().await.unwrap().finding,
        Finding::SafeMode(_)
    ));
    let in_force = halts.in_force().await.unwrap();
    assert!(!in_force.safe_mode, "safe mode stays lifted");
    assert!(!in_force.global, "the replayed release holds");
}

/// A change lane over the reference CDR that publishes through `journal`.
fn feed_lane(stores: &Stores, cdr: &ItsRestCdr, journal: Arc<Lane>) -> ChangeLane<Watches> {
    ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        journal,
        cdr.clone(),
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
    )
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn an_erase_event_parked_in_a_sink_outage_is_read_again_and_erases_the_ehr() {
    const CASE: &str = "an_erase_event_parked_in_a_sink_outage_is_read_again_and_erases_the_ehr";
    if !admitted(CASE) {
        return;
    }
    let Some(cdr) = offered(CASE, cdr_with(CdrOptions { admin: true }).await) else {
        return;
    };
    if offered(CASE, cdr.grant_change_feed(READER).await).is_none() {
        return;
    }
    let stores = stores().await;
    let seed = reference_seeded(&cdr, 2, 1).await;
    let (deleted, kept) = (
        seed.ehrs[0].ehr_id.as_str().to_owned(),
        seed.ehrs[1].ehr_id.as_str().to_owned(),
    );
    let mut keys = Vec::new();
    for ehr in [&deleted, &kept] {
        keys.push(
            subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
                .await
                .unwrap()
                .key_id(),
        );
    }
    let adapter = adapter(&cdr);
    let source = ItsRestFeed::new(adapter.clone(), FeedReader::new(READER).unwrap());
    let lane = stores.lane(&stores.application);
    feed_lane(&stores, &adapter, Arc::clone(&lane))
        .round(&source, FeedDomain::Clinical)
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;

    // The lost window: a halt is published, then during a sink outage the
    // CDR deletes an EHR and its `erase` event is parked, not journalled.
    HaltService::new(stores.application.clone(), Arc::clone(&lane))
        .halt(&clinician(), Scope::Global, "a recall of the guideline")
        .await
        .unwrap();
    lane.pass(POLICY).await.unwrap();
    let pending = "SELECT count(*) FROM erase_event_pending";
    let requested = "SELECT count(*) FROM erasure_request";
    std::fs::set_permissions(stores.sink.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let outage = stores.lane(&stores.application);
    let unread = outage.check().await;
    if offered(CASE, cdr.delete_ehr(&deleted).await).is_none() {
        std::fs::set_permissions(stores.sink.path(), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        return;
    }
    let parked = feed_lane(&stores, &adapter, outage)
        .round(&source, FeedDomain::Clinical)
        .await;
    std::fs::set_permissions(stores.sink.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(unread.is_err(), "the sink cannot be read");
    parked.unwrap();
    assert_eq!(
        (1, 0),
        (
            count(&stores, pending).await,
            count(&stores, requested).await
        ),
        "the event waits as a pending row"
    );

    restore(&maintenance).await;
    assert_eq!(0, count(&stores, pending).await, "the restore lost it");
    let signer = signer();
    let lane = anchored(&stores, &signer).await;

    // The positioned feed serves the event again from the restored
    // position; before the journal replay it waits as a pending row.
    feed_lane(&stores, &adapter, Arc::clone(&lane))
        .round(&source, FeedDomain::Clinical)
        .await
        .unwrap();
    assert_eq!(
        (1, 0),
        (
            count(&stores, pending).await,
            count(&stores, requested).await
        ),
        "the event is read again and parked until step 2 is complete"
    );
    let privacy = privacy_key();
    let mut done = None;
    let report = replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy, &signer),
        &adapter,
        &mut done,
    )
    .await
    .unwrap()
    .expect("the window holds the halt");
    assert_eq!(vec![Replayed::Applied], kinds(&report));
    // The change lane's tick journals the pending erasure first.
    let journalled = feed::journal_pending(
        stores.application.pool(),
        Erasures {
            signer: lane.signer(),
            view: lane.view(),
            lookup: &lookup(),
        },
    )
    .await
    .unwrap();
    assert_eq!(1, journalled);
    assert_eq!(
        (0, 1),
        (
            count(&stores, pending).await,
            count(&stores, requested).await
        )
    );

    let privacy_store = privacy_store(&stores).await;
    let replaying = privacy_lane(&stores, &privacy_store, &privacy);
    assert_eq!(
        vec![keys[0]],
        erasure_replayed(&replaying, &privacy_store).await,
        "erasure replay erases the deleted EHR's subject"
    );
    let held: Vec<Uuid> = sqlx::query_scalar("SELECT key_id FROM subject_key")
        .fetch_all(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(vec![keys[1]], held, "the other subject is kept");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the drill runs the restore procedure's steps in order, each checked where it happens"
)]
async fn on_a_cdr_that_serves_only_after_its_cursor_the_poll_reads_the_lost_window_again() {
    if !admitted("on_a_cdr_that_serves_only_after_its_cursor_the_poll_reads_the_lost_window_again")
    {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    // The restored position is 5 and the CDR's cursor stood at 7: this CDR
    // ignores the position and serves 8 first, whatever it is asked.
    Mock::given(method("GET"))
        .and(path(FEED))
        .and(query_param("domain", "clinical"))
        .and(query_param("after", "8"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(&[]), "application/json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(FEED))
        .and(query_param("domain", "clinical"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(&[8]), "application/json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(FEED))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(&[]), "application/json"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{FEED}/ack")))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/openehr/v1/definition/query/eu.ferrotask::changes_since/1.0.0",
        ))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    // The lost window's commits 6 and 7, as the change query reads them.
    Mock::given(method("POST"))
        .and(path(RUN))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            result_set(
                r#"["8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","c6","2099-01-01T00:00:00Z","v6::sys::1","249","vital_signs.v1"],["8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b","c7","2099-01-01T00:00:00Z","v7::sys::1","249","vital_signs.v1"]"#,
            ),
            "application/json",
        ))
        .mount(&server)
        .await;
    let cdr = stub_adapter(&server);
    let lane = reading(&stores, cdr.clone()).await;
    sql(
        &stores.owner,
        "INSERT INTO feed_position (feed_domain, processed_seq, acknowledged_seq) VALUES ('clinical', 5, 5)"
            .to_owned(),
    )
    .await;
    let pool = stores.application.pool();
    ferrotask_store::poll::since(pool).await.unwrap();
    let journal = stores.lane(&stores.application);
    journal.pass(POLICY).await.unwrap();
    let maintenance = maintenance(&stores.postgres).await;
    copy(&maintenance).await;
    restore(&maintenance).await;
    let signer = signer();
    let journal = anchored(&stores, &signer).await;

    // In safe mode the reader scans and the poll reads nothing.
    let runs = |requests: &[wiremock::Request]| {
        requests
            .iter()
            .filter(|request| request.url.path() == RUN)
            .map(|request| String::from_utf8_lossy(&request.body).into_owned())
            .collect::<Vec<_>>()
    };
    lane.tick().await;
    assert_eq!(
        Vec::<String>::new(),
        runs(&server.received_requests().await.unwrap()),
        "no poll in safe mode"
    );
    let mut done = None;
    replay_window(
        &stores.application,
        &file_sink(&stores),
        &keyring(&privacy_key(), &signer),
        &cdr,
        &mut done,
    )
    .await
    .unwrap();
    HaltService::new(stores.application.clone(), Arc::clone(&journal))
        .lift_safe_mode(&admin("admin-1"))
        .await
        .unwrap();

    // After the lift the read after 5 begins at the floor 8, so the lane
    // rewinds the poll to the restore point and reads 6 and 7 from there.
    let ticked = lane.tick().await;
    assert!(!ticked.failed, "{ticked:?}");
    let point: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM restore_point) * 1000000)::bigint FROM restore_epoch \
         WHERE record_kind = 'epoch'",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    let point = Timestamp::from_microsecond(point).unwrap().to_string();
    let polled = runs(&server.received_requests().await.unwrap());
    assert!(
        polled.first().is_some_and(|body| body.contains(&point)),
        "the poll reads from the restore point {point}: {polled:?}"
    );
    assert_eq!(
        instant("2099-01-01T00:00:00Z"),
        ferrotask_store::poll::since(pool).await.unwrap(),
        "the lost window's commits are read"
    );
    let read = polled.len();
    lane.tick().await;
    assert_eq!(
        read,
        runs(&server.received_requests().await.unwrap()).len(),
        "the rewind runs once per restore epoch"
    );
}
