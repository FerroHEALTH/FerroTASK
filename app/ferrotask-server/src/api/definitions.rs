// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definition routes: one tree, `/definition/{definition_id}`, for the
//! work plan and task definitions of the PROC 2.0.0 draft's "Definition
//! operations" and the decision modules of the CDS 3.0.0 draft.
//!
//! `POST /definition` loads either, its kind read from the content's
//! `_type` ([`super::modules`] loads a module); `validate_definition` and
//! `validate_module` are its dry run, `POST /definition?dry_run=true`, and `GET /definition/{definition_id}`
//! reads either, each route checked in the family of the artefact's kind
//! (`plan-` or `module-`).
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

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::automation::load::classify;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_operator_api::artefact::{ApprovalState, Artefact, LoadReport};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::library::{self, StoredArtefact, by_declared_id, lock_declared_id};
use ferrotask_store::lifecycle;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_tp::canonical::{artefact_bytes, authentication_bytes, signed_form};
use ferrotask_tp::read::read;
use ferrotask_tp::refusal::Refusal;
use ferrotask_tp::rules::{self, Ports};
use ferrotask_tp::source::{DefinitionSource, ModuleSource};
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::Serialize;
use sqlx::PgConnection;

use crate::api::approvals::{artefact, family, holding, load_report, refusal};
use crate::api::binding::{self, Created, Page, Prefer, Return, Tag};
use crate::api::error::{ApiError, Code, Terminology, proc};
use crate::api::{Principal, Shared};
use crate::settings::rights::Role;

/// One refusal of an artefact, as the API answers it: the rule or load
/// code, the invariant when it is one, the JSON pointer and what breaks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// The terminology the code belongs to.
    #[serde(skip)]
    pub terminology: Terminology,
    /// The rule or load code, such as `D4` or `L-SIGNATURE`.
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
    /// The finding as one `violations` line: its rule, its JSON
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
        // NOTE: PROC 2.0.0 draft, "Approval and publication": a D9 signature check is reported by its CDS load code.
        let terminology = if refusal.signature().is_some() {
            Terminology::Cds
        } else {
            Terminology::Proc
        };
        Self {
            terminology,
            rule: refusal.code().to_owned(),
            invariant: refusal.invariant(),
            path: refusal.path.clone(),
            reason: refusal.fault.to_string(),
        }
    }
}

/// The answer of a dry run, the `VALIDATION_REPORT` of the PROC draft's
/// `validate_definition` and of the CDS draft's `validate_module`: each
/// refusal coded by its rule or `L-` code, with its JSON pointer and what
/// breaks it at the same position; empty lists for an artefact that loads.
#[derive(Debug, Serialize)]
pub(super) struct ValidationReport {
    refusals: Vec<openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText>,
    pointers: Vec<String>,
    messages: Vec<String>,
}

