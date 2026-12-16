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

use std::collections::BTreeSet;
use std::sync::Arc;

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
use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind as PinKind;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

use crate::api::approvals::family;
use crate::api::binding;
use crate::api::definitions::{
    Finding, Loading, Stored, ValidationReport, store, stored, version_label,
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
                .filter(|pin| pin.kind == PinKind::OperationalTemplate)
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

/// Reads the stored definitions and modules, and fetches each OPT `body`
/// pins from the CDR acting for `principal`, failing with the CDS codes
/// [`cds::CDR`] and [`cds::UNAVAILABLE`] (master14, "Headers, Prefer and
/// errors").
async fn beside(api: &Shared, principal: &Principal, body: &[u8]) -> Result<Beside, ApiError> {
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
    let beside = beside(api, principal, body).await?;
    let loaded = checked(&beside, body, keyring)?.map_err(|failure| match failure {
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
        authentication: loaded.authentication().map(<[u8]>::to_vec),
        authors: authors.into_iter().collect(),
        templates: beside.templates,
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
    let beside = beside(api, principal, body).await?;
    let findings: Vec<Finding> = match checked(&beside, body, &keyring)? {
        Err(LoadFailure::Refused(error)) => error.refusals().iter().map(Finding::from).collect(),
        // NOTE: CDS 3.0.0 draft master10, "The evaluation service": other content under the identifier is no load check, so the report does not name it.
        Ok(_) | Err(LoadFailure::Conflict { .. }) => Vec::new(),
    };
    Ok(binding::read(&ValidationReport::of(&findings), None))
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
