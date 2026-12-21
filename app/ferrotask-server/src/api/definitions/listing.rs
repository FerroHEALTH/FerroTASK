// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `GET /definition`, `list_definitions` of the PROC 2.0.0 draft's
//! "Definition operations": the artefacts the grant covers, narrowed by the
//! draft's filters and paged in the store.

use axum::extract::RawQuery;
use axum::response::Response;
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::DefinitionKey;
use ferrotask_store::library::{self, Filter};
use ferrotask_tp::id;

use super::described;
use crate::api::approvals::family;
use crate::api::binding::{self, Page};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};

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
/// `dependency`, a complete `DEFINITION_ID`, and `kind`, `tp` or `cds`.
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
            // NOTE: no specification governs this: our own design; `kind` tells the decision modules from the definitions in the one tree (section 11.1).
            "kind" => {
                filter.kind = Some(ArtefactKind::named(&value).ok_or_else(|| refused(name))?);
            }
            "namespace" | "concept" | "dependency" => return Err(refused(name)),
            _ => {}
        }
    }
    Ok(filter)
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::definition_class::DefinitionClass;
    use ferrotask_operator_api::lifecycle::LifecycleState;
    use ferrotask_operator_api::settings::schema::ArtefactKind;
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
    fn a_kind_filter_names_one_of_the_two_kinds() {
        for kind in [ArtefactKind::Tp, ArtefactKind::Cds] {
            assert_eq!(
                Some(kind),
                filter(Some(&format!("kind={}", kind.name()))).unwrap().kind
            );
        }
    }

    #[test]
    fn a_kind_that_is_neither_kind_is_refused() {
        for value in ["", "TP", "module", "plan"] {
            refused(&format!("kind={value}"));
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
                kind: Some(ArtefactKind::Tp),
            },
            filter(Some(
                "namespace=org.example&concept=observe&class=TASK_DEFINITION&lifecycle_state=published&kind=tp&fetch=5"
            ))
            .unwrap()
        );
    }
}
