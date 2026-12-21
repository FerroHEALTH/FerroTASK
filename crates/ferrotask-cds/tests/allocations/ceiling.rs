// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One evaluation of every test case of an example module, its result's
//! RFC 8785 bytes taken as the service keeps it, counted over rounds.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::service::{Deployed, Results, Service};
use ferrotask_cds::set::{LoadedModule, ModuleSet};
use ferrotask_cds::suite::evaluate_case;
use ferrotask_cds::trust::{Keyring, TrustedKey};
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_tp::canonical::jcs_data;
use ferrotask_tp::library::Library;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use uuid::Uuid;

// NOTE: FerroTASK #1379: CI runs this binary with `-p ferrotask-server -p ferrotask-cds`, the shipped
// server's feature set; a workspace run unifies the console's serde_json `preserve_order`.

/// The rounds of every test case the count is averaged over.
const ROUNDS: u64 = 20;

/// The most allocations one CHA2DS2-VASc evaluation may make (1,438
/// measured on #889, with a margin for the allocator's growth steps).
const CHA2DS2_VASC: u64 = 1_500;

/// The most allocations one sepsis screen evaluation may make (608
/// measured on #889, with the same margin).
const SEPSIS_SCREEN: u64 = 640;

/// A result store that keeps nothing.
#[derive(Debug)]
struct Nothing;

impl Results for Nothing {
    type Error = std::convert::Infallible;

    fn put(
        &self,
        _result: &EvaluationResult,
        _data_category: &str,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        std::future::ready(Ok(()))
    }

    fn get(
        &self,
        _uid: Uuid,
    ) -> impl Future<Output = Result<Option<EvaluationResult>, Self::Error>> + Send {
        std::future::ready(Ok(None))
    }
}

fn load(text: &str, served: Vec<Vec<u8>>, keyring: &Keyring) -> Arc<LoadedModule> {
    let artefacts = Artefacts::new(served).unwrap();
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &Library::default(),
    };
    ModuleSet::default().load(text, &context).unwrap()
}

/// The allocations one evaluation of `module` makes, averaged over
/// [`ROUNDS`] of its test cases after one warm round.
async fn allocations(module: &Arc<LoadedModule>) -> u64 {
    let mut service = Service::new(Nothing, "ferrotask test", "2026a");
    service.serve(
        Arc::clone(module),
        Deployed {
            parameters: BTreeMap::new(),
            data_category: "default".to_owned(),
        },
    );
    let cases: Vec<_> = module.module().test_cases.iter().flatten().collect();
    let cdr = FixtureCdr::default();
    let once = || async {
        for case in &cases {
            let result = evaluate_case(&service, module, case, &cdr).await.unwrap();
            jcs_data(&serde_json::to_value(&result).unwrap()).unwrap();
        }
    };
    once().await;
    let _profiler = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get().total_blocks;
    for _ in 0..ROUNDS {
        once().await;
    }
    let made = dhat::HeapStats::get().total_blocks - before;
    made.div_ceil(ROUNDS * u64::try_from(cases.len()).unwrap())
}

#[tokio::test]
async fn an_evaluation_of_each_example_module_stays_under_its_allocation_ceiling() {
    let template = |name: &str| {
        std::fs::read(format!(
            "{}/tests/fixtures/templates/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    };
    let examples = |name: &str| {
        format!(
            "{}/../../docs/drafts/cds/examples/{name}",
            env!("CARGO_MANIFEST_DIR")
        )
    };
    let cha2ds2 = load(
        &std::fs::read_to_string(examples("cha2ds2_vasc.module.json")).unwrap(),
        vec![
            template("problem_list.opt"),
            template("stroke_risk_score.opt"),
        ],
        &Keyring::default(),
    );
    let sepsis = load(
        &std::fs::read_to_string(examples("sepsis_screen.module.json")).unwrap(),
        vec![std::fs::read(examples("sepsis_screen.opt")).unwrap()],
        &Keyring::default().with_key(
            "org.example",
            TrustedKey::from_jwk(
                &std::fs::read_to_string(examples("sepsis_screen.public.jwk.json")).unwrap(),
            )
            .unwrap(),
        ),
    );
    let made = (allocations(&cha2ds2).await, allocations(&sepsis).await);
    eprintln!(
        "allocations per evaluation: CHA2DS2-VASc {}, sepsis screen {}",
        made.0, made.1
    );
    assert!(
        made.0 <= CHA2DS2_VASC,
        "a CHA2DS2-VASc evaluation made {} allocations, over {CHA2DS2_VASC}",
        made.0
    );
    assert!(
        made.1 <= SEPSIS_SCREEN,
        "a sepsis screen evaluation made {} allocations, over {SEPSIS_SCREEN}",
        made.1
    );
}
