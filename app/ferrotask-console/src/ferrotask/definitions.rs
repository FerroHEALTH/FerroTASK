// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reads of the definitions pages, over the REST API's
//! `list_definitions`, `get_definition` and `list_approvals` (PROC 2.0.0
//! draft, "Definition operations"; `docs/architecture.md` section 11.1).

use ferrotask_operator_api::artefact::{ApprovalRecord, Artefact, Described, LoadReport};
use ferrotask_operator_api::artefact_change::{ApprovalPost, LifecycleMove};
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{DefinitionKey, Sort};

use http::Method;

use super::{AccessToken, Call, CallError, Ferrotask, MAX_FETCH, Tag};

/// Which artefacts a listing asks for, every one when no member is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefinitionFilter {
    /// The kind, Task Planning definitions or decision modules.
    pub kind: Option<ArtefactKind>,
    /// The definition class, which no decision module has.
    pub class: Option<DefinitionClass>,
    /// The lifecycle state they are in now.
    pub lifecycle_state: Option<LifecycleState>,
    /// The namespace of their identifier.
    pub namespace: Option<String>,
    /// The concept part of their identifier, in every version.
    pub concept: Option<String>,
    /// The complete identifier of an artefact they depend on.
    pub dependency: Option<String>,
}

/// The complete identifier of a loaded artefact, as an address carries
/// it: a namespace, `::` and a rest of letters, digits, `.`, `_` and `-`.
///
/// The server decides whether anything is loaded under it; this type only
/// keeps an address segment from adding a path or a query to a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredId(String);