impl ValidationReport {
    /// The report of `findings`, each coded in its terminology.
    pub(super) fn of(findings: &[Finding]) -> Self {
        Self {
            refusals: findings
                .iter()
                .map(|finding| Code::check(finding.terminology, finding.rule.clone()).coded())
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

/// The artefact `stored` as the API describes it, without its content.
fn described(stored: &StoredArtefact) -> Result<Artefact, ApiError> {
    let uploaded_at = jiff::Timestamp::from_microsecond(stored.uploaded_at_micros)
        .map_err(|error| ApiError::store(&error))?;
    Ok(Artefact {
        content_hash: hex::encode(stored.content_hash),
        kind: stored.kind,
        declared_id: stored.declared_id.clone(),
        version_label: stored.version_label.clone(),
        authors: stored.authors.clone(),
        approval_state: match stored.state {
            ferrotask_store::artefact::ApprovalState::Draft => ApprovalState::Draft,
            ferrotask_store::artefact::ApprovalState::Approved => ApprovalState::Approved,
            ferrotask_store::artefact::ApprovalState::Retired => ApprovalState::Retired,
        },
        uploaded_at: uploaded_at.to_string(),
    })
}

/// An artefact with its definition.
#[derive(Debug, Serialize)]
struct Read {
    #[serde(flatten)]
    described: Artefact,
    definition: Box<serde_json::value::RawValue>,
}

/// The Task Planning definitions the store holds, by complete
/// `DEFINITION_ID`, which a new definition's dependencies resolve against.
pub(super) struct Stored(BTreeMap<String, ProcDefinition>);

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
pub(super) async fn stored(conn: &mut PgConnection) -> Result<Stored, ApiError> {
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
    for stored in library::modules(conn)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        let module: DecisionModule =
            serde_json::from_slice(&stored.canonical).map_err(|error| ApiError::store(&error))?;
        modules.entry(module.id.value.clone()).or_insert(module);
    }
    Ok(Modules(modules))
}

/// Reads `body` and checks it against the definition rules, with its
/// dependencies resolved against `definitions` and its decision calls
/// against `modules`, and a published definition's signatures verified
/// under `keyring`.
fn check(
    body: &[u8],
    definitions: &Stored,
    modules: &Modules,
    keyring: &Keyring,
) -> Result<ProcDefinition, Vec<Finding>> {
    let definition = read(body).map_err(|error| {
        // NOTE: PROC 2.0.0 draft, "Definition rules": a member the class model does not define breaks D1.
        vec![Finding {
            terminology: Terminology::Proc,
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
            signatures: keyring,
        },
    );
    match rules::template::check(&definition, &ferrotask_tp::template::Templates::default()) {
        Ok(more) => refusals.extend(more),
        Err(error) => {
            return Err(vec![Finding {
                terminology: Terminology::Proc,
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
pub(super) fn version_label(version: &ferrotask_tp::id::Version) -> String {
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
        .map_or_default(|id| id.value)
}

/// Whether a load is a dry run: `dry_run=true`, the one parameter `POST
/// /definition` takes.
///
/// # Errors
///
/// [`proc::REQUEST`] for any other query.
fn dry_run(query: Option<&str>) -> Result<bool, ApiError> {
    match query {
        None | Some("") => Ok(false),
        Some("dry_run=true") => Ok(true),
        Some(_) => Err(ApiError::new(
            proc::REQUEST,
            "a load takes only dry_run=true",
        )),
    }
}

/// `validate_definition`, the dry run of `POST /definition`: every refusal
/// of the definition in the body, none when it would load, as a
/// `VALIDATION_REPORT`; nothing is stored.
///
/// # Errors
///
/// The forbidden code when the grant does not cover the definition, and
/// [`proc::UNAVAILABLE`] when the stored definitions cannot be read.
async fn validate(api: &Shared, principal: &Principal, body: &[u8]) -> Result<Response, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = stored(&mut conn).await?;
    principal.authorise_as(family(ArtefactKind::Tp), &declared(body))?;
    let modules = stored_modules(&mut conn).await?;
    let refusals = match check(body, &definitions, &modules, &api.artefact_trust) {
        Ok(_loads) => Vec::new(),
        Err(refusals) => refusals,
    };
    let report = ValidationReport::of(&refusals);
    Ok(binding::read(&report, None))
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
    let definition =
        check(body, &definitions, &modules, &api.artefact_trust).map_err(|refusals| {
            ApiError::coded(
                "the definition breaks one or more definition rules",
                refusals
                    .iter()
                    .map(|finding| {
                        (
                            Code::check(finding.terminology, finding.rule.clone()),
                            finding.line(),
                        )
                    })
                    .collect(),
            )
        })?;
    let id = definition_id(&definition).to_owned();
    let version = version_label(
        &ferrotask_tp::id::definition_id(&id)
            .map_err(|error| {
                ApiError::coded(
                    error.to_string(),
                    vec![(Code::rule("D2"), "D2 /definition_id".to_owned())],
                )
            })?
            .version,
    );
    Ok((definition, id, version))
}

/// Whether `body` is a decision module, by the `_type` it declares; any
/// other content is read as a Task Planning definition.
fn is_module(body: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    struct Typed {
        #[serde(rename = "_type")]
        class: Option<String>,
    }
    // NOTE: PROC 2.0.0 draft, "Definition rules": content that does not read is refused by the definition rules with its pointer.
    serde_json::from_slice::<Typed>(body)
        .ok()
        .and_then(|typed| typed.class)
        .is_some_and(|class| class == "DECISION_MODULE")
}

/// `POST /definition`: `load_definition` of a work plan or task definition,
/// or the load of a decision module ([`super::modules`]), by the
/// content's `_type`.
///
/// A definition is checked against the definition rules and stored with the
/// ADL 1.4 templates it names, with its journal entry. With `dry_run=true`
/// a definition is only validated (`validate_definition`), a module
/// likewise (`validate_module`, in `super::modules`), and nothing
/// is stored.
///
/// # Errors
///
/// [`proc::REQUEST`] for another query, `422`
/// with every rule or `L-` code the artefact breaks, the identifier
/// code when other content is loaded under its identifier, [`proc::CDR`]
/// when a template cannot be fetched, and [`proc::UNAVAILABLE`].
pub async fn load(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if dry_run(query.as_deref())? {
        if is_module(&body) {
            return super::modules::validate(&api, &principal, &body).await;
        }
        return validate(&api, &principal, &body).await;
    }
    if is_module(&body) {
        return super::modules::load(&api, &principal, &headers, &body).await;
    }
    binding::no_committer(&headers)?;
    let (definition, id, version) = checked(&api, &body).await?;
    principal.authorise_as(family(ArtefactKind::Tp), &id)?;
    let templates = fetch_templates(&principal, &definition).await?;
    // NOTE: PROC 2.0.0 draft, "Approval and publication": a definition is stored as its canonical form, with its authentication beside it.
    let form = serde_json::to_value(&definition).map_err(|error| ApiError::store(&error))?;
    let canonical = artefact_bytes(&form).map_err(|error| ApiError::store(&error))?;
    let authentication = authentication_bytes(&form).map_err(|error| ApiError::store(&error))?;
    let loading = Loading {
        kind: ArtefactKind::Tp,
        authors: authors(&definition),
        id,
        version,
        canonical,
        authentication,
        templates,
    };
    store(&api, &principal, loading, &headers).await
}

/// An artefact that passed its load checks, ready to store.
pub(super) struct Loading {
    pub(super) kind: ArtefactKind,
    pub(super) id: String,
    pub(super) version: String,
    pub(super) canonical: Vec<u8>,
    pub(super) authentication: Option<Vec<u8>>,
    pub(super) authors: Vec<String>,
    pub(super) templates: Vec<(String, Vec<u8>)>,
}

/// Stores `loading` with its journal entry and answers it: `201` for a new
/// artefact, `200` for the content already loaded under its identifier.
pub(super) async fn store(
    api: &Shared,
    principal: &Principal,
    loading: Loading,
    headers: &HeaderMap,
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
    let (status, hash) = match by_declared_id(&mut tx, None, &loading.id)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        Some(existing)
            if existing.content_hash == content_hash && existing.kind == loading.kind =>
        {
            (StatusCode::OK, content_hash)
        }
        Some(_) => {
            return Err(ApiError::new(
                proc::IDENTIFIER,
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
                    authentication: loading.authentication.as_deref(),
                    authors: &loading.authors,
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
    let tag = tag_of(&mut tx, &described).await?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    let created = Created {
        location: format!("/definition/{}", loading.id),
        tag: Some(tag),
        identifier: Identifier { uid: &loading.id },
        representation: represented(&described)?,
    };
    Ok(created.answer_with(status, Prefer::of(headers)))
}

/// The entity tag of the artefact `stored`: its identifier, content hash and
/// lifecycle state, which is all that changes of a loaded artefact (rule D8).
async fn tag_of(conn: &mut PgConnection, stored: &StoredArtefact) -> Result<Tag, ApiError> {
    let state = lifecycle_state(conn, stored).await?;
    Ok(Tag::new(
        &stored.declared_id,
        format!("{}:{state}", hex::encode(stored.content_hash)),
    ))
}

/// The lifecycle state of the artefact `stored`: its last move, or the
/// state its description declares.
async fn lifecycle_state(
    conn: &mut PgConnection,
    stored: &StoredArtefact,
) -> Result<String, ApiError> {
    #[derive(serde::Deserialize)]
    struct Head {
        description: Option<Description>,
    }
    #[derive(serde::Deserialize)]
    struct Description {
        lifecycle_state: Option<String>,
    }
    if let Some(moved) = lifecycle::moved(conn, &stored.content_hash)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        return Ok(moved);
    }
    let head: Head =
        serde_json::from_slice(&stored.canonical).map_err(|error| ApiError::store(&error))?;
    Ok(head
        .description
        .and_then(|description| description.lifecycle_state)
        .unwrap_or_default())
}

/// The body of a definition under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier<'a> {
    uid: &'a str,
}

/// An artefact with its definition, as `get_definition` and a load under
/// `Prefer: return=representation` answer it: a decision module with its
/// `authentication`.
fn represented(stored: &StoredArtefact) -> Result<Read, ApiError> {
    let form = signed_form(&stored.canonical, stored.authentication.as_deref())
        .map_err(|error| ApiError::store(&error))?;
    let definition = serde_json::value::RawValue::from_string(
        String::from_utf8(form).map_err(|error| ApiError::store(&error))?,
    )
    .map_err(|error| ApiError::store(&error))?;
    Ok(Read {
        described: described(stored)?,
        definition,
    })
}

/// The `view` a definition read names and the rest of its query.
fn view_of(query: Option<&str>) -> (Option<String>, String) {
    let mut view = None;
    let mut rest = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        if name == "view" {
            view = Some(value.into_owned());
        } else {
            rest.append_pair(&name, &value);
        }
    }
    (view, rest.finish())
}

/// `GET /definition/{definition_id}`: `get_definition`, the work plan or
/// task definition or the decision module loaded under its complete
/// identifier, with its entity tag.
///
/// With `view=load_report` it answers the automation policy's load report
/// of the artefact, and with `view=data_requirement`, `instant` and
/// `time_zone` a deployed module's `data_requirements` (CDS 3.0.0 draft
/// master10).
///
/// # Errors
///
/// [`proc::NOT_FOUND`] when none is loaded, the forbidden code of its
/// family, [`proc::REQUEST`] for a query the read does not take or a
/// definition's data requirements, the errors of `data_requirements`, and
/// [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(definition_id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let (view, rest) = view_of(query.as_deref());
    match view.as_deref() {
        None if rest.is_empty() => {
            let (stored, tag) = tagged(&api, &principal, &definition_id).await?;
            Ok(binding::read(&represented(&stored)?, Some(&tag)))
        }
        Some("load_report") if rest.is_empty() => {
            let stored = artefact(&api, &principal, &definition_id).await?;
            report(&api, &stored)
        }
        Some("data_requirement") => {
            let stored = artefact(&api, &principal, &definition_id).await?;
            if stored.kind != ArtefactKind::Cds {
                return Err(ApiError::new(
                    proc::REQUEST,
                    "only a decision module has data requirements",
                ));
            }
            crate::api::evaluations::data_requirements(&api, &definition_id, &rest).await
        }
        _ => Err(ApiError::new(
            proc::REQUEST,
            "the read takes view=load_report, or view=data_requirement with instant and time_zone",
        )),
    }
}

/// The artefact loaded under `id`, which `principal`'s grant covers, with
/// its tag.
async fn tagged(
    api: &Shared,
    principal: &Principal,
    id: &str,
) -> Result<(StoredArtefact, Tag), ApiError> {
    let stored = artefact(api, principal, id).await?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let tag = tag_of(&mut conn, &stored).await?;
    Ok((stored, tag))
}

/// `GET /definition`: `list_definitions` of the definitions and modules.
///
/// Each is listed when the caller's grant covers it in its kind's family,
/// in upload order and without its content, paged by `offset` and `fetch`
/// before the grant is applied, so a page carries no artefact the caller
/// may not list.
///
/// # Errors
///
/// The request code for paging that does not read, and the unavailable
/// code when the artefacts cannot be read.
pub async fn list(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let artefacts = library::list(&mut conn, None, page.window())
        .await
        .map_err(|error| ApiError::store(&error))?
        .iter()
        .filter(|stored| {
            principal
                .authorise_as(family(stored.kind), &stored.declared_id)
                .is_ok()
        })
        .map(described)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(binding::read(&artefacts, None))
}

/// `GET /definition/{id}?view=load_report`: the automation policy's load
/// report of the artefact `stored` (`docs/architecture.md` section 10.3).
fn report(api: &Shared, stored: &StoredArtefact) -> Result<Response, ApiError> {
    let decl = crate::approval::declared(stored.kind, &stored.canonical)
        .map_err(|error| ApiError::store(&error))?;
    let settings = api.settings()?;
    let answer = match classify(&decl, &settings.groups().systems) {
        Ok(report) => load_report(&report),
        Err(refused) => LoadReport {
            outputs: Vec::new(),
            dispatches: Vec::new(),
            a2b: Vec::new(),
            refusals: refused
                .refusals
                .iter()
                .map(|refusal| format!("{}: {}", refusal.path, refusal.refusal))
                .collect(),
        },
    };
    Ok(binding::read(&answer, None))
}

/// A lifecycle move: the state to move to, `deprecated` or `rejected`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LifecycleState {
    lifecycle_state: String,
}

/// `PUT /definition/{definition_id}/lifecycle_state`: moves a definition's
/// or a module's lifecycle state.
///
/// A loaded work plan or task definition, or decision module, moves from `published` to
/// `deprecated`, or from `development` or `release_candidate` to
/// `rejected`, under `If-Match` on its tag, with its signed journal entry
/// (PROC 2.0.0 draft, `set_lifecycle_state`, "Versioning"); its content
/// never changes.
///
/// # Errors
///
/// [`proc::FORBIDDEN`] for a caller who is neither a clinical approver nor
/// an administrator, [`proc::NOT_FOUND`] when none is loaded,
/// [`proc::IF_MATCH`] and [`proc::STALE`], [`proc::STATE`] for a move the
/// draft does not make, and [`proc::UNAVAILABLE`].
pub async fn set_lifecycle(
    api: Shared,
    principal: Principal,
    Path(definition_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    holding(
        &principal.person,
        &[Role::ClinicalApprover, Role::Administrator],
    )?;
    let (stored, tag) = tagged(&api, &principal, &definition_id).await?;
    tag.check(&headers)?;
    let body: LifecycleState = binding::json(&body)?;
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let from = lifecycle_state(&mut tx, &stored).await?;
    if !ferrotask_tp::library::admits_move(&from, &body.lifecycle_state) {
        return Err(ApiError::new(
            proc::STATE,
            format!(
                "the definition does not move from {from:?} to {:?} (rule D8)",
                body.lifecycle_state
            ),
        ));
    }
    lifecycle::set(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        &lifecycle::Move {
            artefact: &stored.content_hash,
            state: &body.lifecycle_state,
            set_by: principal.person.subject(),
        },
    )
    .await
    .map_err(refusal)?;
    let tag = tag_of(&mut tx, &stored).await?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    let mut response = binding::read(&represented(&stored)?, Some(&tag));
    if Prefer::of(&headers).answer == Return::Minimal {
        *response.body_mut() = axum::body::Body::empty();
        *response.status_mut() = StatusCode::NO_CONTENT;
    }
    Ok(response)
}
