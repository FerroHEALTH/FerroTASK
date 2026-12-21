// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's client of the FerroTASK server, the one place the console
//! reaches it.
//!
//! Every call carries the signed-in operator's own access token, so the
//! server checks the operator's scope and role and records the operator as
//! the actor (`docs/architecture.md` section 12). The documents are typed
//! as `ferrotask-operator-api` defines them, so a field the server renames
//! fails this crate's build. A refusal keeps its status, the field paths a
//! settings refusal names and the `L-` or `P-` codes, never its body's
//! prose, which no page draws and no log carries. No specification governs
//! the client: our own design.

use std::time::Duration;

use ferrohealth_secret::secret::Secret;
use http::{Method, StatusCode};
use serde::de::DeserializeOwned;
use url::Url;

use crate::config::FerrotaskSettings;

pub mod definitions;
pub mod operations;

/// How many bytes of an answer the console reads at most.
pub const BODY_LIMIT: usize = 1 << 22;

/// How many rows one page of a listing asks for at most, the operator
/// API's own bound.
pub const MAX_FETCH: u32 = 200;

/// The operator's access token, sent to the server as a bearer credential,
/// held in the family's redacting [`Secret`].
#[derive(Debug, Clone)]
pub struct AccessToken(Secret);

impl AccessToken {
    /// Wraps the token the OpenID Provider issued.
    #[must_use]
    pub const fn new(token: Secret) -> Self {
        Self(token)
    }
}

/// One field a settings refusal names: the rule it breaks and its path in
/// the group's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The rule the field breaks.
    pub rule: String,
    /// The field's path, such as `cds_clients[0].iss`.
    pub path: String,
}

/// A call to the FerroTASK server that brought back no document.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CallError {
    /// The HTTP client could not be built.
    #[error("the client of the FerroTASK server could not be built")]
    Transport(#[source] reqwest::Error),
    /// The server answered with a status that is no success.
    #[error("the FerroTASK server refused the call with {status}")]
    Refused {
        /// The status.
        status: StatusCode,
        /// The fields a settings refusal names, empty for any other.
        violations: Vec<Violation>,
        /// The `openehr_proc` or `openehr_cds` codes the refusal names, such
        /// as `P-STATE` or `L-SIGNATURE`.
        codes: Vec<String>,
    },
    /// The server did not answer.
    #[error("the FerroTASK server did not answer")]
    Unreachable(#[source] reqwest::Error),
    /// The server answered with a body that is not the document, or one
    /// past [`BODY_LIMIT`].
    #[error("the FerroTASK server's answer does not read")]
    Unreadable,
}

/// How a failed call is drawn and logged: a kind and a status, never a body.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    /// What went wrong, as the page names it.
    pub kind: FailureKind,
    /// The status the server answered with, when it answered.
    pub status: Option<u16>,
    /// The first `L-` or `P-` code of the server's refusal, when it named one.
    pub code: Option<String>,
}

/// The kinds of failure a page draws in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureKind {
    /// The server refused the operator, `401` or `403`.
    Forbidden,
    /// The server answered with another refusal or fault.
    Refused,
    /// The server could not be reached in time, or at all.
    Unreachable,
    /// The server answered a body the console cannot read.
    Unreadable,
}

