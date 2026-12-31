// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definition benchmark (#428): what a PROC 2.0.0 work plan's structure
//! costs at load and at materialisation, with generated synthetic
//! definitions only.
//!
//! Each shape is a chain of `depth` levels, each level holding `fan_out`
//! performable tasks and the link to the next level, written two ways. In
//! the referenced form every level is a task plan of the work plan's flat
//! `plans` list, and a `SUB_PLAN_TASK` names the next by `target_plan` (the
//! draft's principle 2, which replaced `LINKED_PLAN` nesting by value). In
//! the nested form every level is a `TASK_GROUP` inside the one above.
//! Each form is loaded through `ferrotask-tp`'s `Library::load`, timed, and
//! its executions are created and activated through the store's executor
//! (`executor::create`, `executor::activate`), with their rows and bytes
//! read back. A reference scenario then creates and activates 50,000
//! executions of one definition, the 2,000-bed load of `docs/architecture.md`
//! section 16. No specification governs the benchmark: FerroTASK's own
//! design.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_engine::phase::Create;
use ferrotask_store::deployment::{Deployed, DeploymentId};
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SealError, SubjectKey, random_id};
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::subject::{self, SubjectError};
use ferrotask_store::transition::Recording;
use ferrotask_testkit::containers::postgres;
use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::template::Templates;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde::Serialize;
use uuid::Uuid;

use crate::Output;
use crate::history::{BenchError, login, options};

/// The definition benchmark's settings.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The link depths of the generated shapes.
    #[arg(long, value_delimiter = ',', default_value = "1,8,16,64")]
    depths: Vec<usize>,
    /// The tasks each level holds besides its link.
    #[arg(long, value_delimiter = ',', default_value = "1,8")]
    fan_outs: Vec<usize>,
    /// The loads timed for each shape and form.
    #[arg(long, default_value_t = 50)]
    loads: usize,
    /// The executions created and activated for each shape and form.
    #[arg(long, default_value_t = 200)]
    executions: usize,
    /// The executions of the reference scenario.
    #[arg(long, default_value_t = 50_000)]
    reference_executions: usize,
    /// The link depth of the reference definition, in the referenced form.
    #[arg(long, default_value_t = 8)]
    reference_depth: usize,
    /// The fan-out of the reference definition.
    #[arg(long, default_value_t = 4)]
    reference_fan_out: usize,
    /// The executions created and activated side by side.
    #[arg(long, default_value_t = 16)]
    workers: usize,
}

