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

use ferrotask_operator_api::artefact::{ApprovalRecord, Artefact, Described, LoadReport};
use ferrotask_operator_api::execution::{ExecutionPage, WorkPlanExecution};
use ferrotask_operator_api::governance::{
    ActionPage, CommitPointPage, DeploymentPage, QueueReport, RatePage,
};
use ferrotask_operator_api::halt::{Halts, PointDecided, PointDecision, SetHalt};
use ferrotask_operator_api::history::HistoryPage;
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::change::{
    ChangeKind, Current, Decided, Decision, Kinded, Outcome, Proposal, SettingChange,
};
use ferrotask_operator_api::sort::{
    ActionKey, DefinitionKey, DeploymentKey, ExecutionKey, Key, RateKey, Sort,
};
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use url::Url;

use crate::config::settings::FerrotaskSettings;

/// How many bytes of an answer the console reads at most.
pub const BODY_LIMIT: usize = 1 << 22;

/// How many executions or events one page of a listing asks for at most,
/// the operator API's own bound.
pub const MAX_FETCH: u32 = 200;

/// The header a lift of a halt names its reason in (ITS-REST 1.1.0,
/// "Audit details").
const AUDIT_DETAILS: &str = "openehr-audit-details";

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

/// The members of an RFC 9457 problem the console reads: only the
/// `violations` extension, each line a rule then the field's path.
#[derive(Debug, Default, serde::Deserialize)]
struct Problem {
    /// The lines.
    #[serde(default)]
    violations: Vec<String>,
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

