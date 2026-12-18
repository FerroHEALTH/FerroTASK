// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's pages and the posts that act on them.
//!
//! Each handler reads its request once, calls the FerroTASK server, and
//! draws its page whole from FerroUI's components. A post that changes
//! state answers `303 See Other` to its page, whose `done` query names the
//! outcome the page draws as a toast; a refused change answers its own post
//! with the page, the posted fields and the failing field paths (FerroUI
//! `docs/consoles.md`, "How a console builds"). A refusal is drawn in the
//! console's own words: no page draws the server's error body. No
//! specification governs the console's pages: our own design.

use std::fmt::Write as _;

use axum::extract::{Form, FromRequest, FromRequestParts as _, Request};
use axum::response::{IntoResponse as _, Redirect, Response};
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::{Locale, Message};
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::table::model::{self, Noun, OpenWindow, Paging, StateSource};
use ferrohealth_ui::table::pager::{Listing, PostTo, post_open_pager};
use ferrohealth_ui::table::view::Sorting;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::button::{Variant, label};
use ferrohealth_ui::view::error_page::{ErrorPage, Status, Way, error_page};
use ferrohealth_ui::view::session::sign_in_address;
use ferrohealth_ui::view::toast::Flash;
use ferrotask_operator_api::sort::{Direction, Key, Sort};
use http::StatusCode;
use serde::de::DeserializeOwned;

use crate::app::{Drawn, framed_page};
use crate::client::CallError;
use crate::locale::messages::Msg;
use crate::locale::{catalog, tr};
use crate::paths::{ARTEFACTS, INSTANCES, UNRENEWED};
use crate::server::visit::{Guest, Visit};

pub mod approvals;
pub mod artefacts;
pub mod authoring;
pub mod compare;
pub mod definition;
pub mod halts;
pub mod instances;
pub mod lifecycle;
pub mod operations;
pub mod plan_graph;
pub mod preferences;
pub mod queues;
pub mod settings;
pub mod sign_in;
pub mod task_definitions;

/// The outcome of a post, which its redirect names in `done` and the next
/// page draws as a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    /// A change in the safe direction took effect.
    Applied,
    /// A change request waits for its approver.
    Proposed,
    /// A change request was approved.
    Approved,
    /// A change request was refused.
    Refused,
    /// A change request was withdrawn.
    Withdrawn,
    /// The value changed since the page was drawn.
    Stale,
    /// A halt was set.
    Halted,
    /// A halt was lifted.
    Lifted,
    /// A held commit point was released.
    Released,
    /// A held commit point was discarded.
    Discarded,
    /// The CDR already held a commit point, so it is recorded as committed.
    Committed,
    /// A commit point in `commit pending` is due now.
    Retried,
    /// An artefact moved to another lifecycle state.
    Moved,
    /// A version of an artefact was loaded.
    Loaded,
    /// An artefact was approved.
    Recorded,
    /// A grant was recorded on an artefact.
    Granted,
    /// A grant was withdrawn.
    Ungranted,
    /// An artefact was retired.
    Retired,
}

impl Done {
    /// Every outcome, with the key its redirect names it by.
    const ALL: [(Self, &'static str); 18] = [
        (Self::Applied, "applied"),
        (Self::Proposed, "proposed"),
        (Self::Approved, "approved"),
        (Self::Refused, "refused"),
        (Self::Withdrawn, "withdrawn"),
        (Self::Stale, "stale"),
        (Self::Halted, "halted"),
        (Self::Lifted, "lifted"),
        (Self::Released, "released"),
        (Self::Discarded, "discarded"),
        (Self::Committed, "committed"),
        (Self::Retried, "retried"),
        (Self::Moved, "moved"),
        (Self::Loaded, "loaded"),
        (Self::Recorded, "recorded"),
        (Self::Granted, "granted"),
        (Self::Ungranted, "ungranted"),
        (Self::Retired, "retired"),
    ];

    /// The key the redirect names the outcome by.
    fn key(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(done, _)| *done == self)
            .map_or("", |(_, key)| key)
    }