/// A run that failed before it measured.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DefinitionBenchError {
    /// A container, a store or a setup statement failed.
    #[error(transparent)]
    Bench(#[from] BenchError),
    /// A statement failed.
    #[error("a statement failed")]
    Sql(#[from] sqlx::Error),
    /// The reference definition did not load.
    #[error("the reference definition did not load: {0}")]
    Reference(String),
    /// The executor refused or failed a step.
    #[error("the executor refused or failed a step")]
    Executor(#[from] ExecutorError),
    /// No subject key could be drawn from the operating system's random
    /// source.
    #[error("no subject key could be drawn")]
    Seal(#[from] SealError),
    /// The subject key of an execution could not be made.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// A worker task failed.
    #[error("a worker task failed")]
    Join(#[from] tokio::task::JoinError),
    /// A count is out of range.
    #[error("a count is out of range")]
    Range(#[from] std::num::TryFromIntError),
    /// The results did not encode.
    #[error("the results did not encode")]
    Encode(#[from] serde_json::Error),
    /// The results file was not written.
    #[error("the results file was not written")]
    Io(#[from] std::io::Error),
    /// A count of zero.
    #[error("every depth, fan-out and count must be at least 1")]
    Options,
}

/// How the levels of a shape are linked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Form {
    /// Flat task plans linked by `SUB_PLAN_TASK.target_plan`.
    Referenced,
    /// Task groups nested inside each other.
    Nested,
}

/// What one shape in one form measured.
#[derive(Debug, Serialize)]
struct Measured {
    depth: usize,
    fan_out: usize,
    form: Form,
    definition_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_p50_micros: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    executions: Option<Executions>,
}

/// The executions of one definition.
#[derive(Debug, Serialize)]
struct Executions {
    count: usize,
    create_p50_millis: f64,
    activate_p50_millis: f64,
    activate_p99_millis: f64,
    rows_per_execution: f64,
    bytes_per_execution: f64,
}

/// A measure of the issue that waits on another.
#[derive(Debug, Serialize)]
struct Pending {
    measure: &'static str,
    issue: u32,
}

/// The results file.
#[derive(Debug, Serialize)]
struct Results {
    benchmark: &'static str,
    shapes: Vec<Measured>,
    reference: Measured,
    pending: Vec<Pending>,
}

fn name(id: &str) -> String {
    format!(r#""name":{{"_type":"DV_TEXT","value":"{id}"}}"#)
}

fn task(id: &str) -> String {
    format!(
        r#"{{"_type":"PERFORMABLE_TASK","id":"{id}","archetype_node_id":"id9",{},"required":true}}"#,
        name(id)
    )
}

fn sub_plan(id: &str, target: &str) -> String {
    format!(
        r#"{{"_type":"SUB_PLAN_TASK","id":"{id}","archetype_node_id":"id10",{},"required":true,"target_plan":"{target}"}}"#,
        name(id)
    )
}

fn group(id: &str, members: &[String]) -> String {
    format!(
        r#"{{"_type":"TASK_GROUP","id":"{id}","archetype_node_id":"id8",{},"required":true,"ordering":"sequential","join":"all","members":[{}]}}"#,
        name(id),
        members.join(",")
    )
}

fn plan(id: &str, body: &str) -> String {
    format!(
        r#"{{"_type":"TASK_PLAN","id":"{id}","archetype_node_id":"id2",{},"body":{body}}}"#,
        name(id)
    )
}

/// The generated work plan of `depth` levels of `fan_out` tasks in `form`.
fn definition(depth: usize, fan_out: usize, form: Form) -> String {
    let tasks = |level: usize| -> Vec<String> {
        (0..fan_out)
            .map(|n| task(&format!("t{level}_{n}")))
            .collect()
    };
    let plans = match form {
        Form::Referenced => (0..depth)
            .map(|level| {
                let mut members = tasks(level);
                if level + 1 < depth {
                    members.push(sub_plan(&format!("s{level}"), &format!("p{}", level + 1)));
                }
                plan(&format!("p{level}"), &group(&format!("g{level}"), &members))
            })
            .collect::<Vec<_>>(),
        Form::Nested => {
            let last = depth.saturating_sub(1);
            let mut body = group(&format!("g{last}"), &tasks(last));
            for level in (0..last).rev() {
                let mut members = tasks(level);
                members.push(body);
                body = group(&format!("g{level}"), &members);
            }
            vec![plan("p0", &body)]
        }
    };
    let form_name = match form {
        Form::Referenced => "referenced",
        Form::Nested => "nested",
    };
    format!(
        r#"{{"_type":"WORK_PLAN","definition_id":{{"_type":"DEFINITION_ID","value":"org.example.bench::openEHR-PROC-WORK_PLAN.{form_name}_d{depth}_f{fan_out}.v1.0.0"}},{},"archetype_node_id":"id1","original_language":{{"_type":"Terminology_code","terminology_id":"ISO_639-1","code_string":"en"}},"subject_kind":"individual","plans":[{}]}}"#,
        name("bench"),
        plans.join(",")
    )
}

/// Loads `json` into a fresh library `samples` times and returns the load
/// p50 with the work plan, or the refusal of the first load.
fn load(json: &str, samples: usize) -> Result<(u128, WorkPlan), String> {
    let modules = ModuleSet::default();
    let templates = Templates::default();
    let trust = Keyring::default();
    let mut times = Vec::with_capacity(samples);
    let mut plan = None;
    for _ in 0..samples {
        let mut library = Library::default();
        let started = Instant::now();
        let loaded = library
            .load(
                json.as_bytes(),
                &modules,
                &ProcExpressions,
                &templates,
                &trust,
            )
            .map_err(|error| refusal(&error))?;
        times.push(started.elapsed());
        if plan.is_none()
            && let ProcDefinition::WorkPlan(work_plan) = loaded.definition()
        {
            plan = Some(work_plan.clone());
        }
    }
    times.sort_unstable();
    let p50 = times
        .get(times.len().saturating_sub(1).div_euclid(2))
        .map_or(0, Duration::as_micros);
    plan.map(|plan| (p50, *plan))
        .ok_or_else(|| "the definition is no work plan".to_owned())
}

/// A load failure as the results name it, with every refused rule.
fn refusal(error: &LoadError) -> String {
    match error {
        LoadError::Refused(refusals) => refusals
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; "),
        other => {
            let mut text = other.to_string();
            let mut source = std::error::Error::source(other);
            while let Some(cause) = source {
                text.push_str(": ");
                text.push_str(&cause.to_string());
                source = cause.source();
            }
            text
        }
    }
}

/// The instant every operation of the run takes effect at.
fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

fn caller() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartyIdentified(
            PartyIdentifiedData {
                external_ref: None,
                name: Some("bench".to_owned()),
                identifiers: None,
            }
            .into(),
        ),
    }
}

/// Creates and activates one execution of `plan`; returns the two
/// durations.
async fn execute(
    store: &Store,
    plan: &WorkPlan,
    hash: &str,
) -> Result<(Duration, Duration, Uuid), DefinitionBenchError> {
    let ehr = random_id()?;
    let key = subject::key_for(
        store.pool(),
        &ehr.to_string(),
        &LookupKeys::new(vec![LookupKey::new("bench-lookup", &[0x6c; 32])?])?,
        &Kek::new("bench-kek", &[0x4b; 32])?,
    )
    .await?;
    let id = random_id()?;
    let (created, activated) =
        create_and_activate(store, (plan, hash), (id, ehr.into()), &key).await?;
    Ok((created, activated, id))
}

/// Creates and activates the execution `id` of `plan`, whose content hash
/// is `hash`, for the EHR `ehr`, sealed under `key`; returns how long each
/// step took.
///
/// # Errors
///
/// Returns the [`DefinitionBenchError`] of a step the store refuses or
/// an id the random source cannot give.
pub(crate) async fn create_and_activate(
    store: &Store,
    (plan, hash): (&WorkPlan, &str),
    (id, ehr): (Uuid, HierObjectId),
    key: &SubjectKey,
) -> Result<(Duration, Duration), DefinitionBenchError> {
    let recording = Recording {
        subject: Some(key),
        service: None,
        keyring: None,
    };
    let deployment = deployed(store, hash).await?;
    let (caller, at) = (caller(), at());
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let started = Instant::now();
    executor::create(
        store.pool(),
        &Create {
            definition: plan,
            content_hash: hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &subject,
            ehr_id: Some(ehr),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &[],
            uid: id.into(),
            history_head: random_id()?.into(),
            act: act(),
        },
        &deployment,
        recording,
    )
    .await?;
    let created = started.elapsed();
    let started = Instant::now();
    // No focus or parallel repeat of a measured or seeded definition asks the CDR.
    let cdr = ferrotask_testkit::cdr::FixtureCdr::default();
    executor::activate(store.pool(), &cdr, id, None, plan, act(), recording).await?;
    Ok((created, started.elapsed()))
}

/// A work plan `definition_id` titled `title`: one sequential plan whose
/// one member is `task`, a plan item's JSON.
///
/// # Errors
///
/// Returns the [`serde_json::Error`] of a `task` that is no plan item.
pub(crate) fn one_task_plan(
    definition_id: &str,
    title: &str,
    task: &str,
) -> Result<WorkPlan, serde_json::Error> {
    serde_json::from_str(&format!(
        r#"{{"_type": "WORK_PLAN",
        "definition_id": {{"_type": "DEFINITION_ID", "value": "{definition_id}"}},
        "name": {{"_type": "DV_TEXT", "value": "{title}"}},
        "archetype_node_id": "id1",
        "original_language": {{"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"}},
        "subject_kind": "individual",
        "plans": [{{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {{"_type": "DV_TEXT", "value": "plan"}},
            "body": {{
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {{"_type": "DV_TEXT", "value": "body"}}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": [{task}]
            }}
        }}]}}"#
    ))
}

/// Registers the definition `json` as an approved artefact, as the
/// approval workflow leaves it, and returns its content hash in
/// hexadecimal.
pub(crate) async fn artefact(owner: &Store, json: &str) -> Result<String, DefinitionBenchError> {
    let hash: Vec<u8> = sqlx::query_scalar(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256(convert_to($1, 'UTF8')), 'tp', 'bench', '1.0.0', convert_to($1, 'UTF8'), ARRAY['bench'], 'bench', decode(repeat('ee', 32), 'hex')) \
         ON CONFLICT (content_hash) DO UPDATE SET declared_id = excluded.declared_id RETURNING content_hash",
    )
    .bind(json)
    .fetch_one(owner.pool())
    .await?;
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         SELECT $1, 'approved', 'approver', 'clinical-approver', 'bench', 'bench', '{}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[] \
         WHERE NOT EXISTS (SELECT FROM approval WHERE artefact_hash = $1)",
    )
    .bind(&hash)
    .execute(owner.pool())
    .await?;
    sqlx::query(DEPLOY)
        .bind(&hash)
        .execute(owner.pool())
        .await?;
    Ok(hex::encode(hash))
}

/// Deploys the artefact `$1` once, as the deployment workflow leaves it
/// (the governance profile, "Deployments").
pub(crate) const DEPLOY: &str = "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
     SELECT gen_random_uuid(), 1, $1, '{\"_type\": \"DEPLOYMENT\", \"definition\": \"bench\", \"data_category\": {\"terminology_id\": \"local\", \"code_string\": \"default\"}}'::jsonb, 'bench', decode(repeat('dd', 32), 'hex') \
     WHERE NOT EXISTS (SELECT FROM deployment WHERE artefact_hash = $1)";

/// The deployment of the artefact whose content hash is the hexadecimal
/// `hash`, as [`artefact`] made it.
///
/// # Errors
///
/// Returns the [`sqlx::Error`] of the read, or of a hash with no deployment.
pub(crate) async fn deployed(store: &Store, hash: &str) -> Result<Deployed, sqlx::Error> {
    let id: String = sqlx::query_scalar(
        "SELECT deployment_id::text FROM deployment WHERE artefact_hash = decode($1, 'hex') \
         ORDER BY deployment_id LIMIT 1",
    )
    .bind(hash)
    .fetch_one(store.pool())
    .await?;
    Ok(Deployed {
        deployment: DeploymentId::new(id),
        version: 1,
    })
}

/// Creates and activates `count` executions of `plan` on `workers` tasks.
async fn executions(
    store: &Store,
    owner: &Store,
    plan: Arc<WorkPlan>,
    hash: Arc<str>,
    count: usize,
    workers: usize,
) -> Result<Executions, DefinitionBenchError> {
    let mut set = tokio::task::JoinSet::new();
    let per = count.div_ceil(workers.max(1));
    for worker in 0..workers.max(1) {
        let take = per.min(count.saturating_sub(worker * per));
        let (store, plan, hash) = (store.clone(), Arc::clone(&plan), Arc::clone(&hash));
        set.spawn(async move {
            let mut done = Vec::with_capacity(take);
            for _ in 0..take {
                done.push(execute(&store, &plan, &hash).await?);
            }
            Ok::<_, DefinitionBenchError>(done)
        });
    }
    let mut creates = Vec::with_capacity(count);
    let mut activates = Vec::with_capacity(count);
    let mut ids = Vec::with_capacity(count);
    while let Some(joined) = set.join_next().await {
        for (created, activated, id) in joined?? {
            creates.push(created);
            activates.push(activated);
            ids.push(id);
        }
    }
    let millis = |samples: &mut Vec<Duration>, percent: usize| -> f64 {
        samples.sort_unstable();
        let rank = (samples.len() * percent).div_ceil(100).max(1);
        samples
            .get(rank - 1)
            .map_or(0.0, |d| (d.as_secs_f64() * 100_000.0).round() / 100.0)
    };
    let (rows, bytes) = footprint(owner, &ids).await?;
    let executed = f64::from(u32::try_from(ids.len())?);
    Ok(Executions {
        count: ids.len(),
        create_p50_millis: millis(&mut creates, 50),
        activate_p50_millis: millis(&mut activates, 50),
        activate_p99_millis: millis(&mut activates, 99),
        rows_per_execution: (rows / executed * 100.0).round() / 100.0,
        bytes_per_execution: (bytes / executed).round(),
    })
}

/// The rows and bytes the executions `ids` hold in every table keyed by
/// `execution_id`, and in the history keyed by `instance_id`.
async fn footprint(owner: &Store, ids: &[Uuid]) -> Result<(f64, f64), DefinitionBenchError> {
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT c.table_name::text, c.column_name::text FROM information_schema.columns c \
         JOIN information_schema.tables t USING (table_schema, table_name) \
         WHERE c.table_schema = current_schema() AND t.table_type = 'BASE TABLE' \
           AND (c.column_name = 'execution_id' OR (c.table_name = 'history' AND c.column_name = 'instance_id')) \
         ORDER BY 1",
    )
    .fetch_all(owner.pool())
    .await?;
    let (mut rows, mut bytes) = (0.0, 0.0);
    for (table, column) in tables {
        let (count, size): (f64, f64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*)::float8, coalesce(sum(pg_column_size(t.*)), 0)::float8 \
             FROM \"{table}\" t WHERE \"{column}\" = ANY($1)"
        )))
        .bind(ids)
        .fetch_one(owner.pool())
        .await?;
        rows += count;
        bytes += size;
    }
    Ok((rows, bytes))
}

