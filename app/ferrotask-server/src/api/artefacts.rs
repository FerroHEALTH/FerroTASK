// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `artefacts` routes: the PROC 2.0.0 draft's `load_definition`,
//! `validate_definition` and `get_definition` ("Definition operations").
//!
//! A definition is read onto the generated model and checked against the
//! definition rules with the engine's expression check, its dependencies
//! resolved against every Task Planning definition the store holds. A
//! loaded definition is stored under its content hash with its signed
//! journal entry, together with each ADL 1.4 operational template it names,
//! fetched from the CDR acting for the uploader (`docs/architecture.md`
//! sections 6.8 and 8.1). The uploader is the caller, and the authors are
//! those the definition's `description` names (section 10.2). Loading the
//! content already loaded under its identifier answers that version, and
//! other content under it is refused (rule D8).

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ferrotask_cds::set::ModuleSet;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library::{self, StoredArtefact, by_declared_id, lock_declared_id};
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_tp::read::read;
use ferrotask_tp::refusal::Refusal;
use ferrotask_tp::rules::{self, Ports};
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::Serialize;
use sqlx::PgConnection;

use crate::api::problem::{ApiError, Kind};
use crate::api::{BASE, Principal, Shared};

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
/// dependencies resolved against `definitions`.
fn check(body: &[u8], definitions: &Stored) -> Result<ProcDefinition, Vec<Finding>> {
    let definition = read(body).map_err(|error| {
        vec![Finding {
            rule: "read".to_owned(),
            invariant: None,
            path: error.pointer().to_owned(),
            reason: error.kind().to_string(),
        }]
    })?;
    let modules = ModuleSet::new();
    let mut refusals = rules::check(
        &definition,
        Ports {
            definitions,
            modules: &modules,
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
    let refusals = match check(&body, &definitions) {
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
    drop(conn);
    let definition = check(&body, &definitions).map_err(|refusals| {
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
                Kind::IdentifierTaken,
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
