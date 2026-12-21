// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definitions lists, All definitions, Work plans, Decision modules
//! and Task definitions, and a definition's page (`docs/architecture.md`
//! section 12, "Definitions").
//!
//! Each list reads `GET /definition` with its kind and the lifecycle state
//! asked for, and a definition's page reads its artefact, approval records
//! and load report; none shows an execution or patient data.

use axum::extract::RawQuery;
use ferrotask_operator_api::artefact::{Artefact, Described};
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::sort::{DefinitionKey, Direction, Key as _, Sort};
use http::StatusCode;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::ferrotask::definitions::{DeclaredId, DefinitionFilter};
use crate::ferrotask::{AccessToken, Ferrotask};
use crate::views::definition::{self, Automation, Body, Heading, NextStep, PageTab, RecordKind};
use crate::views::definitions::{Definition, Kind, Listed, Listing, Tab};
use crate::views::executions::Order;
use crate::views::operator::{Signed, Subject};
use crate::views::page_size::PageSize;
use crate::views::part::Part;

/// The last zero-based page a list's address may name, so its offset stays
/// bounded.
const MAX_PAGE: u32 = 1000;

/// What a list's address asks for.
#[derive(Debug, Default)]
struct Asked {
    lifecycle: Option<LifecycleState>,
    key: Option<String>,
    order: Option<String>,
    page: Option<u32>,
    size: Option<PageSize>,
}

/// Reads a list's query string; `None` for a name or value it does not
/// admit, or a name given twice.
fn asked(query: Option<&str>) -> Option<Asked> {
    let mut asked = Asked::default();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "lifecycle" if asked.lifecycle.is_none() => {
                asked.lifecycle = Some(LifecycleState::named(&value)?);
            }
            "sort" if asked.key.is_none() => asked.key = Some(value.into_owned()),
            "order" if asked.order.is_none() => asked.order = Some(value.into_owned()),
            "page" if asked.page.is_none() => {
                asked.page = Some(value.parse().ok().filter(|page| *page <= MAX_PAGE)?);
            }
            "size" if asked.size.is_none() => asked.size = Some(PageSize::named(&value)?),
            _ => return None,
        }
    }
    Some(asked)
}

/// `GET /definitions/{tab?}`: one page of the artefacts of a tab, every
/// artefact on `/definitions`.
///
/// # Errors
/// Answers `404` for a tab the lists do not have, and `400` for a query
/// they do not admit: an unknown name, a name given twice, a lifecycle
/// state outside the five, an unknown sort or order, a page past `MAX_PAGE`
/// or a size the table does not offer.
pub async fn index(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Params(segment): Params<Option<String>>,
    RawQuery(query): RawQuery,
) -> laravel::Result<Page> {
    let tab = match segment.as_deref() {
        None => Tab::All,
        Some(segment) => Tab::named(segment).or_abort(404)?,
    };
    let asked = asked(query.as_deref()).or_abort(400)?;
    let sort = Sort::<DefinitionKey>::read(asked.key.as_deref(), asked.order.as_deref())
        .ok()
        .or_abort(400)?;
    let page = asked.page.unwrap_or_default();
    let size = asked.size.unwrap_or_default();
    let rows = u32::from(size.rows());
    let offset = page * rows;
    let read = ferrotask
        .definitions(
            &token,
            &tab.filter(asked.lifecycle),
            sort,
            (offset, rows + 1),
        )
        .await;
    let listing = Listing {
        tab,
        lifecycle: asked.lifecycle,
        order: Order {
            key: sort.key.as_str(),
            descending: sort.direction == Direction::Descending,
        },
        page,
        size,
        listed: Part::of("definitions", read, |read| {
            Listed::of(read, usize::from(size.rows()))
        }),
    };
    Ok(inertia::render(
        "Definitions/Index",
        props! { listing => listing },
    ))
}

/// The order of the History tab and the Overview's lists, latest first.
const LATEST_FIRST: Sort<DefinitionKey> = Sort {
    key: DefinitionKey::Uploaded,
    direction: Direction::Descending,
};