/// Loads, creates and activates one shape in one form.
async fn measure(
    stores: (&Store, &Store),
    shape: (usize, usize, Form),
    loads: usize,
    count: usize,
    workers: usize,
) -> Result<Measured, DefinitionBenchError> {
    let (store, owner) = stores;
    let (depth, fan_out, form) = shape;
    let json = definition(depth, fan_out, form);
    let mut measured = Measured {
        depth,
        fan_out,
        form,
        definition_bytes: json.len(),
        refused: None,
        load_p50_micros: None,
        executions: None,
    };
    match load(&json, loads) {
        Err(refused) => {
            println!("{form:?} depth {depth} fan-out {fan_out}: refused: {refused}");
            measured.refused = Some(refused);
        }
        Ok((p50, plan)) => {
            measured.load_p50_micros = Some(p50);
            let hash = artefact(owner, &json).await?;
            let executions = executions(
                store,
                owner,
                Arc::new(plan),
                Arc::from(hash),
                count,
                workers,
            )
            .await?;
            println!(
                "{form:?} depth {depth} fan-out {fan_out}: {} bytes, load p50 {p50} us, activate p99 {} ms, {} rows and {} bytes per execution",
                json.len(),
                executions.activate_p99_millis,
                executions.rows_per_execution,
                executions.bytes_per_execution
            );
            measured.executions = Some(executions);
        }
    }
    Ok(measured)
}

