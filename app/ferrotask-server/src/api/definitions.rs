// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definition routes of the PROC 2.0.0 draft's "Definition operations".
//!
//! `load_definition` is `POST /definition/proc`, `validate_definition`
//! `POST /definition/validation` and `get_definition` `GET
//! /definition/proc/{definition_id}`, as the draft's chapter "REST binding
//! (ITS)" binds them.
//!
//! A definition is read onto the generated model and checked against the
//! definition rules with the engine's expression check, its dependencies
//! resolved against every Task Planning definition the store holds and its
//! decision calls against every stored decision module (rule D6). A
//! loaded definition is stored under its content hash with its signed
//! journal entry, together with each ADL 1.4 operational template it names,
//! fetched from the CDR acting for the uploader (`docs/architecture.md`
//! sections 6.8 and 8.1). The uploader is the caller, and the authors are
//! those the definition's `description` names (section 10.2). Loading the
//! content already loaded under its identifier answers that version with
//! `200`, and other content under it is refused (rule D8). A definition is
//! addressed by its complete identifier in one segment, and its entity tag
//! names its content hash.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library::{self, StoredArtefact, by_declared_id, lock_declared_id};
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_tp::read::read;
use ferrotask_tp::refusal::Refusal;
use ferrotask_tp::rules::{self, Ports};
use ferrotask_tp::source::{DefinitionSource, ModuleSource};
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::Serialize;
use sqlx::PgConnection;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};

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

