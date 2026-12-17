// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load of a decision module through `POST /definition`, the CDS 3.0.0
//! draft's load, and its dry run `validate_module` through
//! `POST /definition?dry_run=true`.
//!
//! A decision module loads by every load check of the draft (master13)
//! against the OPTs it pins, beside the stored definitions and modules, each
//! stored module loaded from its canonical form with its `authentication`,
//! and is stored as [`super::definitions`] stores an artefact.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::{LoadFailure, LoadedModule, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::library::{self, StoredModule};
use ferrotask_tp::canonical::signed_form;
use openehr_cds::draft::cds_3_0::module::artefact_kind;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

use crate::api::approvals::{artefact, family};
use crate::api::binding;
use crate::api::definitions::{
    Finding, Loading, Stored, store, stored, validation_report, version_label,
};
use crate::api::error::{ApiError, Terminology, cds, proc};
use crate::api::{Principal, Shared};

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
                .filter(|pin| pin.kind == artefact_kind::ArtefactKind::OperationalTemplate)
                .map(|pin| pin.id)
                .collect()
        },
    )
}

/// The set of the stored decision modules, each loaded from its JSON form
/// with its `authentication`.
fn loaded_set(modules: &[StoredModule], context: &LoadContext<'_>) -> Result<ModuleSet, ApiError> {
    let mut set = ModuleSet::default();
    for stored in modules {
        let form = signed_form(&stored.canonical, stored.authentication.as_deref())
            .map_err(|error| ApiError::store(&error).in_cds())?;
        let text = std::str::from_utf8(&form).map_err(|error| ApiError::store(&error).in_cds())?;
        set.load(text, context).map_err(|failure| {
            tracing::error!(error = %failure, "a stored decision module no longer loads");
            ApiError::new(
                proc::UNAVAILABLE,
                "a stored decision module no longer loads",
            )
            .in_cds()
        })?;
    }
    Ok(set)
}

/// What the load checks of a module run beside: the stored definitions
/// and modules, and the OPTs the module pins, fetched from the CDR.
struct Beside {
    definitions: Stored,
    modules: Vec<StoredModule>,
    templates: Vec<(String, Vec<u8>)>,
    artefacts: Artefacts,
}

/// Fetches each OPT `body` pins from the CDR acting for `principal`,
/// failing with [`cds::CDR`] (master14, "Headers, Prefer and errors"); a
/// template fetch reaches no patient data (section 11.5).
async fn pinned(principal: &Principal, body: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ApiError> {
    let mut templates = Vec::new();
    for template_id in pinned_templates(body) {
        let fetched = principal
            .cdr
            .template(&TemplateId::Adl14(template_id.clone()))
            .await
            .map_err(|error| ApiError::cdr(&error).in_cds())?;
        let (Template::Adl14(text) | Template::Adl2(text)) = fetched;
        templates.push((template_id, text.into_bytes()));
    }
    Ok(templates)
}

/// Reads the stored definitions and modules, beside which a module whose
/// fetched OPTs are `templates` is checked, failing with
/// [`cds::UNAVAILABLE`] (master14, "Headers, Prefer and errors").
async fn beside(api: &Shared, templates: Vec<(String, Vec<u8>)>) -> Result<Beside, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let definitions = stored(&mut conn).await.map_err(ApiError::in_cds)?;
    let modules = library::modules(&mut conn)
        .await
        .map_err(|error| ApiError::store(&error).in_cds())?;
    drop(conn);
    let mut served: Vec<Vec<u8>> = templates.iter().map(|(_, bytes)| bytes.clone()).collect();
    for module in &modules {
        for opt in &module.templates {
            if !served.contains(opt) {
                served.push(opt.clone());
            }
        }
    }
    let artefacts = Artefacts::new(served).map_err(|error| {
        ApiError::new(
            proc::CDR,
            format!("the templates the CDR served do not read: {error}"),
        )
        .in_cds()
    })?;
    Ok(Beside {
        definitions,
        modules,
        templates,
        artefacts,
    })
}

