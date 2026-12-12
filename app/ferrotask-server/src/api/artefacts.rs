// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `artefacts` routes: the PROC 2.0.0 draft's definition operations, the
//! CDS load of a decision module and the load report.
//!
//! They are `load_definition`, `validate_definition`, `get_definition`,
//! `list_definitions` and `set_lifecycle_state` ("Definition operations").
//! A definition is read onto the generated model and checked against the
//! definition rules with the engine's expression check, its dependencies
//! resolved against every Task Planning definition the store holds and its
//! decision calls against every stored decision module. A decision module
//! is loaded by every check of the CDS 3.0.0 draft's load refusals
//! (master13) against the OPTs its dependency manifest pins, fetched from
//! the CDR acting for the uploader, and the modules and definitions the
//! store holds (`docs/architecture.md` section 6.8). A loaded artefact is
//! stored under its content hash with its signed journal entry, together
//! with each operational template it names (section 8.1). The uploader is
//! the caller, and the authors are those the artefact's `description`
//! names (section 10.2). Loading the content already loaded under its
//! identifier answers that version, and other content under it is refused
//! (rule D8; CDS master03, "Lifecycle").

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::automation::load::classify;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library::{self, StoredArtefact, by_declared_id, lock_declared_id};
use ferrotask_store::lifecycle;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_tp::read::read;
use ferrotask_tp::refusal::Refusal;
use ferrotask_tp::rules::{self, Ports};
use ferrotask_tp::source::{DefinitionSource, ModuleSource};
use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind as PinKind;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::Serialize;
use sqlx::PgConnection;

use crate::api::approvals::{Report, content_hash, holding, refusal};
use crate::api::problem::{ApiError, Kind};
use crate::api::{BASE, Principal, Shared};
use crate::settings::rights::Role;

/// One refusal of a definition, as the API answers it: the rule, the
/// invariant when it is one, the JSON pointer and what breaks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// The rule, such as `D4`.
    pub rule: String,
    /// The invariant's name, when the refusal is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<&'static str>,
    /// The JSON pointer (RFC 6901) of the member at fault.
    pub path: String,
    /// What breaks the rule.
    pub reason: String,
}

impl From<&Refusal> for Finding {
    fn from(refusal: &Refusal) -> Self {
        Self {
            rule: refusal.rule().to_string(),
            invariant: refusal.invariant(),
            path: refusal.path.clone(),
            reason: refusal.fault.to_string(),
        }
    }
}

/// The answer of `validate_definition`: every refusal, none for a
/// definition that loads.
#[derive(Debug, Serialize)]
struct Validation {
    refusals: Vec<Finding>,
}

/// An artefact as the API describes it.
#[derive(Debug, Serialize)]
struct Described {
    content_hash: String,
    kind: ArtefactKind,
    declared_id: String,
    version_label: String,
    authors: Vec<String>,
    approval_state: &'static str,
    uploaded_at: String,
}

impl Described {
    fn of(stored: &StoredArtefact) -> Result<Self, ApiError> {
        let uploaded_at = jiff::Timestamp::from_microsecond(stored.uploaded_at_micros)
            .map_err(|error| ApiError::store(&error))?;
        Ok(Self {
            content_hash: hex::encode(stored.content_hash),
            kind: stored.kind,
            declared_id: stored.declared_id.clone(),
            version_label: stored.version_label.clone(),
            authors: stored.authors.clone(),
            approval_state: match stored.state {
                ferrotask_store::artefact::ApprovalState::Draft => "draft",
                ferrotask_store::artefact::ApprovalState::Approved => "approved",
                ferrotask_store::artefact::ApprovalState::Retired => "retired",
            },
            uploaded_at: uploaded_at.to_string(),
        })
    }
}

/// An artefact with its definition, as `get_definition` answers it.
#[derive(Serialize)]
struct Read<'a> {
    #[serde(flatten)]
    described: Described,
    definition: &'a serde_json::value::RawValue,
}

/// The Task Planning definitions the store holds, by complete
/// `DEFINITION_ID`, which a new definition's dependencies resolve against.
struct Stored(BTreeMap<String, ProcDefinition>);