    /// The outcome the key `key` names.
    fn named(key: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, named)| *named == key)
            .map(|(done, _)| *done)
    }

    /// The toast of the outcome in `guest`'s locale.
    fn flash(self, guest: &Guest) -> Flash {
        let (tone, msg) = match self {
            Self::Applied => (Tone::Ok, Msg::DoneApplied),
            Self::Proposed => (Tone::Ok, Msg::DoneProposed),
            Self::Approved => (Tone::Ok, Msg::DoneApproved),
            Self::Refused => (Tone::Ok, Msg::DoneRefused),
            Self::Withdrawn => (Tone::Ok, Msg::DoneWithdrawn),
            Self::Stale => (Tone::Warn, Msg::DoneStale),
            Self::Halted => (Tone::Ok, Msg::DoneHalted),
            Self::Lifted => (Tone::Ok, Msg::DoneLifted),
            Self::Released => (Tone::Ok, Msg::DoneReleased),
            Self::Discarded => (Tone::Ok, Msg::DoneDiscarded),
            Self::Committed => (Tone::Info, Msg::DoneCommitted),
            Self::Retried => (Tone::Ok, Msg::DoneRetried),
            Self::Moved => (Tone::Ok, Msg::DoneMoved),
            Self::Loaded => (Tone::Ok, Msg::DoneLoaded),
            Self::Recorded => (Tone::Ok, Msg::DoneRecorded),
            Self::Granted => (Tone::Ok, Msg::DoneGranted),
            Self::Ungranted => (Tone::Ok, Msg::DoneUngranted),
            Self::Retired => (Tone::Ok, Msg::DoneRetired),
        };
        Flash::new(tone, tr(&guest.locale, msg))
    }
}

/// The `303 See Other` to `page` naming the outcome `done`.
#[must_use]
pub fn done(page: &str, done: Done) -> Response {
    Redirect::to(&format!("{page}?done={}", done.key())).into_response()
}

/// The toast of the outcome the request's `done` names, if it names one.
#[must_use]
pub fn flash(guest: &Guest) -> Option<Flash> {
    guest
        .query_value("done")
        .and_then(|key| Done::named(&key))
        .map(|done| done.flash(guest))
}

/// Answers a call that brought back no document, in the console's own
/// words.
///
/// A token the server no longer takes leads to the sign-in, a refusal of
/// the operator's scope or role is the forbidden page, and the server's
/// body is never drawn.
#[must_use]
pub fn refused(visit: &Visit, error: &CallError) -> Response {
    let locale = visit.locale();
    let status = error.status();
    if status == Some(StatusCode::UNAUTHORIZED) {
        return Redirect::to(&sign_in_address(UNRENEWED, visit.path())).into_response();
    }
    let (page, answered, title, body) = match status {
        Some(StatusCode::FORBIDDEN) => (
            Status::Forbidden,
            StatusCode::FORBIDDEN,
            Msg::ForbiddenTitle,
            Msg::ForbiddenBody,
        ),
        Some(StatusCode::NOT_FOUND) => (
            Status::NotFound,
            StatusCode::NOT_FOUND,
            Msg::NotFoundTitle,
            Msg::NotFoundBody,
        ),
        Some(StatusCode::SERVICE_UNAVAILABLE) => (
            Status::Fault,
            StatusCode::BAD_GATEWAY,
            Msg::UnavailableTitle,
            Msg::UnavailableBody,
        ),
        Some(_) => (
            Status::BadRequest,
            StatusCode::BAD_GATEWAY,
            Msg::RefusedTitle,
            Msg::RefusedBody,
        ),
        None => (
            Status::Fault,
            StatusCode::BAD_GATEWAY,
            Msg::UnreachableTitle,
            Msg::UnreachableBody,
        ),
    };
    let hint = status.map(|status| {
        Html::text(crate::locale::tr_with(
            locale,
            Msg::RefusedStatus,
            &[("status", status.as_u16().to_string().into())],
        ))
    });
    error_shell(visit, (page, answered), (title, body), hint)
}

/// Answers a post whose form the console cannot read with `400 Bad
/// Request`, in the console's own words.
///
/// A form the console cannot read is the request's fault, never the
/// server's (RFC 9110 section 15.5.1).
#[must_use]
pub fn malformed(visit: &Visit) -> Response {
    error_shell(
        visit,
        (Status::BadRequest, StatusCode::BAD_REQUEST),
        (Msg::MalformedTitle, Msg::MalformedBody),
        None,
    )
}

/// A page's form, read as axum's [`Form`] reads it, whose malformed post
/// answers the console's own `400` page ([`malformed`]).
#[derive(Debug)]
pub struct Submitted<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Submitted<T> {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (mut parts, body) = request.into_parts();
        let visit = Visit::from_request_parts(&mut parts, state).await?;
        match Form::<T>::from_request(Request::from_parts(parts, body), state).await {
            Ok(Form(read)) => Ok(Self(read)),
            Err(_unread) => Err(malformed(&visit)),
        }
    }
}