/// Runs every load check of the CDS 3.0.0 draft (master13) on the module
/// `body` beside `beside`, with the deployment's trusted `keyring`; the
/// outcome of the checks, or the error that kept them from running.
fn checked(
    beside: &Beside,
    body: &[u8],
    keyring: &Keyring,
) -> Result<Result<Arc<LoadedModule>, LoadFailure>, ApiError> {
    let context = LoadContext {
        keyring,
        artefacts: &beside.artefacts,
        definitions: &beside.definitions,
    };
    let mut set = loaded_set(&beside.modules, &context)?;
    let text = std::str::from_utf8(body).map_err(|_not_text| {
        ApiError::new(proc::REQUEST, "the module is no UTF-8 text").in_cds()
    })?;
    Ok(set.load(text, &context))
}

/// The refusal of a module that does not load: `422` with every `L-` code
/// and its JSON pointer, or [`cds::IDENTIFIER`] when other content is
/// loaded under its identifier (master14, rule C5).
fn refused(failure: LoadFailure) -> ApiError {
    match failure {
        LoadFailure::Refused(error) => ApiError::checks(
            Terminology::Cds,
            "the decision module fails one or more load checks",
            error
                .refusals()
                .iter()
                .map(|refusal| {
                    (
                        refusal.code.to_string(),
                        format!("{} {}: {}", refusal.code, refusal.pointer, refusal.detail),
                    )
                })
                .collect(),
        ),
        LoadFailure::Conflict { .. } => ApiError::new(
            cds::IDENTIFIER,
            "other content is loaded under the module's identifier",
        ),
    }
}

/// Loads the decision module `body` by every load check of the CDS 3.0.0
/// draft (master13) against the OPTs it pins, fetched from the CDR acting
/// for `principal`, beside the stored definitions and modules, with the
/// deployment's trusted `keyring`.
async fn load_module(
    api: &Shared,
    principal: &Principal,
    body: &[u8],
    keyring: &Keyring,
) -> Result<Loading, ApiError> {
    let beside = beside(api, pinned(principal, body).await?).await?;
    let loaded = checked(&beside, body, keyring)?.map_err(refused)?;
    let module = loaded.module();
    Ok(Loading {
        kind: ArtefactKind::Cds,
        id: module.id.value.clone(),
        version: version_label(&loaded.id().version),
        canonical: loaded.canonical().to_vec(),
        authentication: loaded.authentication().map(<[u8]>::to_vec),
        authors: crate::approval::authors(module.description.as_deref()),
        templates: beside.templates,
        dependencies: Vec::new(),
    })
}