impl DefinitionSource for Stored {
    fn definition(&self, id: &str) -> Option<&ProcDefinition> {
        self.0.get(id)
    }
}

/// The decision modules the store holds, by complete `MODULE_ID`, which a
/// definition's decision calls resolve against (rule D6).
struct Modules(BTreeMap<String, DecisionModule>);

impl ModuleSource for Modules {
    fn module(&self, id: &str) -> Option<&DecisionModule> {
        self.0.get(id)
    }
}

/// Reads every stored decision module, each with the OPTs it compiled
/// against.
async fn stored_modules(
    conn: &mut PgConnection,
) -> Result<(Modules, Vec<(Vec<u8>, Vec<Vec<u8>>)>), ApiError> {
    let rows = library::modules(conn)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let mut modules = BTreeMap::new();
    for (canonical, _) in &rows {
        let module: DecisionModule =
            serde_json::from_slice(canonical).map_err(|error| ApiError::store(&error))?;
        modules.entry(module.id.value.clone()).or_insert(module);
    }
    Ok((Modules(modules), rows))
}

/// The SHA-256 of `bytes`, as the store keys an artefact by it.
fn hash_of(bytes: &[u8]) -> Result<[u8; 32], ApiError> {
    hex::decode(ferrotask_engine::artefact::ContentHash::of(bytes).as_str())
        .ok()
        .and_then(|digest| <[u8; 32]>::try_from(digest).ok())
        .ok_or_else(|| ApiError::new(Kind::StoreUnavailable, "the content hash is no SHA-256"))
}

/// Reads every stored definition.
async fn stored(conn: &mut PgConnection) -> Result<Stored, ApiError> {
    let mut definitions = BTreeMap::new();
    for canonical in library::definitions(conn)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        let definition = read(&canonical).map_err(|error| ApiError::store(&error))?;
        definitions
            .entry(definition_id(&definition).to_owned())
            .or_insert(definition);
    }
    Ok(Stored(definitions))
}

/// The complete `DEFINITION_ID` of `definition`.
fn definition_id(definition: &ProcDefinition) -> &str {
    match definition {
        ProcDefinition::WorkPlan(plan) => &plan.definition_id.value,
        ProcDefinition::TaskDefinition(task) => &task.definition_id.value,
    }
}

/// Reads `body` and checks it against the definition rules, with its
/// dependencies resolved against `definitions` and its decision calls
/// against `modules`.
fn check(
    body: &[u8],
    definitions: &Stored,
    modules: &Modules,
) -> Result<ProcDefinition, Vec<Finding>> {
    let definition = read(body).map_err(|error| {
        vec![Finding {
            rule: "read".to_owned(),
            invariant: None,
            path: error.pointer().to_owned(),
            reason: error.kind().to_string(),
        }]
    })?;
    let mut refusals = rules::check(
        &definition,
        Ports {
            definitions,
            modules,
            expressions: &ProcExpressions,
        },
    );
    match rules::template::check(&definition, &ferrotask_tp::template::Templates::default()) {
        Ok(more) => refusals.extend(more),
        Err(error) => {
            return Err(vec![Finding {
                rule: "D7".to_owned(),
                invariant: None,
                path: String::new(),
                reason: error.to_string(),
            }]);
        }
    }
    if refusals.is_empty() {
        Ok(definition)
    } else {
        Err(refusals.iter().map(Finding::from).collect())
    }
}

