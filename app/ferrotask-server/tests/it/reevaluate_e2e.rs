// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The re-evaluation of a deployed A2b module against the reference CDR
//! (`docs/architecture.md` sections 10.1 and 11.3): a new task execution
//! marks the seed's EHR, the module is evaluated under the service
//! identity, its `worklist_priority` output (`urgent`, the EHR holding
//! notes) is applied to the open tasks, the result is kept as the
//! subject's decision record with the act's `UNATTENDED_ACT_RECORD` in its
//! chain, and the mark is done. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the deployment settings and the kept result are JSON"
)]

use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::trust::Keyring;
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_server::priority::Priorities;
use ferrotask_server::reevaluate::{Drained, Parts, Reevaluator};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::{decision, history, subject};
use ferrotask_testkit::containers::cdr;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{ORIGIN, memory};
use crate::deploy_e2e::run;
use crate::hooks_e2e::{Bed, prepared, uploaded};
use crate::hooks_module::{PRIORITY_MODULE_ID, PRIORITY_OUTPUT, Signed, a2b, signed};
use crate::priority_e2e::{executing, kek, lookup, switch};
use crate::reference_cdr_e2e::{adapter, seeded};
use crate::settings_e2e::{Stores, admitted, deviates_on_ehrbase};

const CLIENT: &str = "ferrotask-service";

/// Deploys the A2b variant on `port` with its grant, the module's and the
/// deployment's ceilings at `unattended_derived` and the switch on, and
/// returns the stores, the module and its content hash.
async fn deployed(port: &ItsRestCdr) -> (Stores, Signed, [u8; 32]) {
    let (stores, served) = prepared(port).await;
    let module = signed(&served, a2b);
    let (artefact, template) = uploaded(
        &stores,
        (&module.text, PRIORITY_MODULE_ID),
        &module.keyring,
        &served,
    )
    .await;
    run(
        &stores.owner,
        format!(
            "INSERT INTO automation_grant (artefact_hash, state, actions, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES (decode('{}', 'hex'), 'enabled', ARRAY['worklist_priority'], 'clinician-b', 'ok', 'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{}', 'hex')])",
            hex::encode(artefact),
            hex::encode(template)
        ),
    )
    .await;
    let settings = serde_json::value::RawValue::from_string(
        json!({"data_category": "notes", "automation_ceiling": "unattended_derived"}).to_string(),
    )
    .unwrap();
    Bed::deploy(
        &stores,
        port,
        (artefact, template),
        (true, settings),
        &module,
    )
    .await;
    switch(&stores, true).await;
    (stores, module, artefact)
}

/// The re-evaluation over `stores` under [`CLIENT`], reading `port`, its
/// CDR calls recorded in `log`.
async fn reevaluator(
    stores: &Stores,
    port: ItsRestCdr,
    keyring: Keyring,
    log: AccessLog,
) -> Reevaluator {
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let recorder = Recorder::new(log, ferrotask_server::audit::system(CLIENT), || {
        Some(url::Url::parse(ORIGIN).unwrap())
    });
    let kek = Arc::new(kek());
    Reevaluator::new(Parts {
        store: stores.application.clone(),
        settings: cache,
        catalog: Arc::new(StoreCatalog::new(stores.application.clone(), keyring)),
        cdr: recorder.wrap(port),
        client_id: CLIENT.to_owned(),
        kek: Arc::clone(&kek),
        priorities: Priorities::new(
            stores.application.clone(),
            kek,
            CLIENT,
            CdrDeclaration::new(Declaration::Declared),
        ),
        tzdb_version: "2026f".to_owned(),
    })
}

#[tokio::test]
async fn a_new_task_of_a_marked_subject_gets_the_a2b_priority_with_its_act_record() {
    const CASE: &str = "a_new_task_of_a_marked_subject_gets_the_a2b_priority_with_its_act_record";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, async move {
        let cdr = cdr().await.unwrap();
        let seed = seeded(&cdr, 1, 2).await;
        let (stores, module, _) = Box::pin(deployed(&adapter(&cdr))).await;
        let ehr = seed.ehrs[0].ehr_id.as_str();
        let key = subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
            .await
            .unwrap();
        Box::pin(executing(&stores, ehr, &key)).await;
        let (log, records) = memory();
        let reevaluator = reevaluator(&stores, adapter(&cdr), module.keyring, log).await;
        let now = "2026-12-11T10:00:00+00:00[UTC]".parse().unwrap();
        assert_eq!(
            Drained {
                evaluated: 1,
                applied: 1,
                proposed: 0,
                left: 0
            },
            reevaluator.drain(&now).await.unwrap(),
            "the task's mark evaluates the module once and applies its priority"
        );
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM reevaluation")
            .fetch_one(stores.application.pool())
            .await
            .unwrap();
        assert_eq!(0, left, "the mark is done");
        assert!(
            !records.records().is_empty(),
            "every CDR read is recorded under the service identity"
        );
        let set: Vec<(Option<String>, String)> = sqlx::query_as(
            "SELECT priority, decision_record FROM worklist_priority ORDER BY priority_id",
        )
        .fetch_all(stores.application.pool())
        .await
        .unwrap();
        assert_eq!(2, set.len(), "both open tasks: {set:?}");
        assert!(
            set.iter()
                .all(|(code, _)| code.as_deref() == Some("urgent"))
        );
        assert_act(&stores, &key, &set[0].1).await;
    })
    .await;
}

/// Asserts the decision record `uid` kept under `key` names [`CLIENT`],
/// records no refusal of the A2b output and carries one act record of it
/// setting `urgent`.
async fn assert_act(stores: &Stores, key: &SubjectKey, uid: &str) {
    let uid = Uuid::parse_str(uid).unwrap();
    let kept: Value = serde_json::from_slice(
        &decision::read(stores.application.pool(), key, uid)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(CLIENT, kept["requested_by"], "{kept}");
    assert!(
        kept["messages"]
            .as_array()
            .is_none_or(|messages| messages.iter().all(|m| m["subject"] != PRIORITY_OUTPUT)),
        "{kept}"
    );
    let acts: Vec<Value> = history::rows(stores.application.pool(), uid)
        .await
        .unwrap()
        .iter()
        .filter(|row| row.event_kind == decision::UNATTENDED_ACT)
        .map(|row| {
            let body = key
                .open(
                    history::BODY_COLUMN,
                    row.seal_algorithm.as_deref().unwrap(),
                    &row.body,
                )
                .unwrap();
            serde_json::from_slice(&body).unwrap()
        })
        .collect();
    assert_eq!(1, acts.len(), "one act record");
    let act = &acts[0];
    assert_eq!(PRIORITY_OUTPUT, act["output"], "{act}");
    assert_eq!(CLIENT, act["actor"], "{act}");
    assert_eq!("clinician-b", act["approver"], "{act}");
    assert_eq!(2, act["worklist_items"].as_array().unwrap().len(), "{act}");
    assert!(
        act["grant"]["value"]
            .as_str()
            .unwrap()
            .starts_with("ferrotask.eu::automation_grant."),
        "{act}"
    );
}
