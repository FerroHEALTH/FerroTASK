// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's client of the FerroTASK server, the one place the console
//! reaches it.
//!
//! Every call carries the signed-in operator's own access token, so the
//! server checks the operator's scope and role and records the operator as
//! the actor (`docs/architecture.md` section 12). The documents are typed
//! as `ferrotask-operator-api` defines them, so a field the server renames
//! fails this crate's build. A refusal keeps its status and the field paths
//! a settings refusal names, never its body's prose, which no page draws.
//! No specification governs the client: our own design.

use std::fmt;
use std::time::Duration;

use ferrotask_operator_api::sort::{Key, Sort};
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::config::settings::FerrotaskSettings;

mod definitions;
mod governance;
mod operations;

/// How many bytes of an answer the console reads at most.
pub const BODY_LIMIT: usize = 1 << 22;

/// How many executions or events one page of a listing asks for at most,
/// the operator API's own bound.
pub const MAX_FETCH: u32 = 200;

/// The header a lift of a halt names its reason in (ITS-REST 1.1.0,
/// "Audit details").
const AUDIT_DETAILS: &str = "openehr-audit-details";

/// The header a change names the answer it asks for in (ITS-REST 1.1.0,
/// "Representation details negotiation").
const PREFER: &str = "prefer";

/// The operator's access token, which the console sends to the server and
/// never renders.
#[derive(Clone)]
pub struct AccessToken(SecretString);

impl AccessToken {
    /// Wraps the token a session holds.
    #[must_use]
    pub const fn new(token: SecretString) -> Self {
        Self(token)
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(..)")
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
pub enum CallError {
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

impl CallError {
    /// The status of a refusal, `None` for a call that brought no answer.
    #[must_use]
    pub const fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Refused { status, .. } => Some(*status),
            Self::Unreachable(_) | Self::Unreadable => None,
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

/// A success the server answered: its status, its entity tag and its body.
#[derive(Debug)]
struct Answer {
    /// The status.
    status: StatusCode,
    /// The `ETag`, when the answer carries one.
    tag: Option<String>,
    /// The body.
    text: String,
}

/// What a proposal came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proposed {
    /// A change in the safe direction, which took effect at once.
    Applied,
    /// A change request waiting for its approver.
    Waiting,
}

/// A client of the FerroTASK server could not be built.
#[derive(Debug, thiserror::Error)]
#[error("the client of the FerroTASK server could not be built")]
pub struct ClientError(#[from] reqwest::Error);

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
    ///
    /// Returns [`ClientError`] when the HTTP client cannot be built.
    pub fn new(settings: &FerrotaskSettings) -> Result<Self, ClientError> {
        // NOTE: no specification governs this: our own design; a call is never
        // redirected elsewhere, so the operator's token reaches only the base.
        let http = reqwest::Client::builder()
            .timeout(settings.timeout)
            .connect_timeout(settings.timeout.min(Duration::from_secs(5)))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            base: settings.base.clone(),
            http,
        })
    }

    /// The server's root.
    #[must_use]
    pub const fn base(&self) -> &Url {
        &self.base
    }

    /// Reads the document at `route` as `T`.
    async fn read<T: DeserializeOwned>(
        &self,
        token: &AccessToken,
        route: &str,
    ) -> Result<T, CallError> {
        let answer = self
            .send::<()>(token, Method::GET, route, None, &[])
            .await?;
        document(&answer.text)
    }

    /// `method {base}{route}` with the operator's token, the headers
    /// `headers` and, for a body, the JSON of `body`: the success answer.
    async fn send<B: Serialize + Sync + ?Sized>(
        &self,
        token: &AccessToken,
        method: Method,
        route: &str,
        body: Option<&B>,
        headers: &[(&str, String)],
    ) -> Result<Answer, CallError> {
        let url = self
            .base
            .join(route.trim_start_matches('/'))
            .map_err(|_unjoined| CallError::Unreadable)?;
        let mut sent = HeaderMap::new();
        for (name, value) in headers {
            let name = http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_unnamed| CallError::Unreadable)?;
            let value = HeaderValue::from_str(value).map_err(|_unwritten| CallError::Unreadable)?;
            sent.append(name, value);
        }
        let mut request = self
            .http
            .request(method, url)
            .bearer_auth(token.0.expose_secret())
            .header(http::header::ACCEPT, "application/json")
            .headers(sent);
        if let Some(body) = body {
            request = request.json(body);
        }
        let shown = route.split('?').next().unwrap_or(route);
        let response = request.send().await.map_err(|error| {
            tracing::warn!(route = shown, "the FerroTASK server did not answer");
            CallError::Unreachable(error)
        })?;
        let status = response.status();
        let tag = response
            .headers()
            .get(http::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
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
        text.map(|text| Answer { status, tag, text })
            .ok_or(CallError::Unreadable)
    }
}

/// The paging query of a listing paged by offset: `fetch` rows from
/// `offset`, `fetch` held to the server's bound.
fn window(offset: u32, fetch: u32) -> String {
    format!("offset={offset}&fetch={}", fetch.clamp(1, MAX_FETCH))
}

/// The query parameters that name `sort`.
fn sorted<K: Key>(sort: Sort<K>) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(sort.pairs())
        .finish()
}

/// The strong entity tag `"{id}::{version}"` the server names a version by.
fn tag(id: &str, version: impl fmt::Display) -> String {
    format!("\"{id}::{version}\"")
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

/// Reads `text` as the document `T`.
fn document<T: DeserializeOwned>(text: &str) -> Result<T, CallError> {
    serde_json::from_str(text).map_err(|_unread| CallError::Unreadable)
}

#[cfg(test)]
mod tests {
    use super::{tag, violation};

    #[test]
    fn a_violation_line_is_a_rule_then_the_path_after_its_last_space() {
        let read = violation("the field has the wrong type cds_clients[0].iss");
        assert_eq!("the field has the wrong type", read.rule);
        assert_eq!("cds_clients[0].iss", read.path);
        assert_eq!("", violation("alone").path);
    }

    #[test]
    fn a_version_is_named_by_a_strong_tag() {
        assert_eq!("\"roles::7\"", tag("roles", 7));
    }
}
