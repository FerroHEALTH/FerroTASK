// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The A2b worklist priority against the store (`docs/architecture.md`
//! sections 10.1 to 10.3): an unattended act applies only when the grant,
//! the halts, both ceilings, the switch, the CDR's declaration and every
//! input allow it and changes nothing otherwise, and the sweep reverts it,
//! each act in its own transaction, once a retirement, a lapse, a halt, a
//! lowered ceiling, the switch turned off or a lost declaration ends its
//! authorisation, leaving a clinician's priority as they set it. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrotask_engine::automation::run::RevertCause;
use ferrotask_engine::execution::{Act as ExecAct, Caller, Loaded, Source};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_engine::worklist::Priority;
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::priority::{Act, Outcome, Priorities, Unmet};
use ferrotask_store::artefact::{self, Retirement};
use ferrotask_store::execution;
use ferrotask_store::executor;
use ferrotask_store::halt::{self, Change, Scope};
use ferrotask_store::priority::{self as stored, Reset};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::settings::{self, NewRow, State};
use ferrotask_store::subject;
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;
use uuid::Uuid;

use crate::deploy_e2e::{content_hash, run};
use crate::settings_e2e::{Stores, admitted, stores};

/// The canonical bytes of the decision module whose output sets the
/// priority.
const MODULE_BYTES: &[u8] = br#"{"intended_use":{"automation_ceiling":"unattended_derived"}}"#;
/// The canonical bytes of a later version of the module, the same JSON
/// spaced otherwise.
const NEWER_MODULE: &[u8] = br#"{"intended_use": {"automation_ceiling":"unattended_derived"}}"#;

/// The work plan definition.
fn plan_hash() -> [u8; 32] {
    content_hash(&serde_json::to_vec(&work_plan()).unwrap())
}

/// The decision module whose output sets the priority.
fn module_hash() -> [u8; 32] {
    content_hash(MODULE_BYTES)
}

/// A later version of the module.
fn newer_hash() -> [u8; 32] {
    content_hash(NEWER_MODULE)
}

/// The OPT the module compiled against.
const OPT: [u8; 32] = [0x0c; 32];
/// The deployment serving the module.
const DEPLOYMENT: &str = "4c3f0a1e-2b3d-4e5f-8a9b-0c1d2e3f4a51";
/// The subject's EHR.
const EHR: &str = "3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5a71";
/// The execution.
pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d800);

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

pub(crate) fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn at(text: &str) -> ZonedDateTime {
    text.parse().unwrap()
}

pub(crate) fn work_plan() -> WorkPlan {
    let task = |id: &str| {
        json!({
            "_type": "PERFORMABLE_TASK", "id": id, "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": id}, "required": true
        })
    };
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Ward round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "parallel", "join": "all",
                "members": [task("t1"), task("t2")]
            }
        }]
    }))
    .unwrap()
}

/// Inserts an approved artefact `hash` with `canonical`, as `owner`.
pub(crate) async fn approved(stores: &Stores, hash: [u8; 32], kind: &str, canonical: &[u8]) {
    let (hash, canonical, opt) = (hex::encode(hash), hex::encode(canonical), hex::encode(OPT));
    run(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{hash}', 'hex'), '{kind}', 'a-{hash}', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{hash}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{opt}', 'hex')])"
        ),
    )
    .await;
}

/// Grants `worklist_priority` on `hash` against [`OPT`], as `owner`.
async fn granted(stores: &Stores, hash: [u8; 32]) {
    let (hash, opt) = (hex::encode(hash), hex::encode(OPT));
    run(
        &stores.owner,
        format!(
            "INSERT INTO automation_grant (artefact_hash, state, actions, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES (decode('{hash}', 'hex'), 'enabled', ARRAY['worklist_priority'], 'clinician-b', 'ok', 'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{opt}', 'hex')])"
        ),
    )
    .await;
}

/// Deploys `hash` with `ceiling` as version `version`, as `owner`.
async fn deployed(stores: &Stores, hash: [u8; 32], ceiling: &str, version: i32) {
    let hash = hex::encode(hash);
    run(
        &stores.owner,
        format!(
            "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
             VALUES ('{DEPLOYMENT}', {version}, decode('{hash}', 'hex'), '{{\"automation_ceiling\": \"{ceiling}\"}}', 'deployer', decode(repeat('ee', 32), 'hex'))"
        ),
    )
    .await;
}