/// The other versions the History tab lists at most.
const VERSIONS: u32 = 50;

/// The work plans the Overview lists as using a task definition or
/// decision module at most.
const USED_BY: u32 = 50;

/// `GET /definition/{id}/{tab?}`: a definition's page on one tab, the
/// Overview when it names none.
///
/// # Errors
/// Answers `404` for an identifier no identifier spells, one nothing is
/// loaded under, or a tab the page does not have.
pub async fn show(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Subject(subject): Subject,
    Params((segment, tab)): Params<(String, Option<PageTab>)>,
) -> laravel::Result<Page> {
    let id = DeclaredId::named(&segment).or_abort(404)?;
    let tab = tab.unwrap_or_default();
    let read = ferrotask.definition(&token, &id).await;
    if let Err(error) = &read
        && error.status() == Some(StatusCode::NOT_FOUND)
    {
        laravel::abort!(404);
    }
    let page = match read {
        Ok((described, tag)) => {
            let heading = Heading::of(&described);
            let authored = subject
                .as_ref()
                .is_some_and(|subject| described.artefact.authors.contains(subject));
            let confirms = async {
                if heading.next == NextStep::Approve {
                    let read = ferrotask.load_report(&token, &id).await;
                    Some(Part::of("load report", read, definition::confirms))
                } else {
                    None
                }
            };
            let (body, confirms) = tokio::join!(
                body(&ferrotask, &token, &id, tab, &heading, &described),
                confirms,
            );
            definition::Page {
                tab,
                definition: Part::Read { value: heading },
                tag,
                authored,
                confirms,
                body: Some(body),
            }
        }
        Err(error) => definition::Page {
            tab,
            definition: Part::of("definition", Err::<Heading, _>(error), |heading| heading),
            tag: None,
            authored: false,
            confirms: None,
            body: None,
        },
    };
    Ok(inertia::render("Definitions/Show", props! { page => page }))
}

/// The body of the tab `tab` of the definition `heading` heads.
async fn body(
    ferrotask: &Ferrotask,
    token: &AccessToken,
    id: &DeclaredId,
    tab: PageTab,
    heading: &Heading,
    described: &Described,
) -> Body {
    let listed = |read: Vec<Artefact>| read.into_iter().map(Definition::from).collect();
    match tab {
        PageTab::Overview => {
            let used_by = if heading.definition.kind == Some(Kind::WorkPlan) {
                None
            } else {
                let filter = DefinitionFilter {
                    dependency: Some(id.as_str().to_owned()),
                    ..DefinitionFilter::default()
                };
                let read = ferrotask
                    .definitions(token, &filter, LATEST_FIRST, (0, USED_BY))
                    .await;
                Some(Part::of("used by", read, listed))
            };
            Body::Overview { used_by }
        }
        PageTab::Approvals => Body::Approvals {
            records: Part::of(
                "approvals",
                ferrotask.approvals(token, id).await,
                definition::records,
            ),
        },
        PageTab::Automation => {
            let (report, approvals) = tokio::join!(
                ferrotask.load_report(token, id),
                ferrotask.approvals(token, id),
            );
            Body::Automation {
                report: Part::of("load report", report, |report| {
                    Automation::of(report, described)
                }),
                grants: Part::of("approvals", approvals, |read| {
                    definition::records(read)
                        .into_iter()
                        .filter(|record| record.kind == RecordKind::Grant && record.in_force)
                        .collect()
                }),
            }
        }
        PageTab::History => {
            let versions = async {
                match heading.versions() {
                    Some(filter) => {
                        let read = ferrotask
                            .definitions(token, &filter, LATEST_FIRST, (0, VERSIONS))
                            .await;
                        Part::of("versions", read, listed)
                    }
                    None => Part::Read {
                        value: vec![heading.definition.clone()],
                    },
                }
            };
            let (versions, approvals) = tokio::join!(versions, ferrotask.approvals(token, id));
            Body::History {
                versions,
                records: Part::of("approvals", approvals, definition::records),
            }
        }
    }
}