/// Runs the benchmark and writes its results.
///
/// # Errors
///
/// Returns [`DefinitionBenchError`] when a container, a statement or a
/// measure fails.
pub(crate) async fn run(options_in: &Options) -> Result<bool, DefinitionBenchError> {
    if options_in.depths.contains(&0)
        || options_in.fan_outs.contains(&0)
        || options_in.loads == 0
        || options_in.executions == 0
        || options_in.reference_executions == 0
        || options_in.reference_depth == 0
        || options_in.reference_fan_out == 0
    {
        return Err(DefinitionBenchError::Options);
    }
    let postgres = postgres().await.map_err(BenchError::from)?;
    let owner_options = options(&postgres, &postgres.url()).map_err(BenchError::from)?;
    migrate(&owner_options).await.map_err(BenchError::from)?;
    let owner = Store::connect(&owner_options, 2)
        .await
        .map_err(BenchError::from)?;
    let connections = u32::try_from(options_in.workers + 2)?;
    let store = login(&postgres, &owner, "ferrotask_application", connections).await?;
    let mut shapes = Vec::new();
    for &depth in &options_in.depths {
        for &fan_out in &options_in.fan_outs {
            for form in [Form::Referenced, Form::Nested] {
                shapes.push(
                    measure(
                        (&store, &owner),
                        (depth, fan_out, form),
                        options_in.loads,
                        options_in.executions,
                        options_in.workers,
                    )
                    .await?,
                );
            }
        }
    }
    let reference = measure(
        (&store, &owner),
        (
            options_in.reference_depth,
            options_in.reference_fan_out,
            Form::Referenced,
        ),
        options_in.loads,
        options_in.reference_executions,
        options_in.workers,
    )
    .await?;
    if let Some(refused) = &reference.refused {
        return Err(DefinitionBenchError::Reference(refused.clone()));
    }
    let results = Results {
        benchmark: "definition",
        shapes,
        reference,
        pending: vec![Pending {
            measure: "release_comparison",
            issue: 428,
        }],
    };
    crate::write::<DefinitionBenchError>(&options_in.output.out, &results)?;
    Ok(true)
}
