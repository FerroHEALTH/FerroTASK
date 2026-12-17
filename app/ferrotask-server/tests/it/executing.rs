// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The fixtures the end-to-end cases share: an approved work plan executing
//! for one EHR, the keys its records are sealed under, the `automation`
//! switch and any other approved setting.

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_store::executor;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::settings::{self, NewRow, State};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;
use uuid::Uuid;

use crate::deploy_e2e::{content_hash, run_sql};
use crate::settings_e2e::Stores;

/// The work plan definition.
fn plan_hash() -> [u8; 32] {
    content_hash(&serde_json::to_vec(&work_plan()).unwrap())
}

/// The OPT every approved artefact compiled against.
const OPT: [u8; 32] = [0x0c; 32];
/// The execution.
pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_d800);

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

/// The key-encryption key under the id `kek-1`, the id the server
/// configurations of the binary's cases name.
pub(crate) fn kek_1() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

pub(crate) fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
    run_sql(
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

/// Approves the `automation` setting's switch as `on`.
pub(crate) async fn switch(stores: &Stores, on: bool) {
    approve_setting(
        stores,
        "automation",
        &format!("{{\"unattended_clinical\": {on}}}"),
    )
    .await;
}

/// Approves `value` as the setting `group`.
pub(crate) async fn approve_setting(stores: &Stores, group: &str, value: &str) {
    let lane = stores.lane(&stores.application);
    let value = serde_json::value::RawValue::from_string(value.to_owned()).unwrap();
    let entry = serde_json::value::RawValue::from_string(format!(
        r#"{{"type":"setting","step":"approved","group":"{group}"}}"#
    ))
    .unwrap();
    let mut tx = stores.application.pool().begin().await.unwrap();
    settings::insert(
        &mut tx,
        NewRow {
            group,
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
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &crate::support::deployed(stores.application.pool(), &hex::encode(plan_hash())).await,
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
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording,
    )
    .await
    .unwrap();
}
