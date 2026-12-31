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

mod deleted;
mod lost_window;
mod outbox;
mod replay;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument, Origin};
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, Outcome};
use ferrotask_cdr::feed::ItsRestFeed;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort as _, EhrId, EngineAudit, Template, TemplateId};
use ferrotask_engine::change::FeedDomain;
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_operator_api::settings::rights::Role;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_server::change::ChangeLane;
use ferrotask_server::commit::{Committer, Ended, Intent};
use ferrotask_server::config::keys::{JournalKey, journal_user_id};
use ferrotask_server::halt::HaltService;
use ferrotask_server::journal::Lane;
use ferrotask_server::recovery::{find_done, find_lost, lines, rearm_timers, replay_window};
use ferrotask_server::scheduler::{Recorded, Scheduler, TimerEffect};
use ferrotask_server::settings::migrate::run;
use ferrotask_server::settings::rights::Person;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_store::artefact::{ApprovalState, Retirement, retire, state};
use ferrotask_store::commit::State;
use ferrotask_store::erasure::{self, Erasure};
use ferrotask_store::erasure_replay::erasure_replay;
use ferrotask_store::executor;
use ferrotask_store::feed::{self, Erasures};
use ferrotask_store::halt::Scope;
use ferrotask_store::journal::SigningRole;
use ferrotask_store::journal::check::Finding;
use ferrotask_store::journal::lift::erasures_of;
use ferrotask_store::journal::publish::SegmentPolicy;
use ferrotask_store::journal::replay::{Keyring, Replayed, Report};
use ferrotask_store::privacy;
use ferrotask_store::recovery::{self, Rearmed};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::sink::{Sink, file::FileSink};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::Recording;
use ferrotask_store::transport::StoreOptions;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_testkit::containers::{CdrKind, CdrOptions, cdr, cdr_with};
use ferrotask_testkit::seed::TEMPLATE_ID;
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::change_e2e::{self, page, result_set};
use crate::commit_e2e::{intend, seeded, template};
use crate::deploy_e2e::run_sql;
use crate::executing::{kek, lookup};
use crate::halt_e2e::SignerKey;
use crate::recovery_e2e::stub_adapter;
use crate::reference_cdr_e2e::{self, READER, adapter, reading};
use crate::restore_replay_e2e::artefact;
use crate::restored::{copy, maintenance, restore};
use crate::settings_e2e::{self, Stores, admin, admitted, journal, offered, runs_against, stores};

const TEMPLATE_HASH: [u8; 32] = [0xf7; 32];
pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d001);
const LOST: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d002);
pub(crate) const POLICY: SegmentPolicy = SegmentPolicy {
    interval_months: 1,
    period_days: 1095,
};
/// The path of a commit key that names no item of the plan.
const NO_TASK: &str = "/definition/tasks/1";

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
pub(crate) fn plan() -> WorkPlan {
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
        subject: Some(key),
        service: Some("ferrotask"),
        keyring: None,
    }
}

/// Stores the plan as its artefact's canonical bytes and approves it.
pub(crate) async fn approved(stores: &Stores) {
    let canonical = hex::encode(serde_json::to_vec(&plan()).unwrap());
    let (artefact, template) = (hex::encode(artefact()), hex::encode(TEMPLATE_HASH));
    run_sql(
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
pub(crate) async fn activated(stores: &Stores, ehr: &EhrId, key: &SubjectKey, cdr: &ItsRestCdr) {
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
            content_hash: &hex::encode(artefact()),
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
        &crate::support::deployed(stores.application.pool(), &hex::encode(artefact())).await,
        recording(key),
    )
    .await
    .unwrap();
    executor::activate(
        stores.application.pool(),
        cdr,
        EXECUTION,
        None,
        &plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(key),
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
                artefact_hash: &artefact(),
                key,
                origin: &Origin::Module {
                    id: "restore_drill".to_owned(),
                    hash: artefact(),
                },
                ehr: &self.ehr,
                template: &self.template,
                flat: &self.flat,
                audit: &EngineAudit::new("dr-1", hex::encode(artefact())),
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
        point::lookup(&self.adapter, &self.ehr, key, point::Reads::Every)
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
    Scheduler::new(store.clone(), Arc::clone(lane), claimant.to_owned(), effect)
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

/// The sink of the case.
pub(crate) fn file_sink(stores: &Stores) -> Sink {
    Sink::File(FileSink::new(stores.sink.path()))
}

/// The signer role's key, named as the journal certificates name it.
pub(crate) fn signer() -> SignerKey {
    SignerKey(Key::generate(&[journal_user_id(SigningRole::Signer).as_str()]).unwrap())
}

/// A privacy role's key.
pub(crate) fn privacy_key() -> Key {
    Key::generate(&[journal_user_id(SigningRole::Privacy).as_str()]).unwrap()
}

/// The three roles' journal certificates the recovery lane verifies the
/// window against.
pub(crate) fn keyring(privacy: &Key, signer: &SignerKey) -> Keyring {
    Keyring::new(
        settings_e2e::key().certificate().clone(),
        privacy.certificate().clone(),
        signer.0.certificate().clone(),
    )
}

/// [`keyring`] as the halt service takes it.
pub(crate) fn certified(privacy: &Key, signer: &SignerKey) -> Arc<Keyring> {
    Arc::new(keyring(privacy, signer))
}

/// Runs the signer's `restore-anchor` on the restored store, then the
/// check of a starting server, which finds safe mode; returns its lane.
pub(crate) async fn anchored(stores: &Stores, signer: &SignerKey) -> Arc<Lane> {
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
pub(crate) fn kinds(report: &Report) -> Vec<Replayed> {
    report
        .entries
        .iter()
        .map(|(_, replayed)| *replayed)
        .collect()
}

/// The privacy role's connection, with its login role made first.
pub(crate) async fn privacy_store(stores: &Stores) -> Store {
    run_sql(
        &stores.owner,
        "CREATE ROLE task_privacy LOGIN PASSWORD 'task_privacy' IN ROLE ferrotask_privacy"
            .to_owned(),
    )
    .await;
    login(stores, "task_privacy").await
}

/// The journal lane of a privacy-role job on `store`.
pub(crate) fn privacy_lane(stores: &Stores, store: &Store, key: &Key) -> Arc<Lane> {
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

/// Runs `erasure replay` as the privacy role, as the job does; returns whom it erased.
async fn erasure_replayed(lane: &Lane, store: &Store, keys: &Keyring) -> Vec<Uuid> {
    lane.pass(POLICY).await.unwrap();
    let replayed = erasure_replay(
        store.pool(),
        privacy::Journal {
            signer: lane.signer(),
            view: lane.view(),
        },
        &erasures_of(lane.sink(), keys).await.unwrap(),
    )
    .await
    .unwrap();
    lane.pass(POLICY).await.unwrap();
    replayed.erased
}

/// Counts the rows `statement` selects, as the owner.
pub(crate) async fn count(stores: &Stores, statement: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(statement.to_owned()))
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

fn clinician() -> Person {
    Person::new("clinician-1", [Role::ClinicalApprover])
}
