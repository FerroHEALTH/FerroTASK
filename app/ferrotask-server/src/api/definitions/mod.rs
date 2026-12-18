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

use rule_check::definition_id;
use std::collections::BTreeMap;
use submission::authors;
use submission::checked;
use submission::dry_run;
use submission::fetch_templates;
use submission::is_module;
use submission::validate;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use ferrotask_engine::automation::load::classify;
use ferrotask_operator_api::artefact::{ApprovalState, Artefact, Described, LoadReport, Move};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::DefinitionKey;
use ferrotask_store::library::{self, Filter, StoredArtefact, by_declared_id, lock_declared_id};
use ferrotask_store::lifecycle;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_tp::canonical::{artefact_bytes, authentication_bytes, signed_form};
use ferrotask_tp::id;
use ferrotask_tp::read::read;
use ferrotask_tp::refusal::Refusal;
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::binding::validation_report::ValidationReport;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::Serialize;
use sqlx::PgConnection;

use crate::api::approvals::{artefact, family, holding, load_report, refusal};
use crate::api::binding::{self, Created, Page, Prefer, Return, Tag};
use crate::api::error::{ApiError, Code, Terminology, proc};
use crate::api::{Principal, Shared};
use ferrotask_operator_api::settings::rights::Role;

mod rule_check;
mod submission;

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

