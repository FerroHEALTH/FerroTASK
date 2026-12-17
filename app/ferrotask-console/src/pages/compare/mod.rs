// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The comparison of two loaded versions of one artefact,
//! `docs/architecture.md` section 12.
//!
//! The page reads both definitions at their REST addresses with the
//! person's token, as the server serves them, and draws a summary of the
//! changes and each change by its place, as a readable place and a JSON
//! pointer, with the earlier and the later value. With no version chosen
//! it compares with the last published version before this one. Only two
//! versions of one artefact compare; any other pair is refused before a
//! read. The page reads no instance and no patient's data, so it writes no
//! access record (section 11.5). No specification governs the page: our
//! own design.

pub mod changes;
pub mod versions;

use axum::extract::{Form, Path};
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::action_menu::{Act, Action};
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::empty::empty_quiet;
use ferrohealth_ui::view::form::Field;
use ferrohealth_ui::view::layout::{Arrangement, Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::path::path;
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{
    Crumb, Header, Stat, card, facts_row, or_none, page_heading, stat_card,
};
use ferrotask_operator_api::artefact::Artefact;
use ferrotask_operator_api::sort::{DefinitionKey, Key as _};
use http::StatusCode;

use self::changes::{Change, Kind, Step, Summary};
use crate::app::{Drawn, framed_page};
use crate::client::{CallError, MAX_FETCH};
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::{form, refused, select_input, submit};
use crate::paths::ARTEFACTS;
use crate::server::visit::Visit;

/// What the version choice posts: the version to compare with, the last
/// published one when none.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Asked {
    /// The complete identifier of the version to compare with.
    with: Option<String>,
}

/// `GET` and `POST /definitions/{id}/compare`: the changes from the
/// version the request names, or the last published one, to the artefact
/// loaded under `id`.
pub async fn page(visit: Visit, Path(id): Path<String>, Form(asked): Form<Asked>) -> Response {
    let locale = visit.locale();
    let chosen = asked.with.filter(|with| !with.is_empty());
    if let Some(with) = &chosen
        && !versions::same_artefact(&id, with)
    {
        let refusal = notice_text(
            Tone::Bad,
            Announce::Alert,
            tr(locale, Msg::CompareUnrelated),
        );
        let content = stack_at(Gap::Loose, heading(locale, &id).then(refusal));
        return framed_page(
            &visit,
            Drawn::new(tr(locale, Msg::CompareTitle), content)
                .with_status(StatusCode::UNPROCESSABLE_ENTITY),
        );
    }
    let client = visit.state().ferrotask();
    let later = match client.definition(&visit.token, &id).await {
        Ok(later) => later,
        Err(error) => return refused(&visit, &error),
    };
    let loaded = match loaded(&visit).await {
        Ok(loaded) => loaded,
        Err(error) => return refused(&visit, &error),
    };
    let ids = || loaded.iter().map(|artefact| artefact.declared_id.as_str());
    let base = chosen.or_else(|| versions::last_published(&id, ids()).map(str::to_owned));
    let picker = picker(locale, &id, (&loaded, base.as_deref()));
    let Some(base) = base else {
        let none = card(
            tr(locale, Msg::CompareChanges),
            empty_quiet(
                Glyph::GIT_COMPARE,
                tr(locale, Msg::CompareNoPublished),
                tr(locale, Msg::CompareNoPublishedLine),
            ),
        );
        let content = stack_at(Gap::Loose, heading(locale, &id).then(picker).then(none));
        return framed_page(&visit, Drawn::new(tr(locale, Msg::CompareTitle), content));
    };
    let earlier = match client.definition(&visit.token, &base).await {
        Ok(earlier) => earlier,
        Err(error) => return refused(&visit, &error),
    };
    let found = match changes::changes(&earlier.definition, &later.definition) {
        Ok(found) => found,
        Err(_unreadable) => {
            let refusal = notice_text(
                Tone::Bad,
                Announce::Alert,
                tr(locale, Msg::CompareUnreadable),
            );
            let content = stack_at(Gap::Loose, heading(locale, &id).then(refusal));
            return framed_page(
                &visit,
                Drawn::new(tr(locale, Msg::CompareTitle), content)
                    .with_status(StatusCode::BAD_GATEWAY),
            );
        }
    };
    let sides = facts_row(vec![
        (
            tr(locale, Msg::CompareBefore),
            side(locale, &earlier.artefact),
        ),
        (tr(locale, Msg::CompareAfter), side(locale, &later.artefact)),
    ]);
    let content = stack_at(
        Gap::Loose,
        heading(locale, &id)
            .then(picker)
            .then(sides)
            .then(summary(locale, Summary::of(&found)))
            .then(change_table(locale, &found)),
    );
    framed_page(&visit, Drawn::new(tr(locale, Msg::CompareTitle), content))
}

/// Reads every artefact the person's grant lists, page by page.
///
/// The listing pages before the grant applies, so a short page does not
/// end it; an empty one does.
async fn loaded(visit: &Visit) -> Result<Vec<Artefact>, CallError> {
    let client = visit.state().ferrotask();
    let mut all = Vec::new();
    let mut offset = 0_u32;
    loop {
        let page = client
            .artefacts(&visit.token, DefinitionKey::DEFAULT, offset, MAX_FETCH)
            .await?;
        if page.is_empty() {
            return Ok(all);
        }
        all.extend(page);
        let Some(next) = offset.checked_add(MAX_FETCH) else {
            return Ok(all);
        };
        offset = next;
    }
}

