// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator's personal preferences, FerroUI's six, each its own cookie.
//!
//! Every preference is a plain form post to [`PREFERENCE`](crate::paths::PREFERENCE), which keeps it
//! in its cookie and sends the browser back to the page it came from, so
//! the page works with no script. No specification governs the
//! preferences: our own design.

use std::time::Duration;

use axum::Extension;
use axum::extract::Form;
use axum::response::{IntoResponse, Redirect, Response};
use ferrohealth_session::sessions::SessionError;
use ferrohealth_ui::theme::Preferences;
use ferrohealth_ui::theme::{Density, Hints, Language, Motion, Preference as _, Theme, WeekStart};
use http::header::SET_COOKIE;
use http::{HeaderMap, HeaderValue, StatusCode};

use crate::paths::return_path;
use crate::server::ConsoleState;

/// How long a preference cookie is kept: one year, the family's rule for a
/// personal preference.
const KEPT: Duration = Duration::from_hours(365 * 24);

/// The value of the preference `name` as its cookie keeps it, when `value`
/// is one the console offers for it, and `None` for anything else.
#[must_use]
pub fn kept_value(name: &str, value: &str) -> Option<String> {
    let kept = |choice: Option<&str>| choice.map(str::to_owned);
    if name == Theme::COOKIE {
        kept(Theme::from_cookie(value).map(Theme::key))
    } else if name == Density::COOKIE {
        kept(Density::from_cookie(value).map(Density::key))
    } else if name == Motion::COOKIE {
        kept(Motion::from_cookie(value).map(Motion::key))
    } else if name == WeekStart::COOKIE {
        kept(WeekStart::from_cookie(value).map(WeekStart::key))
    } else if name == Hints::COOKIE {
        kept(Hints::from_cookie(value).map(Hints::key))
    } else if name == Language::COOKIE {
        let offered = |tag: &str| {
            crate::locale::choices()
                .iter()
                .any(|locale| locale.tag() == tag)
        };
        Language::from_cookie(value)
            .filter(|language| language.tag().is_none_or(offered))
            .map(|language| language.cookie_value().to_owned())
    } else {
        None
    }
}

/// The preference cookies of `headers` alone, each named `prefix` then a
/// preference's name, joined as one `Cookie` header value; the session's
/// cookie shares the prefix and is never among them.
#[must_use]
pub fn kept_cookies(headers: &HeaderMap, prefix: &str) -> String {
    // NOTE: RFC 9113 §8.2.3: a request may split its cookies over several headers,
    // which read as one list joined by `; `.
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .map(str::trim)
        .filter(|pair| {
            pair.split_once('=').is_some_and(|(name, _value)| {
                name.strip_prefix(prefix)
                    .is_some_and(|name| !prefix.is_empty() && Preferences::COOKIES.contains(&name))
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Serves a preference post: keeps the one preference it chose in its
/// cookie and sends the browser back to the page it came from.
///
/// The post carries `back` and one preference under its cookie's name; a
/// switch posts `off` before its `on`, and the last value wins.
pub async fn choose(
    Extension(state): Extension<ConsoleState>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Response {
    let back = fields
        .iter()
        .rev()
        .find(|(name, _)| name == "back")
        .map_or("/", |(_, back)| back.as_str());
    let chosen = fields
        .iter()
        .filter(|(name, _)| name != "back")
        .collect::<Vec<_>>();
    let one = chosen
        .last()
        .filter(|(name, _)| chosen.iter().all(|(other, _)| other == name));
    let Some((name, value)) = one.and_then(|(name, value)| Some((name, kept_value(name, value)?)))
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let page = return_path(back);
    let to = if page.starts_with(crate::paths::PREFERENCES) {
        format!("{page}?saved={name}")
    } else {
        page.to_owned()
    };
    let cookie = state.sessions().preference(name, &value, KEPT);
    redirect_with(&to, vec![cookie])
}

/// What Reset to defaults posts.
#[derive(Debug, serde::Deserialize)]
pub struct Reset {
    /// The page to return to.
    back: String,
}

/// Serves Reset to defaults: clears every preference cookie and sends the
/// browser back to the page it came from.
pub async fn reset(
    Extension(state): Extension<ConsoleState>,
    Form(reset): Form<Reset>,
) -> Response {
    let cleared = Preferences::COOKIES
        .into_iter()
        .map(|name| state.sessions().preference_removal(name))
        .collect::<Vec<_>>();
    redirect_with(return_path(&reset.back), cleared)
}

/// The redirect to `location` that sets each of `cookies`, or `500` when
/// one could not be written.
fn redirect_with(location: &str, cookies: Vec<Result<HeaderValue, SessionError>>) -> Response {
    let mut response = Redirect::to(location).into_response();
    for cookie in cookies {
        match cookie {
            Ok(value) => {
                response.headers_mut().append(SET_COOKIE, value);
            }
            Err(error) => {
                tracing::error!(%error, "a preference cookie could not be written");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::kept_value;

    #[test]
    fn a_preference_post_keeps_only_a_value_the_console_offers() {
        assert_eq!(Some(String::from("dark")), kept_value("theme", "dark"));
        assert_eq!(None, kept_value("theme", "sepia"));
        assert_eq!(
            Some(String::from("browser")),
            kept_value("language", "browser")
        );
        assert_eq!(
            None,
            kept_value("language", "nl"),
            "a language the console lacks"
        );
        assert_eq!(None, kept_value("sidebar", "rail"), "no preference");
    }
}