/// Draws the FerroUI error page `page` titled `title` with `body` and
/// `hint` in the shell, answered with `answered`, its ways leading to the
/// instances and to the definitions, so an author without the operator role
/// reaches the area the token serves.
fn error_shell(
    visit: &Visit,
    (page, answered): (Status, StatusCode),
    (title, body): (Msg, Msg),
    hint: Option<Html>,
) -> Response {
    let locale = visit.locale();
    let title = tr(locale, title);
    let drawn = error_page(
        locale,
        ErrorPage {
            status: page,
            title: title.clone(),
            body: Html::text(tr(locale, body)),
            hint,
            ways: vec![
                Way {
                    label: tr(locale, Msg::BackToInstances),
                    href: String::from(INSTANCES),
                    glyph: Some(Glyph::ARROW_LEFT),
                },
                Way {
                    label: tr(locale, Msg::ToDefinitions),
                    href: String::from(ARTEFACTS),
                    glyph: Some(Glyph::FILE_CODE),
                },
            ],
            detail: None,
        },
    );
    framed_page(visit, Drawn::new(title, drawn).with_status(answered))
}

/// Answers an address no page names: the not-found page in the shell for a
/// signed-in operator, the sign-in for anyone else.
pub async fn not_found(visit: Result<Visit, Response>) -> Response {
    let visit = match visit {
        Ok(visit) => visit,
        Err(away) => return away,
    };
    error_shell(
        &visit,
        (Status::NotFound, StatusCode::NOT_FOUND),
        (Msg::NotFoundTitle, Msg::NoSuchPage),
        None,
    )
}

/// Answers a change's outcome on `page`: its flash when it took, the stale
/// flash when the server's tag moved since the page was drawn, and the
/// refusal page otherwise.
#[must_use]
pub fn outcome(visit: &Visit, page: &str, result: Result<Done, CallError>) -> Response {
    match result {
        Ok(outcome) => done(page, outcome),
        Err(CallError::Refused { status, .. }) if status == StatusCode::PRECONDITION_FAILED => {
            done(page, Done::Stale)
        }
        Err(error) => refused(visit, &error),
    }
}

/// What a pager or a sortable header over a listing paged by offset posts:
/// the page asked for, the rows a page shows and the sort, the first page
/// in the list's default order when none.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Paged {
    /// The page asked for.
    page: Option<String>,
    /// The rows a page shows.
    size: Option<String>,
    /// The key sorted by.
    sort: Option<String>,
    /// The direction of the sort.
    order: Option<String>,
}

impl Paged {
    /// The paging the post names, with the offset of its first row.
    #[must_use]
    pub fn window(&self) -> (Paging, u32) {
        let paging = Paging::read(self.page.as_deref(), self.size.as_deref());
        let offset = paging.page.saturating_sub(1).saturating_mul(paging.size);
        (paging, offset)
    }

    /// The sort the post names over the keys `K` sorts by.
    #[must_use]
    pub fn sorted<K: Key>(&self) -> Sorted<K> {
        Sorted::posted(self.sort.as_deref(), self.order.as_deref())
    }
}

/// A listing's sort, as the console asks the operator API for it and as
/// FerroUI's sortable header draws it.
///
/// The sort travels in the posted form and in the call to the API, never in
/// a browser URL (FerroUI `docs/consoles.md`, "How a console builds").
#[derive(Debug, Clone)]
pub struct Sorted<K> {
    /// The sort the API is asked for.
    pub asked: Sort<K>,
    /// The sort the table's header draws.
    pub shown: model::Sort,
    /// The posted fields that keep the sort.
    pub fields: [(String, String); 2],
}

impl<K: Key> Sorted<K> {
    /// The sort the posted `column` and `order` name; a column the list
    /// does not sort by is the list's default, and an order other than
    /// `desc` is ascending.
    #[must_use]
    pub fn posted(column: Option<&str>, order: Option<&str>) -> Self {
        // NOTE: no specification governs this: our own design; as FerroUI's table model reads a
        // posted sort, a value the console's own forms never post is the value not given.
        let asked = column.and_then(K::named).map_or(K::DEFAULT, |key| Sort {
            key,
            direction: order.and_then(Direction::named).unwrap_or_default(),
        });
        let shown = model::Sort {
            column: asked.key.as_str().to_owned(),
            direction: match asked.direction {
                Direction::Ascending => model::Direction::Ascending,
                Direction::Descending => model::Direction::Descending,
            },
        };
        let fields = asked
            .pairs()
            .map(|(name, value)| (name.to_owned(), value.to_owned()));
        Self {
            asked,
            shown,
            fields,
        }
    }