impl CallError {
    /// The status of a refusal, `None` for a call that brought no answer.
    #[must_use]
    pub const fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Refused { status, .. } => Some(*status),
            Self::Transport(_) | Self::Unreachable(_) | Self::Unreadable => None,
        }
    }

    /// The `openehr_proc` or `openehr_cds` codes a refusal names, none for
    /// any other error.
    #[must_use]
    pub fn codes(&self) -> &[String] {
        match self {
            Self::Refused { codes, .. } => codes,
            Self::Transport(_) | Self::Unreachable(_) | Self::Unreadable => &[],
        }
    }

    /// The failure a page draws for this error.
    #[must_use]
    pub fn failure(&self) -> Failure {
        let kind = match self {
            Self::Refused {
                status: StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN,
                ..
            } => FailureKind::Forbidden,
            Self::Refused { .. } => FailureKind::Refused,
            Self::Unreadable => FailureKind::Unreadable,
            Self::Transport(_) | Self::Unreachable(_) => FailureKind::Unreachable,
        };
        let code = match self {
            Self::Refused { codes, .. } => codes.first().cloned(),
            Self::Transport(_) | Self::Unreachable(_) | Self::Unreadable => None,
        };
        Failure {
            kind,
            status: self.status().map(|status| status.as_u16()),
            code,
        }
    }
}

/// The members of an RFC 9457 problem the console reads: the `codes`
/// extension, each code by its code string, and the `violations` extension,
/// each line a rule then the field's path.
#[derive(Debug, Default, serde::Deserialize)]
struct Problem {
    /// The codes.
    #[serde(default)]
    codes: Vec<Coded>,
    /// The lines.
    #[serde(default)]
    violations: Vec<String>,
}

/// One code of a problem's `codes`, read by its code string alone.
#[derive(Debug, serde::Deserialize)]
struct Coded {
    /// The code string.
    code: String,
}

/// A record's strong entity tag as the server's `ETag` spells it, quotes
/// included, which a change names in `If-Match` (RFC 9110 §8.8.3).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Tag(String);

impl Tag {
    /// The tag `text` spells, `None` for a weak tag or one that is not a
    /// quoted run of visible characters other than a quote.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        // NOTE: RFC 9110 §8.8.3: `entity-tag = [ weak ] opaque-tag`, and `If-Match` compares strongly, so a weak tag is no tag a change can name.
        let inner = text.strip_prefix('"')?.strip_suffix('"')?;
        inner
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"')
            .then(|| Self(text.to_owned()))
    }

    /// The tag as the `ETag` spelt it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One call: its method, its route below the base, the JSON document it
/// sends and the tag it names in `If-Match`.
#[derive(Debug)]
struct Call<'a> {
    method: Method,
    route: &'a str,
    body: Option<Vec<u8>>,
    if_match: Option<&'a Tag>,
}

impl<'a> Call<'a> {
    /// A read of `route`.
    const fn get(route: &'a str) -> Self {
        Self {
            method: Method::GET,
            route,
            body: None,
            if_match: None,
        }
    }

    /// A change of `route` by `method` with `body`, naming no tag.
    const fn change(method: Method, route: &'a str, body: Option<Vec<u8>>) -> Self {
        Self {
            method,
            route,
            body,
            if_match: None,
        }
    }
}

/// What a call answered with a success status.
#[derive(Debug)]
struct Answer {
    /// The body.
    text: String,
    /// The `ETag`, when the answer carries a strong one.
    tag: Option<Tag>,
    /// The `Location`, when the answer carries one.
    location: Option<String>,
}

/// The client of one FerroTASK server.
#[derive(Debug, Clone)]
pub struct Ferrotask {
    base: Url,
    http: reqwest::Client,
}

impl Ferrotask {
    /// The client of the server `settings` names.
    ///
    /// # Errors
    /// Returns [`CallError::Transport`] when the HTTP client cannot be built.
    pub fn new(settings: &FerrotaskSettings) -> Result<Self, CallError> {
        // NOTE: no specification governs this: our own design; a call is never
        // redirected elsewhere, so the operator's token reaches only the base.
        let http = reqwest::Client::builder()
            .timeout(settings.timeout)
            .connect_timeout(settings.timeout.min(Duration::from_secs(5)))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(CallError::Transport)?;
        Ok(Self {
            base: settings.base.clone(),
            http,
        })
    }