/// The ADL 1.4 template ids `definition` names: each `TEMPLATE_ID` of an
/// `ENTRY_ACTION` or a `DATA_SET_SPEC`, and each data requirement's
/// `template_id`, in their order.
#[expect(
    clippy::disallowed_types,
    reason = "the definition's canonical JSON, the wire seam the template ids are read from"
)]
fn template_ids(definition: &ProcDefinition) -> Result<Vec<String>, ApiError> {
    fn walk(value: &serde_json::Value, found: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                let class = fields.get("_type").and_then(serde_json::Value::as_str);
                let named = match (class, fields.get("template_id")) {
                    (Some("ENTRY_ACTION" | "DATA_SET_SPEC"), Some(id)) => id
                        .get("value")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    (Some("DATA_REQUIREMENT"), Some(id)) => id.as_str().map(str::to_owned),
                    _ => None,
                };
                if let Some(id) = named
                    && !found.contains(&id)
                {
                    found.push(id);
                }
                for value in fields.values() {
                    walk(value, found);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    walk(value, found);
                }
            }
            _ => {}
        }
    }
    let value = serde_json::to_value(definition).map_err(|error| ApiError::store(&error))?;
    let mut found = Vec::new();
    walk(&value, &mut found);
    Ok(found)
}

/// The version of a `DEFINITION_ID` as its grammar spells it,
/// `major.minor.patch` with its modifier after a `-`.
fn version_label(version: &ferrotask_tp::id::Version) -> String {
    let (major, minor, patch) = version.release;
    match &version.modifier {
        Some(modifier) => format!("{major}.{minor}.{patch}-{modifier}"),
        None => format!("{major}.{minor}.{patch}"),
    }
}

/// The identities `definition`'s `description` names as its authors.
fn authors(definition: &ProcDefinition) -> Vec<String> {
    let description = match definition {
        ProcDefinition::WorkPlan(plan) => plan.description.as_deref(),
        ProcDefinition::TaskDefinition(task) => task.description.as_deref(),
    };
    let mut named = BTreeSet::new();
    if let Some(description) = description {
        named.extend(description.original_author.values().cloned());
        named.extend(
            description
                .other_contributors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .cloned(),
        );
    }
    named.into_iter().collect()
}

/// Fetches each ADL 1.4 template `definition` names from the CDR acting
/// for `principal`.
async fn fetch_templates(
    principal: &Principal,
    definition: &ProcDefinition,
) -> Result<Vec<(String, Vec<u8>)>, ApiError> {
    let mut templates = Vec::new();
    for template_id in template_ids(definition)? {
        let fetched = principal
            .cdr
            .template(&TemplateId::Adl14(template_id.clone()))
            .await
            .map_err(|error| ApiError::cdr(&error))?;
        let (Template::Adl14(text) | Template::Adl2(text)) = fetched;
        templates.push((template_id, text.into_bytes()));
    }
    Ok(templates)
}

/// `validate_definition`: every refusal of the definition in the body, none
/// when it would load.
///
/// # Errors
///
/// [`Kind::StoreUnavailable`] when the stored definitions cannot be read.
pub async fn validate(
    api: Shared,
    _principal: Principal,
    body: Bytes,
) -> Result<Json<impl Serialize>, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = stored(&mut conn).await?;
    let (modules, _) = stored_modules(&mut conn).await?;
    let refusals = match check(&body, &definitions, &modules) {
        Ok(_loads) => Vec::new(),
        Err(refusals) => refusals,
    };
    Ok(Json(Validation { refusals }))
}

/// `load_definition`: checks the definition in the body, fetches the ADL
/// 1.4 templates it names and stores it with its journal entry.
///
/// # Errors
///
/// [`Kind::DefinitionRefused`] with every refusal, [`Kind::IdentifierTaken`]
/// when other content is loaded under its identifier, [`Kind::CdrFailed`]
/// when a template cannot be fetched, and [`Kind::StoreUnavailable`].
pub async fn load(api: Shared, principal: Principal, body: Bytes) -> Result<Response, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = stored(&mut conn).await?;
    let (modules, stored_modules) = stored_modules(&mut conn).await?;
    drop(conn);
    if class_of(&body).as_deref() == Some("DECISION_MODULE") {
        let loaded = load_module(
            &principal,
            &body,
            (&definitions, &stored_modules),
            &api.module_trust,
        )
        .await?;
        return store(&api, &principal, loaded).await;
    }
    let definition = check(&body, &definitions, &modules).map_err(|refusals| {
        ApiError::with(
            Kind::DefinitionRefused,
            "the definition breaks one or more definition rules",
            "refusals",
            refusals,
        )
    })?;
    let id = definition_id(&definition).to_owned();
    let version = version_label(
        &ferrotask_tp::id::definition_id(&id)
            .map_err(|error| ApiError::new(Kind::DefinitionRefused, error.to_string()))?
            .version,
    );
    let templates = fetch_templates(&principal, &definition).await?;
    let canonical = serde_json::to_vec(&definition).map_err(|error| ApiError::store(&error))?;
    let authors = authors(&definition);
    store(
        &api,
        &principal,
        Loading {
            kind: ArtefactKind::Tp,
            id,
            version,
            canonical,
            authors,
            templates,
        },
    )
    .await
}