/// Approves the `automation` setting's switch as `on`.
pub(crate) async fn switch(stores: &Stores, on: bool) {
    let lane = stores.lane(&stores.application);
    let value =
        serde_json::value::RawValue::from_string(format!("{{\"unattended_clinical\": {on}}}"))
            .unwrap();
    let entry = serde_json::value::RawValue::from_string(
        r#"{"type":"setting","step":"approved","group":"automation"}"#.to_owned(),
    )
    .unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    settings::insert(
        &mut tx,
        NewRow {
            group: "automation",
            schema_version: 1,
            value: &value,
            state: State::Approved,
            replaces: None,
            proposal: None,
            proposer: "administrator",
            approver: Some("clinician-b"),
            refuser: None,
        },
        &entry,
        lane.signer(),
        lane.view(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// A store where the module may set priorities, with [`EXECUTION`]'s two
/// tasks available and the subject's key.
async fn case() -> (Stores, SubjectKey) {
    let stores = stores().await;
    approved(&stores, module_hash(), "cds", MODULE_BYTES).await;
    granted(&stores, module_hash()).await;
    deployed(&stores, module_hash(), "unattended_derived", 1).await;
    switch(&stores, true).await;
    let key = subject::key_for(stores.application.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    executing(&stores, EHR, &key).await;
    (stores, key)
}

/// Starts [`EXECUTION`] for the EHR `ehr` under `key`, its two tasks
/// available.
pub(crate) async fn executing(stores: &Stores, ehr: &str, key: &SubjectKey) {
    approved(
        stores,
        plan_hash(),
        "tp",
        &serde_json::to_vec(&work_plan()).unwrap(),
    )
    .await;
    executing_as(stores, (EXECUTION, ehr), key).await;
}

/// Starts the execution `id` of the approved [`plan_hash`] for the EHR `ehr`
/// under `key`, its two tasks available.
async fn executing_as(stores: &Stores, (id, ehr): (Uuid, &str), key: &SubjectKey) {
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: "2026-12-11T09:30:00Z".to_owned(),
    };
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let plan = work_plan();
    let recording = ferrotask_store::transition::Recording {
        data_category: "default",
        subject: Some(key),
        service: Some("ferrotask-service"),
        keyring: None,
    };
    let no_parameters: [Supplied; 0] = [];
    executor::create(
        stores.application.pool(),
        &Create {
            definition: &plan,
            content_hash: &hex::encode(plan_hash()),
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &person,
            ehr_id: Some(HierObjectId::new(ehr).unwrap()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &no_parameters,
            uid: id.into(),
            history_head: Uuid::nil().into(),
            act: ExecAct {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording,
    )
    .await
    .unwrap();
    executor::activate(
        stores.application.pool(),
        &FixtureCdr::default(),
        id,
        None,
        &plan,
        ExecAct {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording,
    )
    .await
    .unwrap();
}

fn priorities(stores: &Stores, declaration: Declaration) -> Priorities {
    Priorities::new(
        stores.application.clone(),
        Arc::new(kek()),
        "ferrotask-service",
        CdrDeclaration::new(declaration),
    )
}

async fn apply(priorities: &Priorities, key: &SubjectKey, inputs_present: bool) -> Outcome {
    priorities
        .apply(&Act {
            subject: key,
            code: Priority::Urgent,
            artefact_hash: &module_hash(),
            template_hashes: &[OPT],
            decision_record: "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9fd801",
            inputs_present,
            now: &at("2026-12-11T10:00:00+00:00[UTC]"),
        })
        .await
        .unwrap()
}

/// Each task's item id and priority code.
async fn codes(stores: &Stores, key: &SubjectKey) -> Vec<(String, Option<String>, Uuid)> {
    let mut conn = stores.application.pool().acquire().await.unwrap();
    let mut found: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) => Some((
                task.item_id.clone(),
                task.priority
                    .as_deref()
                    .map(|code| code.defining_code.code_string.clone()),
                execution::uuid(&task.uid).unwrap(),
            )),
            ItemExecution::GroupExecution(_) => None,
        })
        .collect();
    found.sort();
    found
}

fn plain(found: &[(String, Option<String>, Uuid)]) -> Vec<(&str, Option<&str>)> {
    found
        .iter()
        .map(|(item, code, _)| (item.as_str(), code.as_deref()))
        .collect()
}

#[tokio::test]
async fn an_unattended_act_applies_only_when_every_condition_holds() {
    if !admitted("an_unattended_act_applies_only_when_every_condition_holds") {
        return;
    }
    let (stores, key) = case().await;
    assert_eq!(
        Outcome::Proposed(vec![Unmet::Declaration]),
        apply(&priorities(&stores, Declaration::Unread), &key, true).await,
        "an unread declaration makes the act a proposal"
    );
    let declared = priorities(&stores, Declaration::Declared);
    assert_eq!(
        Outcome::Proposed(vec![Unmet::Inputs]),
        apply(&declared, &key, false).await,
        "an absent input makes the act a proposal"
    );
    assert_eq!(
        vec![("t1", None), ("t2", None)],
        plain(&codes(&stores, &key).await),
        "a proposal changes no order"
    );
    let Outcome::Applied { tasks, .. } = apply(&declared, &key, true).await else {
        panic!("every condition holds");
    };
    assert_eq!(2, tasks.len());
    assert_eq!(
        vec![("t1", Some("urgent")), ("t2", Some("urgent"))],
        plain(&codes(&stores, &key).await)
    );
    let changed_opt = declared
        .apply(&Act {
            subject: &key,
            code: Priority::Stat,
            artefact_hash: &module_hash(),
            template_hashes: &[[0x0d; 32]],
            decision_record: "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9fd802",
            inputs_present: true,
            now: &at("2026-12-11T10:05:00+00:00[UTC]"),
        })
        .await
        .unwrap();
    assert_eq!(
        Outcome::Proposed(vec![Unmet::Grant]),
        changed_opt,
        "a program compiled against another OPT holds no grant until a new one is made"
    );
    switch(&stores, false).await;
    assert_eq!(
        Outcome::Proposed(vec![Unmet::Switch]),
        apply(&declared, &key, true).await
    );
}

/// What ends the authorisation in a case.
#[derive(Debug, Clone, Copy)]
enum Ending {
    Retire,
    Halt,
    Lower,
    Redeploy,
    SwitchOff,
    Undeclare,
}

/// Ends the authorisation by `ending`, and returns the service a lost
/// declaration sweeps with.
async fn end(stores: &Stores, ending: Ending) -> Option<Priorities> {
    let lane = stores.lane(&stores.application);
    match ending {
        Ending::Retire => {
            let mut tx = stores.application.pool().begin().await.unwrap();
            artefact::retire(
                &mut tx,
                lane.signer(),
                lane.view(),
                &Retirement {
                    artefact: &module_hash(),
                    retirer: "clinician-b",
                    role: "clinical-approver",
                    reason: "recall",
                    risk_reference: "risk-2",
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
        Ending::Halt => {
            let mut tx = stores.application.pool().begin().await.unwrap();
            halt::set(
                &mut tx,
                lane.signer(),
                lane.view(),
                Change {
                    scope: Scope::Artefact(module_hash()),
                    halted: true,
                    set_by: "clinician-b",
                    reason: "recall",
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
        Ending::Lower => deployed(stores, module_hash(), "proposal", 2).await,
        Ending::Redeploy => {
            approved(stores, newer_hash(), "cds", NEWER_MODULE).await;
            granted(stores, newer_hash()).await;
            deployed(stores, newer_hash(), "unattended_derived", 2).await;
        }
        Ending::SwitchOff => switch(stores, false).await,
        Ending::Undeclare => return Some(priorities(stores, Declaration::Undeclared)),
    }
    None
}

/// Applies the act, has a clinician reset `t2`, ends the authorisation by
/// `ending`, sweeps and returns what the sweep reverted and the tasks'
/// priorities after it.
async fn ended_by(ending: Ending) -> (Vec<(RevertCause, usize)>, Vec<(String, Option<String>)>) {
    let (stores, key) = case().await;
    let declared = priorities(&stores, Declaration::Declared);
    assert!(matches!(
        apply(&declared, &key, true).await,
        Outcome::Applied { .. }
    ));
    let t2 = codes(&stores, &key).await[1].2;
    let nurse = PartyProxy::PartyIdentified(
        PartyIdentifiedData {
            external_ref: None,
            name: Some("nurse-a".to_owned()),
            identifiers: None,
        }
        .into(),
    );
    let lane = stores.lane(&stores.application);
    let mut tx = stores.application.pool().begin().await.unwrap();
    stored::reset(
        &mut tx,
        &kek(),
        lane.signer(),
        lane.view(),
        &Reset {
            task: t2,
            priority: Some(Priority::Stat),
            performer: &nurse,
            by: "nurse-a",
            now: &at("2026-12-11T10:10:00+00:00[UTC]"),
            data_category: "default",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let now = at("2026-12-11T10:20:00+00:00[UTC]");
    assert_eq!(
        0,
        declared.sweep(&now).await.unwrap().reverted.len(),
        "nothing is reverted while every condition holds"
    );
    let sweeper = end(&stores, ending).await.unwrap_or(declared);
    let swept = sweeper.sweep(&now).await.unwrap();
    assert_eq!(1, swept.set_back, "{ending:?}");
    assert_eq!(
        0,
        sweeper.sweep(&now).await.unwrap().reverted.len(),
        "an act is reverted once"
    );
    let after = codes(&stores, &key)
        .await
        .into_iter()
        .map(|(item, code, _)| (item, code))
        .collect();
    (swept.reverted.into_iter().collect(), after)
}

async fn reverts(ending: Ending, cause: RevertCause) {
    let (reverted, after) = ended_by(ending).await;
    assert_eq!(vec![(cause, 1)], reverted, "{ending:?}");
    assert_eq!(
        vec![
            ("t1".to_owned(), None),
            ("t2".to_owned(), Some("stat".to_owned()))
        ],
        after,
        "{ending:?}: the act's value goes back to none and the clinician's priority stays"
    );
}

#[tokio::test]
async fn a_retirement_reverts_the_priority() {
    if admitted("a_retirement_reverts_the_priority") {
        reverts(Ending::Retire, RevertCause::Retirement).await;
    }
}

#[tokio::test]
async fn a_halt_reverts_the_priority() {
    if admitted("a_halt_reverts_the_priority") {
        reverts(Ending::Halt, RevertCause::Halt).await;
    }
}

#[tokio::test]
async fn a_lowered_ceiling_reverts_the_priority() {
    if admitted("a_lowered_ceiling_reverts_the_priority") {
        reverts(Ending::Lower, RevertCause::Ceiling).await;
    }
}

#[tokio::test]
async fn a_new_version_deployed_lapses_the_grant_and_reverts_the_priority() {
    if admitted("a_new_version_deployed_lapses_the_grant_and_reverts_the_priority") {
        reverts(Ending::Redeploy, RevertCause::Lapse).await;
    }
}

#[tokio::test]
async fn the_switch_turned_off_reverts_the_priority() {
    if admitted("the_switch_turned_off_reverts_the_priority") {
        reverts(Ending::SwitchOff, RevertCause::Switch).await;
    }
}

#[tokio::test]
async fn a_lost_declaration_reverts_the_priority() {
    if admitted("a_lost_declaration_reverts_the_priority") {
        reverts(Ending::Undeclare, RevertCause::Declaration).await;
    }
}

// NOTE: docs/architecture.md section 10.1: a new task execution is a new input for its subject's A2b modules.
#[tokio::test]
async fn a_new_task_execution_marks_its_subject_for_evaluation_again() {
    if !admitted("a_new_task_execution_marks_its_subject_for_evaluation_again") {
        return;
    }
    let (stores, key) = case().await;
    let marks: Vec<(Uuid, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT key_id, artefact_hash FROM reevaluation")
            .fetch_all(stores.application.pool())
            .await
            .unwrap();
    assert_eq!(
        vec![(key.key_id(), None)],
        marks,
        "one mark for the subject, every module"
    );
}

/// The statements the application's role runs for one sweep that reverts
/// nothing, but for what a new pooled connection runs on `pg_catalog`: the
/// TLS check at its start and the driver's type lookups at first use.
async fn swept(stores: &Stores, priorities: &Priorities) -> i64 {
    run(
        &stores.owner,
        "SELECT pg_stat_statements_reset()".to_owned(),
    )
    .await;
    let swept = priorities
        .sweep(&at("2026-12-11T10:05:00+00:00[UTC]"))
        .await
        .unwrap();
    assert!(swept.reverted.is_empty(), "nothing is reverted: {swept:?}");
    sqlx::query_scalar(
        "SELECT coalesce(sum(s.calls), 0)::bigint FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid \
         WHERE r.rolname = 'task_app' AND s.query NOT LIKE '%pg_catalog.%'",
    )
    .fetch_one(stores.owner.pool())
    .await
    .unwrap()
}

// NOTE: no specification governs this: our own design; the sweep judges each program once, so its cost follows the programs and not the values.
#[tokio::test]
async fn a_sweep_runs_as_many_statements_for_ten_values_as_for_two() {
    if !admitted("a_sweep_runs_as_many_statements_for_ten_values_as_for_two") {
        return;
    }
    let (stores, key) = case().await;
    run(
        &stores.owner,
        "CREATE EXTENSION IF NOT EXISTS pg_stat_statements".to_owned(),
    )
    .await;
    let declared = priorities(&stores, Declaration::Declared);
    assert!(matches!(
        apply(&declared, &key, true).await,
        Outcome::Applied { .. }
    ));
    let two = swept(&stores, &declared).await;
    for n in 1..=4_u128 {
        let ehr = Uuid::from_u128(0x3b1f_6a52_2c4d_4e8f_9a1b_0c2d_3e4f_5b00 + n).to_string();
        let other = subject::key_for(stores.application.pool(), &ehr, &lookup(), &kek())
            .await
            .unwrap();
        executing_as(
            &stores,
            (Uuid::from_u128(EXECUTION.as_u128() + n), &ehr),
            &other,
        )
        .await;
        assert!(matches!(
            apply(&declared, &other, true).await,
            Outcome::Applied { .. }
        ));
    }
    assert_eq!(10, stored_values(&stores).await, "ten live values");
    assert_eq!(
        two,
        swept(&stores, &declared).await,
        "the same statements for ten values"
    );
}

/// The live priority values in the store.
async fn stored_values(stores: &Stores) -> i64 {
    let mut conn = stores.application.pool().acquire().await.unwrap();
    i64::try_from(stored::live_values(&mut conn).await.unwrap().len()).unwrap()
}
