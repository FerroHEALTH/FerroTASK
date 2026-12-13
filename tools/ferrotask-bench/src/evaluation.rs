// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision record storage benchmark (#897): what keeping every result
//! costs the store against keeping only the results the CDS 3.0.0 draft
//! master10 keeps, "Kept results and decision records".
//!
//! Each test case of the CHA2DS2-VASc example module is evaluated once
//! through the evaluation service's own steps; the run then writes one
//! workload of evaluations, cycling over the cases and over a set of
//! synthetic EHRs, each a fresh result `uid`, through the server's result
//! store. The first pass keeps every result, the second only those whose
//! request sets `record` or that emit a card or an action. Each pass
//! measures the decision record rows, their sealed bytes and the growth of
//! the history table. No specification governs the benchmark: FerroTASK's
//! own design.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::sync::Arc;

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::evaluate::retrieve::Ehr;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::service::{Deployed, Results as ResultStore, Service, emits};
use ferrotask_cds::set::{LoadedModule, ModuleSet};
use ferrotask_cds::suite::Fixtures;
use ferrotask_cds::trust::Keyring;
use ferrotask_server::evaluation::StoreResults;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::{Store, migrate};
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::containers::postgres;
use ferrotask_tp::library::Library;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::test::test_case::TestCase;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Output;
use crate::history::{login, options};

/// The example module the workload evaluates.
const MODULE: &str = include_str!("../../../docs/drafts/cds/examples/cha2ds2_vasc.module.json");

/// The templates the module's data requirements name.
const TEMPLATES: [&[u8]; 2] = [
    include_bytes!("../../../crates/ferrotask-cds/tests/fixtures/templates/problem_list.opt"),
    include_bytes!("../../../crates/ferrotask-cds/tests/fixtures/templates/stroke_risk_score.opt"),
];

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The evaluations in each pass.
    #[arg(long, default_value_t = 3_000)]
    evaluations: usize,
    /// The synthetic EHRs the evaluations cycle over.
    #[arg(long, default_value_t = 100)]
    ehrs: usize,
}