/// An artefact that passed its load checks, ready to store.
struct Loading {
    kind: ArtefactKind,
    id: String,
    version: String,
    canonical: Vec<u8>,
    authors: Vec<String>,
    templates: Vec<(String, Vec<u8>)>,
}

/// Stores `loading` with its journal entry and answers it: `201` for a new
/// artefact, `200` for the content already loaded under its identifier.
async fn store(
    api: &Shared,
    principal: &Principal,
    loading: Loading,
) -> Result<Response, ApiError> {
    let uploaded: Vec<UploadedTemplate<'_>> = loading
        .templates
        .iter()
        .map(|(template_id, content)| UploadedTemplate {
            template_id,
            format: TemplateFormat::Adl14,
            content,
        })
        .collect();
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    lock_declared_id(&mut tx, &loading.id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let content_hash = hash_of(&loading.canonical)?;
    let (status, hash) = match by_declared_id(&mut tx, loading.kind, &loading.id)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        Some(existing) if existing.content_hash == content_hash => (StatusCode::OK, content_hash),
        Some(_) => {
            return Err(ApiError::new(
                Kind::IdentifierTaken,
                "other content is loaded under the artefact's identifier (rule D8)",
            ));
        }
        None => {
            let hash = upload(
                &mut tx,
                api.lane.signer(),
                api.lane.view(),
                &Upload {
                    kind: loading.kind,
                    declared_id: &loading.id,
                    version_label: &loading.version,
                    canonical: &loading.canonical,
                    authors: &loading.authors,
                    uploader: principal.person.subject(),
                    templates: &uploaded,
                },
            )
            .await
            .map_err(|error| match error {
                ferrotask_store::upload::UploadError::Journal(error) => ApiError::new(
                    Kind::Refused,
                    format!("the journal refuses the upload: {error}"),
                ),
                error => ApiError::store(&error),
            })?;
            (StatusCode::CREATED, hash)
        }
    };
    let described = library::read(&mut tx, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::StoreUnavailable, "the upload did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    let mut response = (status, Json(Described::of(&described)?)).into_response();
    if let Ok(location) = HeaderValue::from_str(&format!("{BASE}/artefacts/{}", hex::encode(hash)))
    {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// The `_type` of the artefact `body` holds, if it is a JSON object that
/// names one.
fn class_of(body: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(rename = "_type")]
        class: Option<String>,
    }
    serde_json::from_slice::<Head>(body).ok()?.class
}

/// The template id of each operational template `body`'s dependency
/// manifest pins; none when it does not read as a module, which its load
/// then refuses.
fn pinned_templates(body: &[u8]) -> Vec<String> {
    // NOTE: CDS 3.0.0 draft master13: a module that does not read is refused by its load with its JSON pointer, so the pins are read only from one that does.
    serde_json::from_slice::<DecisionModule>(body).map_or_else(
        |_unread| Vec::new(),
        |module| {
            module
                .dependencies
                .artefacts
                .unwrap_or_default()
                .into_iter()
                .filter(|pin| pin.kind == PinKind::OperationalTemplate)
                .map(|pin| pin.id)
                .collect()
        },
    )
}

/// A stored decision module's canonical bytes and the OPTs it compiled
/// against.
type StoredModule = (Vec<u8>, Vec<Vec<u8>>);

/// Loads the decision module `body` by every load check against the OPTs
/// it pins, fetched from the CDR acting for `principal`, beside the stored
/// `definitions` and `modules`, with the deployment's trusted `keyring`.
async fn load_module(
    principal: &Principal,
    body: &[u8],
    (definitions, modules): (&Stored, &[StoredModule]),
    keyring: &Keyring,
) -> Result<Loading, ApiError> {
    let mut templates = Vec::new();
    for template_id in pinned_templates(body) {
        let fetched = principal
            .cdr
            .template(&TemplateId::Adl14(template_id.clone()))
            .await
            .map_err(|error| ApiError::cdr(&error))?;
        let (Template::Adl14(text) | Template::Adl2(text)) = fetched;
        templates.push((template_id, text.into_bytes()));
    }
    let mut served: Vec<Vec<u8>> = templates.iter().map(|(_, bytes)| bytes.clone()).collect();
    for (_, opts) in modules {
        for opt in opts {
            if !served.contains(opt) {
                served.push(opt.clone());
            }
        }
    }
    let artefacts = Artefacts::new(served).map_err(|error| {
        ApiError::new(
            Kind::DefinitionRefused,
            format!("the served templates do not read: {error}"),
        )
    })?;
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions,
    };
    let mut set = ModuleSet::new();
    for (canonical, _) in modules {
        let text = std::str::from_utf8(canonical).map_err(|error| ApiError::store(&error))?;
        set.load(text, &context).map_err(|failure| {
            tracing::error!(error = %failure, "a stored decision module no longer loads");
            ApiError::new(
                Kind::StoreUnavailable,
                "a stored decision module no longer loads",
            )
        })?;
    }
    let text = std::str::from_utf8(body)
        .map_err(|_not_text| ApiError::new(Kind::InvalidRequest, "the module is no UTF-8 text"))?;
    let loaded = set.load(text, &context).map_err(|failure| match failure {
        LoadFailure::Refused(error) => ApiError::with(
            Kind::DefinitionRefused,
            "the decision module fails one or more load checks",
            "refusals",
            error
                .refusals()
                .iter()
                .map(|refusal| Finding {
                    rule: refusal.code.to_string(),
                    invariant: None,
                    path: refusal.pointer.clone(),
                    reason: refusal.detail.clone(),
                })
                .collect::<Vec<_>>(),
        ),
        LoadFailure::Conflict { .. } => ApiError::new(
            Kind::IdentifierTaken,
            "other content is loaded under the module's identifier",
        ),
    })?;
    let module = loaded.module();
    let mut authors = BTreeSet::new();
    if let Some(description) = module.description.as_deref() {
        authors.extend(description.original_author.values().cloned());
        authors.extend(
            description
                .other_contributors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .cloned(),
        );
    }
    Ok(Loading {
        kind: ArtefactKind::Cds,
        id: module.id.value.clone(),
        version: version_label(&loaded.id().version),
        canonical: loaded.canonical().to_vec(),
        authors: authors.into_iter().collect(),
        templates,
    })
}