    /// `list_executions`: one page of running executions in the order `sort`
    /// names, of the statuses `statuses` names (every status when empty), at
    /// most `fetch`, after `continuation`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn executions(
        &self,
        token: &AccessToken,
        statuses: &[&str],
        sort: Sort<ExecutionKey>,
        fetch: u32,
        continuation: Option<&str>,
    ) -> Result<ExecutionPage, CallError> {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            for status in statuses {
                query.append_pair("status", status);
            }
            query.extend_pairs(sort.pairs());
            query.append_pair("fetch", &fetch.clamp(1, MAX_FETCH).to_string());
            if let Some(continuation) = continuation {
                query.append_pair("continuation", continuation);
            }
            query.finish()
        };
        let route = format!("{OPERATOR}/work_plan_execution?{query}");
        self.read(token, &route).await
    }

    /// `get_execution`: the execution `uid` with its records.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no execution.
    pub async fn execution(
        &self,
        token: &AccessToken,
        uid: &str,
    ) -> Result<WorkPlanExecution, CallError> {
        let route = format!(
            "{OPERATOR}/work_plan_execution/{}",
            crate::paths::segment(uid)
        );
        self.read(token, &route).await
    }

    /// `read_history`: the events of the execution `uid` in sequence order,
    /// `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no history.
    pub async fn history(
        &self,
        token: &AccessToken,
        uid: &str,
        offset: u32,
        fetch: u32,
    ) -> Result<HistoryPage, CallError> {
        let route = format!(
            "{OPERATOR}/work_plan_execution/{}/history?{}",
            crate::paths::segment(uid),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }

    /// `list_definitions`: the artefacts the person's grant covers, in the
    /// order `sort` names, `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no list.
    pub async fn artefacts(
        &self,
        token: &AccessToken,
        sort: Sort<DefinitionKey>,
        offset: u32,
        fetch: u32,
    ) -> Result<Vec<Artefact>, CallError> {
        let route = format!(
            "{REST}/definition?{}&{}",
            sorted(sort),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }

    /// `GET /definition/{id}/approval`: the approval and grant records of
    /// the artefact loaded under `id`, the first page of them.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no records.
    pub async fn approvals(
        &self,
        token: &AccessToken,
        id: &str,
    ) -> Result<Vec<ApprovalRecord>, CallError> {
        let route = format!(
            "{REST}/definition/{}/approval?fetch={MAX_FETCH}",
            crate::paths::segment(id)
        );
        self.read(token, &route).await
    }

    /// `GET /definition/{id}?view=load_report`: the automation policy's
    /// load report of the artefact loaded under `id`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no report.
    pub async fn load_report(
        &self,
        token: &AccessToken,
        id: &str,
    ) -> Result<LoadReport, CallError> {
        let route = format!(
            "{REST}/definition/{}?view=load_report",
            crate::paths::segment(id)
        );
        self.read(token, &route).await
    }

    /// `get_definition`: the artefact loaded under `id` with its definition.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no artefact.
    pub async fn definition(&self, token: &AccessToken, id: &str) -> Result<Described, CallError> {
        let route = format!("{REST}/definition/{}", crate::paths::segment(id));
        self.read(token, &route).await
    }

    /// `list_deployments`: the deployments in the order `sort` names, each at
    /// its latest version, `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn deployments(
        &self,
        token: &AccessToken,
        sort: Sort<DeploymentKey>,
        offset: u32,
        fetch: u32,
    ) -> Result<DeploymentPage, CallError> {
        let route = format!(
            "{OPERATOR}/deployment?{}&{}",
            sorted(sort),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }

    /// `read_queues`: the depth of every work queue and the scheduler's
    /// state.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no report.
    pub async fn queues(&self, token: &AccessToken) -> Result<QueueReport, CallError> {
        self.read(token, &format!("{OPERATOR}/queue")).await
    }

    /// `list_commit_points`: the commit points in `commit pending` or `held`,
    /// `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn commit_points(
        &self,
        token: &AccessToken,
        offset: u32,
        fetch: u32,
    ) -> Result<CommitPointPage, CallError> {
        let route = format!("{OPERATOR}/commit_point?{}", window(offset, fetch));
        self.read(token, &route).await
    }

    /// `read_rates`: the cards each decision module issued and the feedback
    /// they drew, in the order `sort` names.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no rates.
    pub async fn rates(
        &self,
        token: &AccessToken,
        sort: Sort<RateKey>,
    ) -> Result<RatePage, CallError> {
        let route = format!("{OPERATOR}/acceptance_rate?{}", sorted(sort));
        self.read(token, &route).await
    }

    /// `list_operator_actions`: the operator actions in the order `sort`
    /// names, `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn actions(
        &self,
        token: &AccessToken,
        sort: Sort<ActionKey>,
        offset: u32,
        fetch: u32,
    ) -> Result<ActionPage, CallError> {
        let route = format!(
            "{OPERATOR}/operator_action?{}&{}",
            sorted(sort),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }

    /// `GET /setting`: every settings group's current value.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no groups.
    pub async fn settings(&self, token: &AccessToken) -> Result<Vec<Current>, CallError> {
        self.read(token, &format!("{REST}/setting")).await
    }

    /// `GET /change_request`: the open change requests of the settings
    /// groups, oldest first; a user mapping's request is left out, since no
    /// page of the console decides one.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no list, or
    /// one whose entry does not read.
    pub async fn change_requests(
        &self,
        token: &AccessToken,
    ) -> Result<Vec<SettingChange>, CallError> {
        let entries: Vec<Box<RawValue>> = self
            .read(token, &format!("{REST}/change_request?fetch={MAX_FETCH}"))
            .await?;
        let mut changes = Vec::with_capacity(entries.len());
        for entry in entries {
            let kinded: Kinded =
                serde_json::from_str(entry.get()).map_err(|_unread| CallError::Unreadable)?;
            if kinded.kind == ChangeKind::Setting {
                changes.push(
                    serde_json::from_str(entry.get()).map_err(|_unread| CallError::Unreadable)?,
                );
            }
        }
        Ok(changes)
    }

    /// `POST /change_request`: proposes `value` for `group`, replacing the
    /// settings version `version`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused proposal, a settings refusal
    /// with every failing field.
    pub async fn propose(
        &self,
        token: &AccessToken,
        group: &str,
        version: i64,
        value: Box<RawValue>,
    ) -> Result<Proposed, CallError> {
        let body = Proposal {
            group: group.to_owned(),
            value,
        };
        let status = self
            .send(
                token,
                Method::POST,
                &format!("{REST}/change_request"),
                Some(&body),
                &[(http::header::IF_MATCH.as_str(), tag(group, version))],
            )
            .await?
            .0;
        Ok(if status == StatusCode::CREATED {
            Proposed::Waiting
        } else {
            Proposed::Applied
        })
    }

    /// `POST /change_request/{uid}/decision`: approves or refuses the
    /// change request `uid`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused decision.
    pub async fn decide(
        &self,
        token: &AccessToken,
        uid: i64,
        state: Decided,
    ) -> Result<Outcome, CallError> {
        let (_, text) = self
            .send(
                token,
                Method::POST,
                &format!("{REST}/change_request/{uid}/decision"),
                Some(&Decision { state }),
                &[(
                    http::header::IF_MATCH.as_str(),
                    tag(&uid.to_string(), "proposed"),
                )],
            )
            .await?;
        document(&text)
    }

    /// `DELETE /change_request/{uid}`: withdraws the change request `uid`,
    /// which only its proposer may.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused withdrawal.
    pub async fn withdraw(&self, token: &AccessToken, uid: i64) -> Result<(), CallError> {
        self.send::<()>(
            token,
            Method::DELETE,
            &format!("{REST}/change_request/{uid}"),
            None,
            &[(
                http::header::IF_MATCH.as_str(),
                tag(&uid.to_string(), "proposed"),
            )],
        )
        .await
        .map(drop)
    }

    /// `GET /halt`: the halts in force and the commit points they hold.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no halts.
    pub async fn halts(&self, token: &AccessToken) -> Result<Halts, CallError> {
        self.read(token, &format!("{REST}/halt?fetch={MAX_FETCH}"))
            .await
    }

    /// `POST /halt`: sets the halt `halt` names.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused halt.
    pub async fn halt(&self, token: &AccessToken, halt: &SetHalt) -> Result<(), CallError> {
        self.send(
            token,
            Method::POST,
            &format!("{REST}/halt"),
            Some(halt),
            &[],
        )
        .await
        .map(drop)
    }

    /// `DELETE /halt/{id}`: lifts the halt `id` (`global`, `safe_mode` or an
    /// artefact's declared id) for `reason`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused lift.
    pub async fn lift(&self, token: &AccessToken, id: &str, reason: &str) -> Result<(), CallError> {
        self.send::<()>(
            token,
            Method::DELETE,
            &format!("{REST}/halt/{}", crate::paths::segment(id)),
            None,
            &[
                (http::header::IF_MATCH.as_str(), tag(id, "on")),
                (AUDIT_DETAILS, format!("description.value=\"{reason}\"")),
            ],
        )
        .await
        .map(drop)
    }

    /// `POST /held_commit/{commit_id}/decision`: releases or discards a held
    /// commit point.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused decision.
    pub async fn decide_point(
        &self,
        token: &AccessToken,
        commit_id: &str,
        decision: &PointDecision,
    ) -> Result<PointDecided, CallError> {
        let (_, text) = self
            .send(
                token,
                Method::POST,
                &format!(
                    "{REST}/held_commit/{}/decision",
                    crate::paths::segment(commit_id)
                ),
                Some(decision),
                &[],
            )
            .await?;
        document(&text)
    }

    /// Reads the document at `route` as `T`.
    async fn read<T: DeserializeOwned>(
        &self,
        token: &AccessToken,
        route: &str,
    ) -> Result<T, CallError> {
        let (_, text) = self
            .send::<()>(token, Method::GET, route, None, &[])
            .await?;
        document(&text)
    }

    /// `method {base}{route}` with the operator's token, the headers
    /// `headers` and, for a body, the JSON of `body`: the success status and
    /// the answer as text.
    async fn send<B: Serialize + Sync>(
        &self,
        token: &AccessToken,
        method: Method,
        route: &str,
        body: Option<&B>,
        headers: &[(&str, String)],
    ) -> Result<(StatusCode, String), CallError> {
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
            let violations = text
                .as_deref()
                .and_then(|text| serde_json::from_str::<Problem>(text).ok())
                .unwrap_or_default()
                .violations
                .iter()
                .map(|line| violation(line))
                .collect();
            return Err(CallError::Refused { status, violations });
        }
        text.map(|text| (status, text)).ok_or(CallError::Unreadable)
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
