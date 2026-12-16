// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A submitted definition read and checked: its authors, the templates it
//! names fetched from the CDR, and a dry run.

use super::rule_check::check;
use super::rule_check::definition_id;
use super::rule_check::stored_modules;
use super::rule_check::template_ids;
use super::{ValidationReport, stored, version_label};
use crate::api::approvals::family;
use crate::api::binding::{self};
use crate::api::error::{ApiError, Code, proc};
use crate::api::{Principal, Shared};
use axum::response::Response;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use std::collections::BTreeSet;

/// The identities `definition`'s `description` names as its authors.
pub(super) fn authors(definition: &ProcDefinition) -> Vec<String> {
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
pub(super) async fn fetch_templates(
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
pub(super) fn dry_run(query: Option<&str>) -> Result<bool, ApiError> {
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
pub(super) async fn validate(
    api: &Shared,
    principal: &Principal,
    body: &[u8],
) -> Result<Response, ApiError> {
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
pub(super) async fn checked(
    api: &Shared,
    body: &[u8],
) -> Result<(ProcDefinition, String, String), ApiError> {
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
pub(super) fn is_module(body: &[u8]) -> bool {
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