/// The benchmark could not run.
#[derive(Debug, thiserror::Error)]
pub(crate) enum EvaluationBenchError {
    /// The harness did not start PostgreSQL.
    #[error(transparent)]
    Harness(#[from] ferrotask_testkit::containers::HarnessError),
    /// The store did not migrate or connect.
    #[error("the store did not migrate or connect")]
    Store(#[from] ferrotask_store::store::StoreError),
    /// The application role's login was not made.
    #[error("the application role's login was not made")]
    Login(#[from] crate::history::BenchError),
    /// The store's options do not read.
    #[error("the store's options do not read")]
    Transport(#[from] ferrotask_store::transport::TransportError),
    /// The example module does not load or evaluate.
    #[error("the example module does not load or evaluate")]
    Module(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A result was not kept.
    #[error("a result was not kept")]
    Results(#[from] ferrotask_server::evaluation::StoreError),
    /// A measure did not read.
    #[error("a measure did not read")]
    Measure(#[from] sqlx::Error),
    /// The results do not encode.
    #[error("the results do not encode")]
    Encode(#[from] serde_json::Error),
    /// The results file was not written.
    #[error("the results file was not written")]
    Io(#[from] std::io::Error),
}

/// The run's results.
#[derive(Debug, Serialize)]
struct Results {
    benchmark: &'static str,
    module: String,
    evaluations: usize,
    ehrs: usize,
    cases: Vec<Case>,
    every_result_kept: Pass,
    kept_by_the_rule: Pass,
}

/// One test case of the workload.
#[derive(Debug, Serialize)]
struct Case {
    name: String,
    kept: bool,
}

/// The measures of one pass.
#[derive(Debug, Serialize)]
struct Pass {
    kept: usize,
    rows: i64,
    body_bytes: i64,
    history_bytes: i64,
}

/// Runs the benchmark and writes its results.
///
/// # Errors
///
/// Returns [`EvaluationBenchError`] when a step fails before its measure is
/// taken.
pub(crate) async fn run(options_in: &Options) -> Result<bool, EvaluationBenchError> {
    let module = load()?;
    let cases = evaluated(&module).await?;
    let postgres = postgres().await?;
    let owner_options = options(&postgres, &postgres.url())?;
    migrate(&owner_options).await?;
    let owner = Store::connect(&owner_options, 4).await?;
    let store = login(&postgres, &owner, "ferrotask_application", 4).await?;
    let results = StoreResults::new(
        store.pool().clone(),
        LookupKeys::new(vec![
            LookupKey::new("bench-lookup", &[0x6c; 32]).map_err(module_error)?,
        ])
        .map_err(module_error)?,
        Kek::new("bench-kek", &[0x4b; 32]).map_err(module_error)?,
    );
    let ehrs: Vec<String> = (0..options_in.ehrs.max(1))
        .map(|_| Uuid::new_v4().to_string())
        .collect();
    let every = pass(
        &results,
        owner.pool(),
        &cases,
        &ehrs,
        options_in.evaluations,
        |_| true,
    )
    .await?;
    let ruled = pass(
        &results,
        owner.pool(),
        &cases,
        &ehrs,
        options_in.evaluations,
        emits,
    )
    .await?;
    println!(
        "every result kept: {} rows, {} bytes; kept by the rule: {} rows, {} bytes",
        every.rows, every.history_bytes, ruled.rows, ruled.history_bytes
    );
    crate::write::<EvaluationBenchError>(
        &options_in.output.out,
        &Results {
            benchmark: "evaluation",
            module: module.module().id.value.clone(),
            evaluations: options_in.evaluations,
            ehrs: ehrs.len(),
            cases: cases
                .iter()
                .map(|(name, result)| Case {
                    name: name.clone(),
                    kept: emits(result),
                })
                .collect(),
            every_result_kept: every,
            kept_by_the_rule: ruled,
        },
    )?;
    Ok(true)
}

/// Writes `evaluations` results, cycling over `cases` and `ehrs`, keeping
/// each one `keeps` keeps, and measures what the pass added to the store.
async fn pass(
    results: &StoreResults,
    owner: &PgPool,
    cases: &[(String, EvaluationResult)],
    ehrs: &[String],
    evaluations: usize,
    keeps: impl Fn(&EvaluationResult) -> bool,
) -> Result<Pass, EvaluationBenchError> {
    let before = measure(owner).await?;
    let mut kept = 0_usize;
    for (n, ((_, case), ehr)) in cases.iter().cycle().zip(ehrs.iter().cycle()).enumerate() {
        if n >= evaluations {
            break;
        }
        let mut result = case.clone();
        result.uid = HierObjectId::new(Uuid::now_v7().to_string()).map_err(module_error)?;
        result.subject = HierObjectId::new(ehr.clone()).map_err(module_error)?;
        if keeps(&result) {
            results.put(&result, "default").await?;
            kept = kept.saturating_add(1);
        }
    }
    let after = measure(owner).await?;
    Ok(Pass {
        kept,
        rows: after.0.saturating_sub(before.0),
        body_bytes: after.1.saturating_sub(before.1),
        history_bytes: after.2.saturating_sub(before.2),
    })
}

/// The decision record rows, their body bytes and the history table's
/// total size.
async fn measure(owner: &PgPool) -> Result<(i64, i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT count(*), coalesce(sum(octet_length(body)), 0)::bigint, \
         pg_total_relation_size('history') FROM history WHERE event_kind = 'decision_record'",
    )
    .fetch_one(owner)
    .await
}

/// Loads the example module.
fn load() -> Result<Arc<LoadedModule>, EvaluationBenchError> {
    let artefacts =
        Artefacts::new(TEMPLATES.iter().map(|template| template.to_vec())).map_err(module_error)?;
    let context = LoadContext {
        keyring: &Keyring::default(),
        artefacts: &artefacts,
        definitions: &Library::default(),
    };
    ModuleSet::default()
        .load(MODULE, &context)
        .map_err(module_error)
}

/// Evaluates each test case of `module` once through the service's steps.
async fn evaluated(
    module: &Arc<LoadedModule>,
) -> Result<Vec<(String, EvaluationResult)>, EvaluationBenchError> {
    let mut service = Service::new(NoResults, "ferrotask-bench", "2026a");
    service.serve(
        Arc::clone(module),
        Deployed {
            parameters: BTreeMap::new(),
            data_category: "default".to_owned(),
        },
    );
    let mut evaluated = Vec::new();
    for case in module.module().test_cases.iter().flatten() {
        let prepared = service
            .prepare::<_, std::convert::Infallible>(request(module, case)?, &FixtureCdr::default())
            .await
            .map_err(module_error)?;
        let mut ehr = Ehr::default();
        for composition in case.compositions.iter().flatten() {
            let version = composition
                .uid
                .as_ref()
                .map(|uid| ObjectVersionId::new(uid.value().to_owned()))
                .transpose()
                .map_err(module_error)?
                .ok_or_else(|| module_error("a case composition has no version id"))?;
            ehr.add(&version, composition).map_err(module_error)?;
        }
        let result = prepared.evaluate(&ehr, &Fixtures::of(case)).await.result;
        evaluated.push((case.name.clone(), result));
    }
    Ok(evaluated)
}

/// The request of `case`, as a chart open asks it: no `record`.
fn request(
    module: &LoadedModule,
    case: &TestCase,
) -> Result<EvaluationRequest, EvaluationBenchError> {
    Ok(EvaluationRequest {
        module: Some(module.module().id.clone()),
        subject: HierObjectId::new(Uuid::new_v4().to_string()).map_err(module_error)?,
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: case.parameters.clone(),
        clinical_use: case.clinical_use,
        requested_by: "ferrotask-bench".to_owned(),
        requested_time: case.instant.clone(),
        request_id: None,
        record: None,
        context: None,
    })
}

/// A result store the case evaluations never write to.
#[derive(Debug)]
struct NoResults;

impl ResultStore for NoResults {
    type Error = std::convert::Infallible;

    fn put(
        &self,
        _result: &EvaluationResult,
        _data_category: &str,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        ready(Ok(()))
    }

    fn get(
        &self,
        _uid: Uuid,
    ) -> impl Future<Output = Result<Option<EvaluationResult>, Self::Error>> + Send {
        ready(Ok(None))
    }
}

/// Wraps a setup failure.
fn module_error(
    error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> EvaluationBenchError {
    EvaluationBenchError::Module(error.into())
}