    /// How the sortable headers of a listing that posts to `action`
    /// carrying `fields` sort: by a post, out of the URL.
    #[must_use]
    pub fn sorting<'a>(&'a self, action: &'a str, fields: &'a [(String, String)]) -> Sorting<'a> {
        Sorting {
            sort: Some(&self.shown),
            source: StateSource::Session,
            action: Some(action),
            fields,
            stated: None,
        }
    }
}

/// The open-ended pager of a listing paged by offset that holds `held`
/// rows, named `label`, counting its rows as `noun`, its forms named `id`,
/// posting to `action` and carrying `fields`.
#[must_use]
pub fn offset_pager(
    locale: &Locale,
    (paging, held): (Paging, usize),
    (listing, noun): (Msg, Msg),
    (id, action): (&str, &str),
    fields: &[(String, String)],
) -> Html {
    let held = u32::try_from(held).unwrap_or(u32::MAX);
    let noun = Noun::new(Message::new(catalog(), noun.id()));
    post_open_pager(
        locale,
        Listing::new(tr(locale, listing)).noun(noun),
        OpenWindow::of(paging, held),
        PostTo { id, action, fields },
    )
}

/// A hidden form field `name` holding `value`.
#[must_use]
pub fn hidden(name: &str, value: &str) -> Html {
    Html::raw(format!(
        "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
        Html::text(name),
        Html::text(value)
    ))
}

/// A submit button of `variant` showing `words`, named `name` with `value`
/// when the form asks which button was pressed.
#[must_use]
pub fn submit(variant: Variant, words: &str, named: Option<(&str, &str)>) -> Html {
    let named = named.map_or_else(String::new, |(name, value)| {
        format!(
            " name=\"{}\" value=\"{}\"",
            Html::text(name),
            Html::text(value)
        )
    });
    Html::raw(format!(
        "<button type=\"submit\" class=\"{}\"{named}>{}</button>",
        variant.class(),
        label(None, words)
    ))
}

/// A `POST` form to `action` holding `body`.
#[must_use]
pub fn form(action: &str, body: Html) -> Html {
    let body = String::from(body);
    Html::raw(format!(
        "<form method=\"post\" action=\"{}\" class=\"{}\">{body}</form>",
        Html::text(action),
        ferrohealth_ui::view::form::FORM
    ))
}

/// A one-line text input `id`, named `name`, holding `value`, marked
/// invalid and described by its error line when `invalid`.
#[must_use]
pub fn text_input(id: &str, name: &str, value: &str, (required, invalid): (bool, bool)) -> Html {
    let required = if required { " required" } else { "" };
    let invalid = if invalid {
        format!(
            " aria-invalid=\"true\" aria-describedby=\"{}\"",
            Html::text(ferrohealth_ui::view::form::error_id(id))
        )
    } else {
        String::new()
    };
    Html::raw(format!(
        "<input id=\"{}\" name=\"{}\" type=\"text\" class=\"{}\" value=\"{}\"{required}{invalid}>",
        Html::text(id),
        Html::text(name),
        ferrohealth_ui::view::form::INPUT,
        Html::text(value)
    ))
}

/// A choice `id`, named `name`, of `options`, each a value and its words,
/// with `chosen` selected; an empty value first stands for no choice.
#[must_use]
pub fn select_input(id: &str, name: &str, options: &[(&str, String)], chosen: &str) -> Html {
    let mut drawn = String::new();
    for (value, words) in options {
        let selected = if *value == chosen { " selected" } else { "" };
        let _written = write!(
            drawn,
            "<option value=\"{}\"{selected}>{}</option>",
            Html::text(*value),
            Html::text(words)
        );
    }
    Html::raw(format!(
        "<select id=\"{}\" name=\"{}\" class=\"{}\">{drawn}</select>",
        Html::text(id),
        Html::text(name),
        ferrohealth_ui::view::form::SELECT
    ))
}

#[cfg(test)]
mod tests {
    use super::Done;

    #[test]
    fn every_outcome_is_named_by_its_own_key() {
        for (done, key) in Done::ALL {
            assert_eq!(Some(done), Done::named(key));
            assert_eq!(key, done.key());
        }
        assert_eq!(None, Done::named("unknown"));
    }
}