impl Finding {
    /// The finding as one `validationErrors` line: its rule, its JSON
    /// pointer, its invariant and what breaks it.
    fn line(&self) -> String {
        let mut line = self.rule.clone();
        if !self.path.is_empty() {
            line.push(' ');
            line.push_str(&self.path);
        }
        if let Some(invariant) = self.invariant {
            line.push(' ');
            line.push_str(invariant);
        }
        line.push_str(": ");
        line.push_str(&self.reason);
        line
    }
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

/// The answer of `validate_definition`, the binding's `VALIDATION_REPORT`:
/// each refusal coded by its rule, with its JSON pointer and what breaks
/// it at the same position; empty lists for a definition that loads.
#[derive(Debug, Serialize)]
struct ValidationReport {
    refusals: Vec<openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText>,
    pointers: Vec<String>,
    messages: Vec<String>,
}

impl ValidationReport {
    fn of(findings: &[Finding]) -> Self {
        Self {
            refusals: findings
                .iter()
                .map(|finding| crate::api::error::Code::rule(finding.rule.clone()).coded())
                .collect(),
            pointers: findings
                .iter()
                .map(|finding| finding.path.clone())
                .collect(),
            messages: findings
                .iter()
                .map(|finding| finding.reason.clone())
                .collect(),
        }
    }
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

/// An artefact with its definition.
#[derive(Debug, Serialize)]
struct Read {
    #[serde(flatten)]
    described: Described,
    definition: Box<serde_json::value::RawValue>,
}

/// The Task Planning definitions the store holds, by complete
/// `DEFINITION_ID`, which a new definition's dependencies resolve against.
struct Stored(BTreeMap<String, ProcDefinition>);

impl DefinitionSource for Stored {
    fn definition(&self, id: &str) -> Option<&ProcDefinition> {
        self.0.get(id)
    }
}

/// The SHA-256 of `bytes`, as the store keys an artefact by it.
fn hash_of(bytes: &[u8]) -> Result<[u8; 32], ApiError> {
    hex::decode(ferrotask_engine::artefact::ContentHash::of(bytes).as_str())
        .ok()
        .and_then(|digest| <[u8; 32]>::try_from(digest).ok())
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the content hash is no SHA-256"))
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

/// The decision modules the store holds, by complete `MODULE_ID`, which a
/// definition's decision calls resolve against (rule D6).
struct Modules(BTreeMap<String, DecisionModule>);

impl ModuleSource for Modules {
    fn module(&self, id: &str) -> Option<&DecisionModule> {
        self.0.get(id)
    }
}

/// Reads every stored decision module.
async fn stored_modules(conn: &mut PgConnection) -> Result<Modules, ApiError> {
    let mut modules = BTreeMap::new();
    for (canonical, _) in library::modules(conn)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        let module: DecisionModule =
            serde_json::from_slice(&canonical).map_err(|error| ApiError::store(&error))?;
        modules.entry(module.id.value.clone()).or_insert(module);
    }
    Ok(Modules(modules))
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
        // NOTE: PROC 2.0.0 draft, "Definition rules": a member the class model does not define breaks D1.
        vec![Finding {
            rule: "D1".to_owned(),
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

/// The `definition_id` the body declares, read loosely so a definition
/// that breaks a rule still names the resource it is checked for; empty
/// when it declares none, which only a grant on every definition covers.
fn declared(body: &[u8]) -> String {
    #[derive(serde::Deserialize)]
    struct Declared {
        definition_id: Option<Value>,
    }
    #[derive(serde::Deserialize)]
    struct Value {
        value: String,
    }
    // NOTE: PROC 2.0.0 draft, "Definition operations": validate_definition is never refused on content, so a body that does not read names no definition.
    serde_json::from_slice::<Declared>(body)
        .ok()
        .and_then(|declared| declared.definition_id)
        .map(|id| id.value)
        .unwrap_or_default()
}

/// `validate_definition`: every refusal of the definition in the body, none
/// when it would load, as a `VALIDATION_REPORT`.
///
/// # Errors
///
/// [`proc::UNAVAILABLE`] when the stored definitions cannot be read.
pub async fn validate(
    api: Shared,
    principal: Principal,
    body: Bytes,
) -> Result<Json<impl Serialize>, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = stored(&mut conn).await?;
    principal.authorise(&declared(&body), None)?;
    let modules = stored_modules(&mut conn).await?;
    let refusals = match check(&body, &definitions, &modules) {
        Ok(_loads) => Vec::new(),
        Err(refusals) => refusals,
    };
    Ok(Json(ValidationReport::of(&refusals)))
}

/// The definition in `body` checked against the definition rules, with its
/// complete identifier and its version label.
async fn checked(api: &Shared, body: &[u8]) -> Result<(ProcDefinition, String, String), ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = stored(&mut conn).await?;
    let modules = stored_modules(&mut conn).await?;
    drop(conn);
    let definition = check(body, &definitions, &modules).map_err(|refusals| {
        ApiError::rules(
            "the definition breaks one or more definition rules",
            refusals
                .iter()
                .map(|finding| (finding.rule.clone(), finding.line()))
                .collect(),
        )
    })?;
    let id = definition_id(&definition).to_owned();
    let version = version_label(
        &ferrotask_tp::id::definition_id(&id)
            .map_err(|error| {
                ApiError::rules(
                    error.to_string(),
                    vec![("D2".to_owned(), "D2 /definition_id".to_owned())],
                )
            })?
            .version,
    );
    Ok((definition, id, version))
}

/// `load_definition`: checks the definition in the body, fetches the ADL
/// 1.4 templates it names and stores it with its journal entry.
///
/// # Errors
///
/// `422` with every rule the definition breaks, [`proc::IDENTIFIER`]
/// when other content is loaded under its identifier, [`proc::CDR`] when a
/// template cannot be fetched, and [`proc::UNAVAILABLE`].
pub async fn load(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let (definition, id, version) = checked(&api, &body).await?;
    principal.authorise(&id, None)?;
    let templates = fetch_templates(&principal, &definition).await?;
    let canonical = serde_json::to_vec(&definition).map_err(|error| ApiError::store(&error))?;
    let authors = authors(&definition);
    let uploaded: Vec<UploadedTemplate<'_>> = templates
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
    lock_declared_id(&mut tx, &id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let content_hash = hash_of(&canonical)?;
    let (status, hash) = match by_declared_id(&mut tx, ArtefactKind::Tp, &id)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        Some(existing) if existing.content_hash == content_hash => (StatusCode::OK, content_hash),
        Some(_) => {
            return Err(ApiError::new(
                proc::IDENTIFIER,
                "other content is loaded under the definition's identifier (rule D8)",
            ));
        }
        None => {
            let hash = upload(
                &mut tx,
                api.lane.signer(),
                api.lane.view(),
                &Upload {
                    kind: ArtefactKind::Tp,
                    declared_id: &id,
                    version_label: &version,
                    canonical: &canonical,
                    authors: &authors,
                    uploader: principal.person.subject(),
                    templates: &uploaded,
                },
            )
            .await
            .map_err(|error| match error {
                ferrotask_store::upload::UploadError::Journal(error) => ApiError::new(
                    proc::UNAVAILABLE,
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
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the upload did not store"))?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    let created = Created {
        location: format!("/definition/proc/{id}"),
        tag: Some(Tag::new(&id, hex::encode(hash))),
        identifier: Identifier { uid: &id },
        representation: represented(&described)?,
    };
    Ok(created.answer_with(status, Prefer::of(&headers)))
}

/// The body of a definition under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier<'a> {
    uid: &'a str,
}

/// An artefact with its definition, as `get_definition` and a load under
/// `Prefer: return=representation` answer it.
fn represented(stored: &StoredArtefact) -> Result<Read, ApiError> {
    let definition = serde_json::value::RawValue::from_string(
        String::from_utf8(stored.canonical.clone()).map_err(|error| ApiError::store(&error))?,
    )
    .map_err(|error| ApiError::store(&error))?;
    Ok(Read {
        described: Described::of(stored)?,
        definition,
    })
}

/// `get_definition`: the work plan or task definition loaded under its
/// complete identifier, with its entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] when none is loaded, and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    _principal: Principal,
    Path(definition_id): Path<String>,
) -> Result<Response, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = by_declared_id(&mut conn, ArtefactKind::Tp, &definition_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| {
            ApiError::new(
                proc::NOT_FOUND,
                "no definition is loaded under the identifier",
            )
        })?;
    let tag = Tag::new(&stored.declared_id, hex::encode(stored.content_hash));
    Ok(binding::read(&represented(&stored)?, Some(&tag)))
}
