// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reads of the definitions pages, over the REST API's
//! `list_definitions` (PROC 2.0.0 draft, "Definition operations").

use ferrotask_operator_api::artefact::Artefact;
use ferrotask_operator_api::definition_class::DefinitionClass;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{DefinitionKey, Sort};

use super::{AccessToken, CallError, Ferrotask, MAX_FETCH};

/// Which artefacts a listing asks for, every one when no member is set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefinitionFilter {
    /// The kind, Task Planning definitions or decision modules.
    pub kind: Option<ArtefactKind>,
    /// The definition class, which no decision module has.
    pub class: Option<DefinitionClass>,
    /// The lifecycle state they are in now.
    pub lifecycle_state: Option<LifecycleState>,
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
        filter: DefinitionFilter,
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
            query.extend_pairs(sort.pairs());
            query.append_pair("offset", &offset.to_string());
            query.append_pair("fetch", &fetch.clamp(1, MAX_FETCH).to_string());
            query.finish()
        };
        self.read(token, &format!("{REST}/definition?{query}"))
            .await
    }
}
