// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The calls of the definitions area, each at the artefact's own REST
//! address under the `plan-` or `module-` scope of its kind.

use ferrotask_operator_api::artefact::{ApprovalRecord, Artefact, Described, LoadReport};
use ferrotask_operator_api::artefact_change::{ApprovalPost, LifecycleMove, Retire};
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::sort::{DefinitionKey, Direction, Sort};
use http::Method;
use openehr_proc::draft::proc_2_0::binding::validation_report::ValidationReport;
use serde_json::value::RawValue;

use super::{AccessToken, CallError, Ferrotask, MAX_FETCH, PREFER, document, sorted, tag, window};

impl Ferrotask {
    /// `list_definitions`: the artefacts the person's grant covers, in the
    /// order `sort` names, `fetch` of them from `offset`, narrowed by
    /// `filters`: each a filter of the PROC 2.0.0 draft's `list_definitions`
    /// with its value.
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
        filters: &[(&str, &str)],
    ) -> Result<Vec<Artefact>, CallError> {
        let mut route = format!(
            "{REST}/definition?{}&{}",
            sorted(sort),
            window(offset, fetch)
        );
        if !filters.is_empty() {
            route.push('&');
            route.push_str(
                &url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(filters)
                    .finish(),
            );
        }
        self.read(token, &route).await
    }

    /// `list_definitions` read whole, page after page in the order of the
    /// artefacts' identifiers, narrowed by `filters` as [`Self::artefacts`]
    /// reads them.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of the first page that brought back no
    /// list, and [`CallError::Unreadable`] for a listing past the offsets a
    /// call can name.
    pub async fn every_artefact(
        &self,
        token: &AccessToken,
        filters: &[(&str, &str)],
    ) -> Result<Vec<Artefact>, CallError> {
        let sort = Sort {
            key: DefinitionKey::Definition,
            direction: Direction::Ascending,
        };
        let mut every = Vec::new();
        let mut offset = 0;
        loop {
            let page = self
                .artefacts(token, sort, offset, MAX_FETCH, filters)
                .await?;
            let held = page.len();
            every.extend(page);
            // NOTE: no specification governs this: our own design; a page shorter than
            // `fetch` ends the read.
            if held < usize::try_from(MAX_FETCH).unwrap_or(usize::MAX) {
                return Ok(every);
            }
            offset = offset.checked_add(MAX_FETCH).ok_or(CallError::Unreadable)?;
        }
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

    /// `get_definition`: the artefact loaded under `id` with its definition
    /// and the entity tag that names its content hash and lifecycle state
    /// (`docs/architecture.md` section 11.1).
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no artefact.
    pub async fn tagged_definition(
        &self,
        token: &AccessToken,
        id: &str,
    ) -> Result<Tagged, CallError> {
        let route = format!("{REST}/definition/{}", crate::paths::segment(id));
        let answer = self
            .send::<()>(token, Method::GET, &route, None, &[])
            .await?;
        Ok(Tagged {
            described: document(&answer.text)?,
            tag: answer.tag,
        })
    }

    /// `set_lifecycle_state`: moves the artefact loaded under `id`, at the
    /// entity tag `tag`, to `state` (PROC 2.0.0 draft, "Versioning").
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused move.
    pub async fn move_lifecycle(
        &self,
        token: &AccessToken,
        id: &str,
        tag: &str,
        state: &str,
    ) -> Result<(), CallError> {
        let body = LifecycleMove {
            lifecycle_state: state.to_owned(),
        };
        self.send(
            token,
            Method::PUT,
            &format!(
                "{REST}/definition/{}/lifecycle_state",
                crate::paths::segment(id)
            ),
            Some(&body),
            &[
                (http::header::IF_MATCH.as_str(), tag.to_owned()),
                (PREFER, String::from("return=minimal")),
            ],
        )
        .await
        .map(drop)
    }

    /// `load_definition`: loads `definition`, the draft's JSON of a work
    /// plan or task definition or a decision module, and answers the
    /// complete identifier it is loaded under.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused load, with every code it
    /// names.
    pub async fn load(
        &self,
        token: &AccessToken,
        definition: &RawValue,
    ) -> Result<String, CallError> {
        let answer = self
            .send(
                token,
                Method::POST,
                &format!("{REST}/definition"),
                Some(definition),
                &[(PREFER, String::from("return=identifier"))],
            )
            .await?;
        Ok(document::<Identified>(&answer.text)?.uid)
    }

    /// `validate_definition` or `validate_module`, the dry run of a load:
    /// the `VALIDATION_REPORT` of `definition`, the draft's JSON of a work
    /// plan or task definition or a decision module, which loads nothing.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused call, such as a grant that
    /// does not cover the definition's kind.
    pub async fn validate(
        &self,
        token: &AccessToken,
        definition: &RawValue,
    ) -> Result<ValidationReport, CallError> {
        let answer = self
            .send(
                token,
                Method::POST,
                &format!("{REST}/definition?dry_run=true"),
                Some(definition),
                &[],
            )
            .await?;
        document(&answer.text)
    }

    /// `POST /definition/{id}/approval`: adds `row` to the approval records
    /// of the artefact loaded under `id`; a withdrawal goes under `If-Match`
    /// on the tag of the grant it names while that grant is in force.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused row.
    pub async fn post_approval(
        &self,
        token: &AccessToken,
        id: &str,
        row: &ApprovalPost,
    ) -> Result<(), CallError> {
        let mut headers = vec![(PREFER, String::from("return=minimal"))];
        if let ApprovalPost::Withdrawal(withdrawal) = row {
            // NOTE: docs/architecture.md section 11.1: a grant row's tag names its id and
            // its state, and only a grant in force, `enabled`, is withdrawn.
            headers.push((
                http::header::IF_MATCH.as_str(),
                tag(&withdrawal.grant, "enabled"),
            ));
        }
        self.send(
            token,
            Method::POST,
            &format!("{REST}/definition/{}/approval", crate::paths::segment(id)),
            Some(row),
            &headers,
        )
        .await
        .map(drop)
    }

    /// `POST /definition/{id}/retirement`: retires the approved artefact
    /// loaded under `id` with the reason and risk reference `retirement`
    /// names; the artefact stays readable.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a refused retirement.
    pub async fn retire(
        &self,
        token: &AccessToken,
        id: &str,
        retirement: &Retire,
    ) -> Result<(), CallError> {
        self.send(
            token,
            Method::POST,
            &format!("{REST}/definition/{}/retirement", crate::paths::segment(id)),
            Some(retirement),
            &[(PREFER, String::from("return=minimal"))],
        )
        .await
        .map(drop)
    }
}

/// An artefact read with its entity tag.
#[derive(Debug)]
pub struct Tagged {
    /// The artefact with its definition.
    pub described: Described,
    /// Its `ETag`, `"{id}::{hash}:{state}"`, when the server sent one.
    pub tag: Option<String>,
}

/// The answer of a load under `Prefer: return=identifier`.
#[derive(Debug, serde::Deserialize)]
struct Identified {
    /// The complete identifier the artefact is loaded under.
    uid: String,
}