impl DeclaredId {
    /// The identifier `text` spells, `None` when it has no `::` or holds a
    /// character no identifier holds.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        let (namespace, rest) = text.split_once("::")?;
        let admitted = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        (admitted(namespace) && admitted(rest)).then(|| Self(text.to_owned()))
    }

    /// The identifier as it is spelt.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Ferrotask {
    /// The artefacts `filter` names that the operator may read, in `sort`'s
    /// order, from `offset`, `fetch` at most, without their content.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn definitions(
        &self,
        token: &AccessToken,
        filter: &DefinitionFilter,
        sort: Sort<DefinitionKey>,
        (offset, fetch): (u32, u32),
    ) -> Result<Vec<Artefact>, CallError> {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            if let Some(kind) = filter.kind {
                query.append_pair("kind", kind.name());
            }
            if let Some(class) = filter.class {
                query.append_pair("class", class.as_str());
            }
            if let Some(state) = filter.lifecycle_state {
                query.append_pair("lifecycle_state", state.as_str());
            }
            for (name, value) in [
                ("namespace", &filter.namespace),
                ("concept", &filter.concept),
                ("dependency", &filter.dependency),
            ] {
                if let Some(value) = value {
                    query.append_pair(name, value);
                }
            }
            query.extend_pairs(sort.pairs());
            query.append_pair("offset", &offset.to_string());
            query.append_pair("fetch", &fetch.clamp(1, MAX_FETCH).to_string());
            query.finish()
        };
        self.read(token, &format!("{REST}/definition?{query}"))
            .await
    }

    /// The artefact loaded under `id`, with its definition and the tag a
    /// lifecycle move names, `None` when the answer carries none.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call, a `404` refusal when nothing
    /// is loaded under `id`.
    pub async fn definition(
        &self,
        token: &AccessToken,
        id: &DeclaredId,
    ) -> Result<(Described, Option<Tag>), CallError> {
        let route = format!("{REST}/definition/{}", id.0);
        let answer = self.send(token, Call::get(&route)).await?;
        let described =
            serde_json::from_str(&answer.text).map_err(|_unread| CallError::Unreadable)?;
        Ok((described, answer.tag))
    }

    /// The approval records of the artefact loaded under `id`: its
    /// approvals, retirements, grants and their withdrawals, newest first.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn approvals(
        &self,
        token: &AccessToken,
        id: &DeclaredId,
    ) -> Result<Vec<ApprovalRecord>, CallError> {
        self.read(token, &format!("{REST}/definition/{}/approval", id.0))
            .await
    }

    /// The automation policy's load report of the artefact loaded under
    /// `id`, under the current `systems` setting.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn load_report(
        &self,
        token: &AccessToken,
        id: &DeclaredId,
    ) -> Result<LoadReport, CallError> {
        self.read(
            token,
            &format!("{REST}/definition/{}?view=load_report", id.0),
        )
        .await
    }

    /// Moves the artefact loaded under `id` as `moved` says, under
    /// `If-Match` on `tag` (PROC 2.0.0 draft, `set_lifecycle_state`).
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call: `412` when the artefact
    /// changed since `tag` was read, `409` for a move its state refuses
    /// (rule D8), [`CallError::Unreadable`] when the move does not encode.
    pub async fn set_lifecycle(
        &self,
        token: &AccessToken,
        (id, tag): (&DeclaredId, &Tag),
        moved: &LifecycleMove,
    ) -> Result<(), CallError> {
        let body = serde_json::to_vec(moved).map_err(|_unencoded| CallError::Unreadable)?;
        let route = format!("{REST}/definition/{}/lifecycle_state", id.0);
        let call = Call {
            if_match: Some(tag),
            ..Call::change(Method::PUT, &route, Some(body))
        };
        self.send(token, call).await.map(drop)
    }

    /// Posts `posted` to the approval records of the artefact loaded under
    /// `id`, under `If-Match` on `tag` when the row names one: a
    /// withdrawal names its grant's.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call, [`CallError::Unreadable`]
    /// when the row does not encode.
    pub async fn post_approval(
        &self,
        token: &AccessToken,
        (id, tag): (&DeclaredId, Option<&Tag>),
        posted: &ApprovalPost,
    ) -> Result<(), CallError> {
        let body = serde_json::to_vec(posted).map_err(|_unencoded| CallError::Unreadable)?;
        let route = format!("{REST}/definition/{}/approval", id.0);
        let call = Call {
            if_match: tag,
            ..Call::change(Method::POST, &route, Some(body))
        };
        self.send(token, call).await.map(drop)
    }

    /// The tag of the approval row `row` of the artefact loaded under `id`,
    /// `None` when the answer carries none.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call, a `404` refusal for no such
    /// row.
    pub async fn approval_tag(
        &self,
        token: &AccessToken,
        id: &DeclaredId,
        row: &RowId,
    ) -> Result<Option<Tag>, CallError> {
        let route = format!("{REST}/definition/{}/approval/{}", id.0, row.0);
        Ok(self.send(token, Call::get(&route)).await?.tag)
    }

    /// Loads `content`, a signed artefact as a trusted signer wrote it, and
    /// answers the identifier it is loaded under (PROC 2.0.0 draft,
    /// `load_definition`; CDS 3.0.0 draft, the module load).
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call, `422` with every rule or `L-`
    /// code the artefact breaks, and [`CallError::Unreadable`] for a
    /// success with no `Location` naming an identifier.
    pub async fn load(
        &self,
        token: &AccessToken,
        content: Vec<u8>,
    ) -> Result<DeclaredId, CallError> {
        let route = format!("{REST}/definition");
        let answer = self
            .send(token, Call::change(Method::POST, &route, Some(content)))
            .await?;
        answer
            .location
            .as_deref()
            .and_then(|location| location.rsplit_once("/definition/"))
            .and_then(|(_, id)| DeclaredId::named(id))
            .ok_or(CallError::Unreadable)
    }
}

/// The id of an approval row, such as `7` or `grant-1`: letters, digits
/// and `-`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowId(String);

impl RowId {
    /// The row id `text` spells, `None` for one that could leave its
    /// address segment.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        (!text.is_empty()
            && text.len() <= 64
            && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then(|| Self(text.to_owned()))
    }

    /// The id as it is spelt.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::DeclaredId;

    #[test]
    fn an_identifier_reads_with_its_namespace() {
        for id in [
            "org.example::openEHR-PROC-WORK_PLAN.round.v1.0.0-rc.1",
            "org.example::qsofa.v2.0.0",
        ] {
            assert_eq!(
                Some(id),
                DeclaredId::named(id).as_ref().map(DeclaredId::as_str)
            );
        }
    }

    #[test]
    fn an_identifier_that_could_leave_its_segment_is_refused() {
        for id in [
            "",
            "qsofa.v2.0.0",
            "::qsofa.v2.0.0",
            "org.example::",
            "org.example::qsofa/approval",
            "org.example::qsofa?view=load_report",
            "org.example::qsofa%2f",
            "org example::qsofa",
        ] {
            assert_eq!(None, DeclaredId::named(id), "{id}");
        }
    }
}
