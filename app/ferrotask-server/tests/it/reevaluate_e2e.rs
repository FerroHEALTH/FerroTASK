// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The re-evaluation of a deployed A2b module against the reference CDR
//! (`docs/architecture.md` sections 10.1 and 11.3): a mark for the seed's
//! EHR is taken, the module is evaluated under the service identity, the
//! act it could not make is recorded with the result as its refusal code,
//! the result is kept as the subject's decision record, and the mark is
//! done. Each case says it skipped and returns at once without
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
use ferrotask_store::{decision, history, reevaluation, subject};
use ferrotask_testkit::containers::cdr;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{ORIGIN, memory};
use crate::deploy_e2e::run;
use crate::hooks_e2e::{Bed, prepared, uploaded};
use crate::hooks_module::{PRIORITY_MODULE_ID, PRIORITY_OUTPUT, Signed, a2b, signed};
use crate::priority_e2e::{kek, lookup, switch};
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
            "INSERT INTO automation_grant (artefact_hash, actions, approver, reason, risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
             VALUES (decode('{}', 'hex'), ARRAY['worklist_priority'], 'clinician-b', 'ok', 'risk-1', 'law', 'substantial_public_interest', 'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{}', 'hex')])",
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
async fn a_marked_a2b_module_is_evaluated_again_and_its_refused_act_recorded() {
    const CASE: &str = "a_marked_a2b_module_is_evaluated_again_and_its_refused_act_recorded";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, async move {
        let cdr = cdr().await.unwrap();
        let seed = seeded(&cdr, 1, 2).await;
        let (stores, module, artefact) = deployed(&adapter(&cdr)).await;
        let key = subject::key_for(
            stores.application.pool(),
            seed.ehrs[0].ehr_id.as_str(),
            &lookup(),
            &kek(),
        )
        .await
        .unwrap();
        let mut tx = stores.application.pool().begin().await.unwrap();
        reevaluation::mark(&mut tx, key.key_id(), &artefact)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (log, records) = memory();
        let reevaluator = reevaluator(&stores, adapter(&cdr), module.keyring, log).await;
        let now = "2026-12-11T10:00:00+00:00[UTC]".parse().unwrap();
        assert_eq!(
            Drained {
                evaluated: 1,
                applied: 0,
                proposed: 1,
                left: 0
            },
            reevaluator.drain(&now).await.unwrap()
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
        assert_kept(&stores, &key).await;
    })
    .await;
}

/// Asserts the one decision record kept under `key` names [`CLIENT`] and
/// records the refusal of the A2b output, with no act in its chain.
async fn assert_kept(stores: &Stores, key: &SubjectKey) {
    let uids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT instance_id FROM history WHERE event_kind = $1 AND key_id = $2",
    )
    .bind(history::DECISION_RECORD)
    .bind(key.key_id())
    .fetch_all(stores.application.pool())
    .await
    .unwrap();
    assert_eq!(1, uids.len(), "one decision record kept");
    let kept: Value = serde_json::from_slice(
        &decision::read(stores.application.pool(), key, uids[0])
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(CLIENT, kept["requested_by"], "{kept}");
    let refusals: Vec<_> = kept["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["subject"] == PRIORITY_OUTPUT)
        .map(|message| message["code"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(vec!["A-VALUE".to_owned()], refusals, "{kept}");
    let chain = history::rows(stores.application.pool(), uids[0])
        .await
        .unwrap();
    assert!(
        chain
            .iter()
            .all(|row| row.event_kind != decision::UNATTENDED_ACT),
        "a refused act appends no act record"
    );
}