/// `get_definition`: the artefact stored under the content hash, with its
/// definition.
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for a hash that is no SHA-256 in hexadecimal,
/// [`Kind::NotFound`] when none is stored, and [`Kind::StoreUnavailable`].
pub async fn get(
    api: Shared,
    _principal: Principal,
    Path(content_hash): Path<String>,
) -> Result<Response, ApiError> {
    let hash = hex::decode(&content_hash)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            ApiError::new(
                Kind::InvalidRequest,
                "the content hash is no SHA-256 in hexadecimal",
            )
        })?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotFound, "no artefact is stored under the hash"))?;
    let definition = serde_json::value::RawValue::from_string(
        String::from_utf8(stored.canonical.clone()).map_err(|error| ApiError::store(&error))?,
    )
    .map_err(|error| ApiError::store(&error))?;
    Ok(Json(Read {
        described: Described::of(&stored)?,
        definition: &definition,
    })
    .into_response())
}

/// The stored artefacts, in upload order.
#[derive(Debug, Serialize)]
struct Listed {
    artefacts: Vec<Described>,
}

/// `list_definitions`: every stored artefact, in upload order, without its
/// content.
///
/// # Errors
///
/// [`Kind::StoreUnavailable`] when the artefacts cannot be read.
pub async fn list(api: Shared, _principal: Principal) -> Result<Response, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let artefacts = library::list(&mut conn)
        .await
        .map_err(|error| ApiError::store(&error))?
        .iter()
        .map(Described::of)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(Listed { artefacts }).into_response())
}