/// The `VALIDATION_REPORT` answering a dry run of `findings`.
///
/// It answers the PROC draft's `validate_definition` and the CDS draft's
/// `validate_module`: each refusal coded in its terminology by its rule or `L-` code, with its
/// JSON pointer and what breaks it at the same position; no member for an
/// artefact that loads.
pub(super) fn validation_report(findings: &[Finding]) -> ValidationReport {
    // NOTE: PROC 2.0.0 draft and CDS 3.0.0 draft master10, `VALIDATION_REPORT`: both classes hold the same three lists, so one generated type answers either.
    ValidationReport {
        refusals: Some(
            findings
                .iter()
                .map(|finding| Code::check(finding.terminology, finding.rule.clone()).coded())
                .collect(),
        ),
        pointers: Some(
            findings
                .iter()
                .map(|finding| finding.path.clone())
                .collect(),
        ),
        messages: Some(
            findings
                .iter()
                .map(|finding| finding.reason.clone())
                .collect(),
        ),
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

/// The version of a `DEFINITION_ID` as its grammar spells it,
/// `major.minor.patch` with its modifier after a `-`.
pub(super) fn version_label(version: &id::Version) -> String {
    let (major, minor, patch) = version.release;
    match &version.modifier {
        Some(modifier) => format!("{major}.{minor}.{patch}-{modifier}"),
        None => format!("{major}.{minor}.{patch}"),
    }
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
    let dependencies = ferrotask_tp::derived::dependencies(&definition)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let loading = Loading {
        kind: ArtefactKind::Tp,
        authors: authors(&definition),
        id,
        version,
        canonical,
        authentication,
        templates,
        dependencies,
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
    /// What a definition's `dependencies ()` names; none for a module.
    pub(super) dependencies: Vec<String>,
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
                    dependencies: &loading.dependencies,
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
    let state = lifecycle::state(conn, &stored.content_hash, &stored.canonical)
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(Tag::new(
        &stored.declared_id,
        format!("{}:{state}", hex::encode(stored.content_hash)),
    ))
}

/// The body of a definition under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier<'a> {
    uid: &'a str,
}

/// An artefact with its definition, as `get_definition` and a load under
/// `Prefer: return=representation` answer it: a decision module with its
/// `authentication`.
fn represented(stored: &StoredArtefact) -> Result<Described, ApiError> {
    let form = signed_form(&stored.canonical, stored.authentication.as_deref())
        .map_err(|error| ApiError::store(&error))?;
    let definition = serde_json::value::RawValue::from_string(
        String::from_utf8(form).map_err(|error| ApiError::store(&error))?,
    )
    .map_err(|error| ApiError::store(&error))?;
    Ok(Described {
        artefact: described(stored)?,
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
            report(&api, &stored).await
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
/// in the order `sort` and `order` name, upload order by default, and
/// without its content. The draft's filters, read from the query, and the
/// grant narrow the list in the store before `offset` and `fetch` page it,
/// so every page but the last is full and a short page is the last.
///
/// # Errors
///
/// The request code for paging or a sort that does not read, or a filter
/// value the draft refuses, and the unavailable code when the artefacts
/// cannot be read.
pub async fn list(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let sort = binding::sorted::<DefinitionKey>(query.as_deref())?;
    let filter = filter(query.as_deref())?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let readable =
        |kind, declared_id: &str| principal.authorise_as(family(kind), declared_id).is_ok();
    let artefacts = library::list(&mut conn, &filter, sort, readable, page.window())
        .await
        .map_err(|error| ApiError::store(&error))?
        .iter()
        .map(described)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(binding::read(&artefacts, None))
}

/// Reads the `list_definitions` filters from `query`: `namespace` and
/// `concept`, each a part of the identifier grammar, `class`, one of the
/// two definition classes, `lifecycle_state`, one of the five states, and
/// `dependency`, a complete `DEFINITION_ID`.
fn filter(query: Option<&str>) -> Result<Filter, ApiError> {
    // NOTE: PROC 2.0.0 draft, "Definition operations", `list_definitions`: a value that does not match its production of "Definition identifiers", or names no lifecycle state, is refused.
    let refused = |name: &str| {
        ApiError::new(
            proc::REQUEST,
            format!("{name} does not read as list_definitions defines it"),
        )
    };
    let mut filter = Filter::default();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let name = name.as_ref();
        match name {
            "namespace" if id::is_namespace(&value) => filter.namespace = Some(value.into_owned()),
            "concept" if id::is_concept_id(&value) => filter.concept = Some(value.into_owned()),
            "class" => {
                filter.class = Some(DefinitionClass::named(&value).ok_or_else(|| refused(name))?);
            }
            "lifecycle_state" => {
                filter.lifecycle_state =
                    Some(LifecycleState::named(&value).ok_or_else(|| refused(name))?);
            }
            "dependency" if id::definition_id(&value).is_ok() => {
                filter.dependency = Some(value.into_owned());
            }
            "namespace" | "concept" | "dependency" => return Err(refused(name)),
            _ => {}
        }
    }
    Ok(filter)
}

/// `GET /definition/{id}?view=load_report`: the automation policy's load
/// report of the artefact `stored` (`docs/architecture.md` section 10.3),
/// with the engine moves of a work plan or task definition.
async fn report(api: &Shared, stored: &StoredArtefact) -> Result<Response, ApiError> {
    let moves = moves(api, stored).await?;
    let decl = crate::approval::declared(stored.kind, &stored.canonical)
        .map_err(|error| ApiError::store(&error))?;
    let settings = api.settings()?;
    let answer = match classify(&decl, &settings.groups().systems) {
        Ok(report) => load_report(&report, moves),
        Err(refused) => LoadReport {
            outputs: Vec::new(),
            dispatches: Vec::new(),
            a2b: Vec::new(),
            refusals: refused
                .refusals
                .iter()
                .map(|refusal| format!("{}: {}", refusal.path, refusal.refusal))
                .collect(),
            moves,
        },
    };
    Ok(binding::read(&answer, None))
}

/// The engine moves of the work plan or task definition `artefact`, each
/// with whether a person confirms it, as the definition rules derive them
/// against the stored definitions and modules; none for a decision module.
pub(crate) async fn moves(api: &Shared, artefact: &StoredArtefact) -> Result<Vec<Move>, ApiError> {
    if artefact.kind != ArtefactKind::Tp {
        return Ok(Vec::new());
    }
    let definition = read(&artefact.canonical).map_err(|error| ApiError::store(&error))?;
    let (definitions, modules) = rule_check::sources(api).await?;
    Ok(ferrotask_tp::rules::moves(
        &definition,
        ferrotask_tp::rules::Ports {
            definitions: &definitions,
            modules: &modules,
            expressions: &ferrotask_engine::expression::proc::ProcExpressions,
            signatures: api.artefact_trust.as_ref(),
        },
    ))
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
    let body: ferrotask_operator_api::artefact_change::LifecycleMove = binding::json(&body)?;
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let from = lifecycle::state(&mut tx, &stored.content_hash, &stored.canonical)
        .await
        .map_err(|error| ApiError::store(&error))?;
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

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::definition_class::DefinitionClass;
    use ferrotask_operator_api::lifecycle::LifecycleState;
    use ferrotask_store::library::Filter;
    use http::StatusCode;

    use super::filter;

    /// Asserts that `query` is refused with `400`.
    fn refused(query: &str) {
        assert_eq!(
            StatusCode::BAD_REQUEST,
            filter(Some(query)).unwrap_err().status(),
            "{query}"
        );
    }

    #[test]
    fn no_filter_selects_every_artefact() {
        assert_eq!(Filter::default(), filter(None).unwrap());
        assert_eq!(
            Filter::default(),
            filter(Some("offset=0&fetch=10&sort=kind")).unwrap()
        );
    }

    #[test]
    fn a_dependency_filter_names_a_definition_id() {
        assert_eq!(
            Some(String::from(
                "org.example::openEHR-PROC-TASK_DEFINITION.observe.v1.0.0"
            )),
            filter(Some(
                "dependency=org.example%3A%3AopenEHR-PROC-TASK_DEFINITION.observe.v1.0.0"
            ))
            .unwrap()
            .dependency
        );
    }

    #[test]
    fn a_dependency_that_is_no_definition_id_is_refused() {
        for value in [
            "observe",
            "org.example::openEHR-PROC-TASK_DEFINITION",
            "org.example::openEHR-CDS-MODULE.observe.v1.0.0",
            "",
        ] {
            refused(&format!("dependency={value}"));
        }
    }

    #[test]
    fn a_namespace_filter_names_a_reverse_domain_name() {
        assert_eq!(
            Some(String::from("org.example-1.hospital")),
            filter(Some("namespace=org.example-1.hospital"))
                .unwrap()
                .namespace
        );
    }

    #[test]
    fn a_namespace_that_is_no_namespace_is_refused() {
        for value in ["", "org.", "1org", "org_example", "org.example%3A%3Ax"] {
            refused(&format!("namespace={value}"));
        }
    }

    #[test]
    fn a_concept_filter_names_a_concept_id() {
        assert_eq!(
            Some(String::from("sepsis_bundle")),
            filter(Some("concept=sepsis_bundle")).unwrap().concept
        );
    }

    #[test]
    fn a_concept_that_is_no_concept_id_is_refused() {
        for value in ["", "s", "1ab", "sepsis.bundle", "sepsis%20bundle"] {
            refused(&format!("concept={value}"));
        }
    }

    #[test]
    fn a_class_filter_names_a_definition_class() {
        assert_eq!(
            Some(DefinitionClass::WorkPlan),
            filter(Some("class=WORK_PLAN")).unwrap().class
        );
        assert_eq!(
            Some(DefinitionClass::TaskDefinition),
            filter(Some("class=TASK_DEFINITION")).unwrap().class
        );
    }

    #[test]
    fn a_class_that_is_no_definition_class_is_refused() {
        for value in ["", "work_plan", "DECISION_MODULE", "TASK"] {
            refused(&format!("class={value}"));
        }
    }

    #[test]
    fn a_lifecycle_state_filter_names_one_of_the_five_states() {
        for state in LifecycleState::ALL {
            assert_eq!(
                Some(state),
                filter(Some(&format!("lifecycle_state={}", state.as_str())))
                    .unwrap()
                    .lifecycle_state
            );
        }
    }

    #[test]
    fn a_lifecycle_state_that_is_none_of_the_five_is_refused() {
        for value in ["", "unmanaged", "Published", "release-candidate"] {
            refused(&format!("lifecycle_state={value}"));
        }
    }

    #[test]
    fn the_filters_combine() {
        assert_eq!(
            Filter {
                namespace: Some("org.example".to_owned()),
                concept: Some("observe".to_owned()),
                class: Some(DefinitionClass::TaskDefinition),
                lifecycle_state: Some(LifecycleState::Published),
                dependency: None,
            },
            filter(Some(
                "namespace=org.example&concept=observe&class=TASK_DEFINITION&lifecycle_state=published&fetch=5"
            ))
            .unwrap()
        );
    }
}