    /// Reads the document at `route` as `T`.
    async fn read<T: DeserializeOwned>(
        &self,
        token: &AccessToken,
        route: &str,
    ) -> Result<T, CallError> {
        let answer = self.send(token, Call::get(route)).await?;
        serde_json::from_str(&answer.text).map_err(|_unread| CallError::Unreadable)
    }

    /// `call` with the operator's token: the success body with its entity
    /// tag and `Location`.
    async fn send(&self, token: &AccessToken, call: Call<'_>) -> Result<Answer, CallError> {
        let Call {
            method,
            route,
            body,
            if_match,
        } = call;
        let url = self
            .base
            .join(route.trim_start_matches('/'))
            .map_err(|_unjoined| CallError::Unreadable)?;
        let request = self
            .http
            .request(method, url)
            .bearer_auth(token.0.expose())
            .header(http::header::ACCEPT, "application/json");
        let request = match if_match {
            Some(tag) => request.header(http::header::IF_MATCH, tag.0.as_str()),
            None => request,
        };
        let request = match body {
            Some(body) => request
                .header(http::header::CONTENT_TYPE, "application/json")
                .body(body),
            None => request,
        };
        let shown = route.split('?').next().unwrap_or(route);
        let response = request.send().await.map_err(|error| {
            tracing::warn!(route = shown, "the FerroTASK server did not answer");
            CallError::Unreachable(error)
        })?;
        let status = response.status();
        let header = |name: http::header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let tag = header(http::header::ETAG).and_then(|value| Tag::named(&value));
        let location = header(http::header::LOCATION);
        let too_long = response.content_length().is_some_and(|length| {
            usize::try_from(length).map_or(true, |length| length > BODY_LIMIT)
        });
        let text = if too_long {
            None
        } else {
            response
                .text()
                .await
                .ok()
                .filter(|text| text.len() <= BODY_LIMIT)
        };
        if !status.is_success() {
            tracing::warn!(route = shown, %status, "the FerroTASK server refused a call");
            // NOTE: RFC 9457 §3.2: an extension member a client does not read is
            // ignored, so a refusal that names no `violations` names no field.
            let problem = text
                .as_deref()
                .and_then(|text| serde_json::from_str::<Problem>(text).ok())
                .unwrap_or_default();
            return Err(CallError::Refused {
                status,
                violations: problem
                    .violations
                    .iter()
                    .map(|line| violation(line))
                    .collect(),
                codes: problem.codes.into_iter().map(|coded| coded.code).collect(),
            });
        }
        Ok(Answer {
            text: text.ok_or(CallError::Unreadable)?,
            tag,
            location,
        })
    }
}

/// Reads one `violations` line, a rule then the field's path after its last
/// space; a line with no space is a rule with no path.
fn violation(line: &str) -> Violation {
    line.rsplit_once(' ').map_or_else(
        || Violation {
            rule: line.to_owned(),
            path: String::new(),
        },
        |(rule, path)| Violation {
            rule: rule.to_owned(),
            path: path.to_owned(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{CallError, FailureKind, violation};
    use http::StatusCode;

    #[test]
    fn a_violation_line_is_a_rule_then_the_path_after_its_last_space() {
        let read = violation("the field has the wrong type cds_clients[0].iss");
        assert_eq!("the field has the wrong type", read.rule);
        assert_eq!("cds_clients[0].iss", read.path);
        assert_eq!("", violation("alone").path);
    }

    #[test]
    fn a_refusal_of_the_operator_is_drawn_as_forbidden() {
        let refused = CallError::Refused {
            status: StatusCode::FORBIDDEN,
            violations: Vec::new(),
            codes: vec![String::from("P-SCOPE")],
        };
        let failure = refused.failure();
        assert_eq!(FailureKind::Forbidden, failure.kind);
        assert_eq!(Some(403), failure.status);
        assert_eq!(Some("P-SCOPE"), failure.code.as_deref());
        assert_eq!(
            FailureKind::Unreadable,
            CallError::Unreadable.failure().kind
        );
    }
}