/// A load report: how the automation policy handles every output and
/// dispatch under the current `systems` setting, or every element it
/// refuses.
#[derive(Debug, Serialize)]
struct LoadAnswer {
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    report: Option<Report>,
    refusals: Vec<String>,
}

/// `get_load_report`: the automation policy's load report of the stored
/// artefact (`docs/architecture.md` section 10.3).
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for a hash that is no SHA-256 in hexadecimal,
/// [`Kind::NotFound`] when none is stored, and [`Kind::StoreUnavailable`].
pub async fn report(
    api: Shared,
    _principal: Principal,
    Path(hash): Path<String>,
) -> Result<Response, ApiError> {
    let hash = content_hash(&hash)?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotFound, "no artefact is stored under the hash"))?;
    drop(conn);
    let decl = crate::approval::declared(stored.kind, &stored.canonical)
        .map_err(|error| ApiError::store(&error))?;
    let settings = api.settings()?;
    let answer = match classify(&decl, &settings.groups().systems) {
        Ok(report) => LoadAnswer {
            report: Some(Report::from(&report)),
            refusals: Vec::new(),
        },
        Err(refused) => LoadAnswer {
            report: None,
            refusals: refused
                .refusals
                .iter()
                .map(|refusal| format!("{}: {}", refusal.path, refusal.refusal))
                .collect(),
        },
    };
    Ok(Json(answer).into_response())
}

/// A lifecycle move the caller asks for.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    /// The state to move to: `deprecated` or `rejected`.
    pub state: String,
}

/// The state a move left.
#[derive(Debug, Serialize)]
struct Moved {
    content_hash: String,
    lifecycle_state: String,
}

/// `set_lifecycle_state`: moves a stored Task Planning definition's state.
///
/// It moves from `published` to `deprecated`, or from `development` or
/// `release_candidate` to `rejected`, with its signed journal entry (PROC
/// 2.0.0 draft, "Versioning").
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for a hash that is no SHA-256 in hexadecimal,
/// [`Kind::Forbidden`] for a caller who is neither a clinical approver nor
/// an administrator, [`Kind::NotFound`] when none is stored,
/// [`Kind::Refused`] for a decision module or a move the draft does not
/// make, and [`Kind::StoreUnavailable`].
pub async fn lifecycle(
    api: Shared,
    principal: Principal,
    Path(hash): Path<String>,
    Json(body): Json<Lifecycle>,
) -> Result<Response, ApiError> {
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let hash = content_hash(&hash)?;
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut tx, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotFound, "no artefact is stored under the hash"))?;
    if stored.kind != ArtefactKind::Tp {
        return Err(ApiError::new(
            Kind::Refused,
            "set_lifecycle_state moves a Task Planning definition",
        ));
    }
    let definition = read(&stored.canonical).map_err(|error| ApiError::store(&error))?;
    let from = match lifecycle::moved(&mut tx, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        Some(moved) => moved,
        None => ferrotask_tp::library::lifecycle_state(&definition)
            .unwrap_or_default()
            .to_owned(),
    };
    if !ferrotask_tp::library::admits_move(&from, &body.state) {
        return Err(ApiError::new(
            Kind::Refused,
            format!(
                "the definition does not move from {from:?} to {:?} (rule D8)",
                body.state
            ),
        ));
    }
    lifecycle::set(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        &lifecycle::Move {
            artefact: &hash,
            state: &body.state,
            set_by: principal.person.subject(),
        },
    )
    .await
    .map_err(refusal)?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    Ok(Json(Moved {
        content_hash: hex::encode(hash),
        lifecycle_state: body.state,
    })
    .into_response())
}
