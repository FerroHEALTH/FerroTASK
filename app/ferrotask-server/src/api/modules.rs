// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load of a decision module through `POST /definition`, the CDS 3.0.0
//! draft's `load_module`.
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
use ferrotask_cds::set::{LoadFailure, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::library::{self, StoredModule};
use ferrotask_tp::canonical::signed_form;
use openehr_cds::draft::cds_3_0::module::artefact_kind::ArtefactKind as PinKind;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

use crate::api::approvals::family;
use crate::api::binding;
use crate::api::definitions::{Loading, store, stored, version_label};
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
            .map_err(|error| ApiError::store(&error))?;
        let text = std::str::from_utf8(&form).map_err(|error| ApiError::store(&error))?;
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
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let definitions = stored(&mut conn).await?;
    let modules = library::modules(&mut conn)
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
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
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &definitions,
    };
    let mut set = loaded_set(&modules, &context)?;
    let text = std::str::from_utf8(body).map_err(|_not_text| {
        ApiError::new(proc::REQUEST, "the module is no UTF-8 text").in_cds()
    })?;
    let loaded = set.load(text, &context).map_err(|failure| match failure {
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
        templates,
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
/// other content is loaded under its identifier, [`proc::CDR`] when a
/// template cannot be fetched, and [`proc::UNAVAILABLE`].
pub(super) async fn load(
    api: &Shared,
    principal: &Principal,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Response, ApiError> {
    binding::no_committer(headers).map_err(ApiError::in_cds)?;
    let keyring = Arc::clone(&api.module_trust);
    let loading = load_module(api, principal, body, &keyring).await?;
    principal.authorise_as(family(ArtefactKind::Cds), &loading.id)?;
    store(api, principal, loading, headers)
        .await
        .map_err(ApiError::in_cds)
}