/// `POST /definition` of a decision module: loads and stores it.
///
/// Every load check of the CDS 3.0.0 draft runs against the OPTs the module
/// pins, a `published` one loads only when its signature verifies under the
/// deployment's trusted keys, and the module is stored with its journal
/// entry.
///
/// # Errors
///
/// `422` with every `L-` code the module fails, [`cds::IDENTIFIER`] when
/// other content is loaded under its identifier, [`cds::CDR`] when a
/// template cannot be fetched, and [`cds::UNAVAILABLE`] when the store
/// cannot be read.
pub(super) async fn load(
    api: &Shared,
    principal: &Principal,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Response, ApiError> {
    binding::no_committer(headers).map_err(ApiError::in_cds)?;
    let keyring = Arc::clone(&api.artefact_trust);
    let loading = load_module(api, principal, body, &keyring).await?;
    principal.authorise_as(family(ArtefactKind::Cds), &loading.id)?;
    store(api, principal, loading, headers)
        .await
        .map_err(ApiError::in_cds)
}

/// The `id` `body` declares, read loosely so a module that fails a load
/// check still names the resource it is checked for; empty when it
/// declares none, which only a grant on every module covers.
fn declared(body: &[u8]) -> String {
    #[derive(serde::Deserialize)]
    struct Declared {
        id: Option<Id>,
    }
    #[derive(serde::Deserialize)]
    struct Id {
        value: String,
    }
    // NOTE: CDS 3.0.0 draft master10, "The evaluation service": validate_module is never refused for the module's content, so a body that does not read names no module.
    serde_json::from_slice::<Declared>(body)
        .ok()
        .and_then(|declared| declared.id)
        .map_or_default(|id| id.value)
}

/// `POST /definition?dry_run=true` of a decision module, the CDS 3.0.0
/// draft's `validate_module`: every load check runs as [`load`] runs it,
/// and the answer is the `VALIDATION_REPORT` of every failing check, empty
/// when the module would load. Nothing is stored or journalled.
///
/// # Errors
///
/// [`cds::FORBIDDEN`] when the grant does not cover the module,
/// [`cds::REQUEST`] for a body that is no UTF-8 text, [`cds::CDR`] when a
/// template cannot be fetched, and [`cds::UNAVAILABLE`].
pub(super) async fn validate(
    api: &Shared,
    principal: &Principal,
    body: &[u8],
) -> Result<Response, ApiError> {
    principal.authorise_as(family(ArtefactKind::Cds), &declared(body))?;
    let keyring = Arc::clone(&api.artefact_trust);
    let beside = beside(api, pinned(principal, body).await?).await?;
    let findings: Vec<Finding> = match checked(&beside, body, &keyring)? {
        Err(LoadFailure::Refused(error)) => error.refusals().iter().map(Finding::from).collect(),
        // NOTE: CDS 3.0.0 draft master10, "The evaluation service": other content under the identifier is no load check, so the report does not name it.
        Ok(_) | Err(LoadFailure::Conflict { .. }) => Vec::new(),
    };
    Ok(binding::read(&validation_report(&findings), None))
}

impl From<&ferrotask_cds::refusal::Refusal> for Finding {
    fn from(refusal: &ferrotask_cds::refusal::Refusal) -> Self {
        Self {
            terminology: Terminology::Cds,
            rule: refusal.code.to_string(),
            invariant: None,
            path: refusal.pointer.clone(),
            reason: refusal.detail.clone(),
        }
    }
}

/// Answers the `TEST_REPORT` of every test case of `loaded`, run by
/// FerroTASK's engine (CDS 3.0.0 draft master10, `run_tests`).
async fn tested(loaded: &LoadedModule) -> Response {
    let report = ferrotask_cds::suite::report(loaded, &crate::evaluation::suite_engine()).await;
    binding::read(&report, None)
}

/// `POST /test_report` of a decision module that is not loaded, the CDS
/// 3.0.0 draft's `run_tests`: every load check runs as [`load`] runs it,
/// then every test case of the module (master11). Nothing is stored or
/// journalled, and no EHR is read, since a case's compositions are its EHR.
///
/// # Errors
///
/// [`cds::FORBIDDEN`] when the grant does not cover the module,
/// [`cds::REQUEST`] for a body that is no UTF-8 text, `422` with every
/// `L-` code the module fails, [`cds::IDENTIFIER`] when other content is
/// loaded under its identifier, [`cds::CDR`] when a template cannot be
/// fetched, and [`cds::UNAVAILABLE`].
pub(super) async fn test_posted(
    api: Shared,
    principal: Principal,
    body: Bytes,
) -> Result<Response, ApiError> {
    principal
        .authorise_as(family(ArtefactKind::Cds), &declared(&body))
        .map_err(ApiError::in_cds)?;
    let keyring = Arc::clone(&api.artefact_trust);
    let beside = beside(&api, pinned(&principal, &body).await?).await?;
    let loaded = checked(&beside, &body, &keyring)?.map_err(refused)?;
    Ok(tested(&loaded).await)
}

/// `GET /definition/{definition_id}/test_report`, the CDS 3.0.0 draft's
/// `run_tests` of the decision module loaded under its complete identifier,
/// with the OPTs stored beside it: no EHR and no template is read from the
/// CDR.
///
/// # Errors
///
/// [`cds::NOT_FOUND`] when none is loaded, [`cds::FORBIDDEN`] when the
/// grant does not cover it, [`cds::REQUEST`] for a work plan or task
/// definition, which has no test case, and [`cds::UNAVAILABLE`] when the
/// store cannot be read or the stored module no longer loads.
pub(super) async fn test_loaded(
    api: Shared,
    principal: Principal,
    Path(definition_id): Path<String>,
) -> Result<Response, ApiError> {
    let stored = artefact(&api, &principal, &definition_id)
        .await
        .map_err(ApiError::in_cds)?;
    if stored.kind != ArtefactKind::Cds {
        return Err(ApiError::new(
            cds::REQUEST,
            "only a decision module has test cases",
        ));
    }
    let form = signed_form(&stored.canonical, stored.authentication.as_deref())
        .map_err(|error| ApiError::store(&error).in_cds())?;
    let keyring = Arc::clone(&api.artefact_trust);
    let beside = beside(&api, Vec::new()).await?;
    let loaded = checked(&beside, &form, &keyring)?.map_err(|failure| {
        tracing::error!(error = %failure, "a stored decision module no longer loads");
        ApiError::new(cds::UNAVAILABLE, "a stored decision module no longer loads")
    })?;
    Ok(tested(&loaded).await)
}