/// The page's heading over the artefact `id`, leading back to it.
fn heading(locale: &Locale, id: &str) -> Html {
    page_heading(
        locale,
        Header {
            title: tr(locale, Msg::CompareTitle).into(),
            subtitle: Some(
                tr_with(locale, Msg::CompareLead, &[("value", id.to_owned().into())]).into(),
            ),
            crumbs: vec![
                Crumb::new(tr(locale, Msg::Artefacts), ARTEFACTS),
                Crumb::new(id.to_owned(), crate::paths::artefact(id)),
            ],
            ..Header::default()
        },
        ActionGroup::primary(Action::new(
            Some(Glyph::ARROW_LEFT),
            tr(locale, Msg::CompareBack),
            Act::Link(crate::paths::artefact(id)),
        )),
    )
}

/// The form that chooses the version to compare `id` with among the
/// artefacts `loaded`, `chosen` selected.
fn picker(locale: &Locale, id: &str, (loaded, chosen): (&[Artefact], Option<&str>)) -> Html {
    let others = versions::others(
        id,
        loaded.iter().map(|artefact| artefact.declared_id.as_str()),
    );
    let mut options: Vec<(&str, String)> = Vec::new();
    if chosen.is_none() {
        options.push(("", tr(locale, Msg::NoChoice)));
    }
    if chosen == Some(id) {
        options.push((id, id.to_owned()));
    }
    options.extend(others.iter().map(|other| (*other, (*other).to_owned())));
    let body = if options.iter().all(|(value, _)| value.is_empty()) {
        Html::text(tr(locale, Msg::CompareNoOther))
    } else {
        form(
            &crate::paths::artefact_compare(id),
            Field::new("compare-with", tr(locale, Msg::CompareWith))
                .view(select_input(
                    "compare-with",
                    "with",
                    &options,
                    chosen.unwrap_or_default(),
                ))
                .then(submit(
                    Variant::Secondary,
                    &tr(locale, Msg::CompareSubmit),
                    None,
                )),
        )
    };
    card(tr(locale, Msg::CompareVersions), body)
}

/// One side of the comparison: its identifier and its approval state.
fn side(locale: &Locale, artefact: &Artefact) -> Html {
    Html::text(&artefact.declared_id)
        .then(Html::text(" "))
        .then(crate::pages::artefacts::approval_state(
            locale,
            artefact.approval_state,
        ))
}

/// The count of each kind of change, or the words that there is none.
fn summary(locale: &Locale, summary: Summary) -> Html {
    if summary == Summary::default() {
        return card(
            tr(locale, Msg::CompareChanges),
            empty_quiet(
                Glyph::CHECK,
                tr(locale, Msg::CompareSame),
                tr(locale, Msg::CompareSameLine),
            ),
        );
    }
    let stat = |glyph, count: usize, words| {
        stat_card(Stat {
            glyph,
            value: count.to_string(),
            label: tr(locale, words).into(),
            href: None,
        })
    };
    Arrangement::StatGrid.wrap(Html::join([
        stat(Glyph::PLUS, summary.added, Msg::CompareAdded),
        stat(Glyph::MINUS, summary.removed, Msg::CompareRemoved),
        stat(Glyph::PENCIL, summary.changed, Msg::CompareChanged),
    ]))
}

/// The mark and the words of a kind of change.
fn kind_mark(locale: &Locale, kind: Kind) -> Html {
    let (mark, words) = match kind {
        Kind::Added => (Mark::Ok, Msg::CompareAdded),
        Kind::Removed => (Mark::Bad, Msg::CompareRemoved),
        Kind::Changed => (Mark::Warn, Msg::CompareChanged),
        Kind::Reordered => (Mark::Warn, Msg::CompareReordered),
    };
    state(mark, tr(locale, words), None)
}

/// The readable place of a change, its steps joined.
fn place(locale: &Locale, steps: &[Step]) -> String {
    if steps.is_empty() {
        return tr(locale, Msg::CompareRoot);
    }
    steps
        .iter()
        .map(|step| match step {
            Step::Member(name) | Step::Keyed(name) => name.clone(),
            Step::Position(position) => tr_with(
                locale,
                Msg::ComparePosition,
                &[("count", position.to_string().into())],
            ),
        })
        .collect::<Vec<_>>()
        .join(" \u{203a} ")
}

/// The table of every change, in the order the comparison found them.
fn change_table(locale: &Locale, found: &[Change]) -> Html {
    if found.is_empty() {
        return Html::empty();
    }
    let columns = [
        Column::text("place", tr(locale, Msg::ColumnPlace)),
        Column::text("pointer", tr(locale, Msg::ColumnPointer)),
        Column::text("change", tr(locale, Msg::ColumnChange)),
        Column::text("before", tr(locale, Msg::CompareBefore)),
        Column::text("after", tr(locale, Msg::CompareAfter)),
    ];
    let [_, pointer, kind, before, after] = &columns;
    let rows = found.iter().map(|change| {
        Html::raw(format!(
            "<tr>{}{}{}{}{}</tr>",
            title_cell(None, None, Html::text(place(locale, &change.place)), None),
            cell(pointer, path(&change.pointer)),
            cell(kind, kind_mark(locale, change.kind)),
            cell(
                before,
                or_none(locale, change.before.clone().unwrap_or_default())
            ),
            cell(
                after,
                or_none(locale, change.after.clone().unwrap_or_default())
            ),
        ))
    });
    let caption = tr(locale, Msg::CompareChanges);
    data_table(
        DataTable::new(&caption, &columns, Body::Rows(Html::join(rows))).with_shape(Shape::Wide),
    )
}
