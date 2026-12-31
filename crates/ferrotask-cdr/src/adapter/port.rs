// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR port over ITS-REST 1.1.0: each port operation as its REST call,
//! and each answer read back.

use super::{
    ADL2_TEXT, AQL_TYPE, ItsRestCdr, OPT_XML, PREFER_MINIMAL, commit_bad_request, contribution,
    contribution_uid, failure, refusal, stored_query_id,
};
use crate::error::{CdrError, Operation, Refusal, RequestId};
use crate::scoped::Needs;
use ferrotask_engine::cdr::{
    CdrPort, Commit, CompositionVersion, ContributionUid, EhrId, LifecycleCode, QueryRequest, Rows,
    StoredQuery, StoredVersion, Subject, Template, TemplateId, VersionAt, VersionContent,
    VersionUid,
};
use http::{Method, StatusCode};
use openehr_its::rest::client::{ClientError, Request, path_segment};
use openehr_its::rest::generated::definition::client::{
    DefinitionClient, DefinitionQueryVersionStoreYamlOutcome, DefinitionTemplateAdl2GetOutcome,
    DefinitionTemplateAdl14GetOutcome,
};
use openehr_its::rest::generated::definition::{
    DefinitionQueryVersionStoreYamlParams, DefinitionTemplateAdl2GetParams,
    DefinitionTemplateAdl14GetParams,
};
use openehr_its::rest::generated::ehr::client::{
    CompositionGetOutcome, ContributionCreateOutcome, EhrClient, EhrGetByIdOutcome,
    EhrGetBySubjectOutcome,
};
use openehr_its::rest::generated::ehr::{
    CompositionGetParams, ContributionCreateParams, EhrGetByIdParams, EhrGetBySubjectParams,
};
use serde_json::value::RawValue;

/// The members of an `ORIGINAL_VERSION` or `IMPORTED_VERSION` of a
/// composition the port reads.
#[derive(serde::Deserialize)]
struct WireVersion {
    uid: Option<WireUid>,
    lifecycle_state: Option<WireState>,
    preceding_version_uid: Option<WireUid>,
    commit_audit: Option<WireAudit>,
    data: Option<Box<RawValue>>,
    /// The version an `IMPORTED_VERSION` wraps.
    item: Option<Box<WireVersion>>,
}

/// A version's `commit_audit`, an `AUDIT_DETAILS`.
#[derive(serde::Deserialize)]
struct WireAudit {
    time_committed: Option<WireTime>,
}

/// A `DV_DATE_TIME`.
#[derive(serde::Deserialize)]
struct WireTime {
    value: String,
}

/// A version's `lifecycle_state`, a `DV_CODED_TEXT`.
#[derive(serde::Deserialize)]
struct WireState {
    defining_code: WireCode,
}

/// The `CODE_PHRASE` of a [`WireState`].
#[derive(serde::Deserialize)]
struct WireCode {
    code_string: String,
}

/// An `OBJECT_VERSION_ID`.
#[derive(serde::Deserialize)]
struct WireUid {
    value: String,
}

impl WireVersion {
    /// Returns the version as the port answers it, or `None` for one that
    /// names no identifier or is complete and holds no valid composition.
    ///
    /// Only a complete version is read as a composition: an incomplete one
    /// may lack mandatory attributes (RM Common IM, Version Lifecycle).
    fn stored(self) -> Option<StoredVersion> {
        // NOTE: a time that is no instant is not known, and a caller that needs it holds back.
        let committed = self
            .commit_audit
            .and_then(|audit| audit.time_committed?.value.parse().ok());
        // NOTE: RM Common IM, IMPORTED_VERSION: its state, predecessor and data are those of the version it wraps; its commit is its own.
        if let Some(item) = self.item {
            return item.stored().map(|version| StoredVersion {
                committed,
                ..version
            });
        }
        let state = LifecycleCode::of(
            self.lifecycle_state
                .as_ref()
                .map(|state| state.defining_code.code_string.as_str()),
        );
        let content = match self.data {
            Some(data) if state == LifecycleCode::Complete => VersionContent::Composition(
                CompositionVersion::new(serde_json::from_str(data.get()).ok()?),
            ),
            Some(data) => VersionContent::Partial(data),
            None => VersionContent::Nothing,
        };
        Some(StoredVersion {
            uid: VersionUid::new(self.uid?.value),
            state,
            preceding: self
                .preceding_version_uid
                .map(|uid| VersionUid::new(uid.value)),
            committed,
            content,
        })
    }
}

impl CdrPort for ItsRestCdr {
    type Error = CdrError;

    async fn ehr_of(&self, subject: &Subject) -> Result<Option<EhrId>, CdrError> {
        let params = EhrGetBySubjectParams {
            subject_id: subject.id().to_owned(),
            subject_namespace: subject.namespace().to_owned(),
            accept: None,
        };
        let call = self.prepare(Operation::ResolveEhr, Needs::Ehr).await?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .ehr_get_by_subject(&params)
                .await
        })?;
        Ok(match outcome {
            EhrGetBySubjectOutcome::Ok { body, .. } => Some(EhrId::new(body.ehr_id.value())),
            // NOTE: docs/architecture.md section 9.1: no EHR and an EHDS Art 8 restriction answer the same 404, and both mean the inputs are absent.
            EhrGetBySubjectOutcome::NotFound { .. } => None,
        })
    }

    async fn reads_ehr(&self, ehr: &EhrId) -> Result<bool, CdrError> {
        let params = EhrGetByIdParams {
            ehr_id: ehr.as_str().to_owned(),
            accept: None,
        };
        let call = self.prepare(Operation::ReadEhr, Needs::Ehr).await?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .ehr_get_by_id(&params)
                .await
        })?;
        Ok(match outcome {
            EhrGetByIdOutcome::Ok { .. } => true,
            // NOTE: docs/architecture.md section 11.3: an unknown EHR and one the reader's restrictions hide answer the same 404.
            EhrGetByIdOutcome::NotFound { .. } => false,
        })
    }

    async fn register_query(&self, query: &StoredQuery) -> Result<(), CdrError> {
        let operation = Operation::RegisterQuery;
        let (qualified_query_name, version) = stored_query_id(operation, query.query())?;
        let params = DefinitionQueryVersionStoreYamlParams {
            qualified_query_name,
            version,
            query_type: Some(AQL_TYPE.to_owned()),
            accept: None,
        };
        let call = self.prepare(operation, Needs::Registering(query)).await?;
        let outcome = renewing!(call, options => {
            DefinitionClient::new(&call.client)
                .with_options(options)
                .definition_query_version_store_yaml(&params, query.aql())
                .await
        })?;
        let request_id = call.request_id;
        match outcome {
            DefinitionQueryVersionStoreYamlOutcome::Ok { .. } => Ok(()),
            DefinitionQueryVersionStoreYamlOutcome::BadRequest { .. } => Err(refusal(
                operation,
                request_id,
                StatusCode::BAD_REQUEST,
                Refusal::Malformed,
            )),
            // NOTE: ITS-REST 1.1.0 definition_query_version_store: a stored version is never replaced, so a 409 is registered only when it holds the same text.
            DefinitionQueryVersionStoreYamlOutcome::Conflict { .. } => {
                if self.holds(query).await? {
                    Ok(())
                } else {
                    Err(refusal(
                        operation,
                        request_id,
                        StatusCode::CONFLICT,
                        Refusal::Conflict,
                    ))
                }
            }
        }
    }

    async fn query(&self, request: &QueryRequest) -> Result<Rows, CdrError> {
        self.stored(request).await
    }

    async fn composition(
        &self,
        ehr: &EhrId,
        version: &VersionUid,
    ) -> Result<Option<CompositionVersion>, CdrError> {
        let params = CompositionGetParams {
            ehr_id: ehr.as_str().to_owned(),
            uid_based_id: version.as_str().to_owned(),
            version_at_time: None,
            accept: None,
        };
        let call = self
            .prepare(Operation::ReadComposition, Needs::Composition)
            .await?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .composition_get(&params)
                .await
        })?;
        Ok(match outcome {
            CompositionGetOutcome::Ok { body, .. } => Some(CompositionVersion::new(body)),
            // NOTE: ITS-REST 1.1.0 composition_get: 204 is a deleted version, and a 404 on a read of the EHR's data is absent inputs (docs/architecture.md 9.1).
            CompositionGetOutcome::NoContent | CompositionGetOutcome::NotFound { .. } => None,
        })
    }

    async fn version(
        &self,
        ehr: &EhrId,
        at: &VersionAt,
    ) -> Result<Option<StoredVersion>, CdrError> {
        let operation = Operation::ReadVersion;
        let (VersionAt::Uid(version) | VersionAt::LatestOf(version)) = at;
        let mut path = format!(
            "/ehr/{}/versioned_composition/{}/version",
            path_segment(&ehr.as_str()),
            path_segment(&version.object())
        );
        // NOTE: ITS-REST 1.1.0 versioned_composition_version_get_at_time: with no `version_at_time` the answer is the latest version.
        if let VersionAt::Uid(version) = at {
            path = format!("{path}/{}", path_segment(&version.as_str()));
        }
        let call = self.prepare(operation, Needs::Composition).await?;
        // NOTE: ITS-REST 1.1.0 versioned_composition_version_get_by_id: openehr-its 0.19.0's `VersionOfComposition` requires `data`, which a deleted version has not (RM Common IM), so the answer is read here.
        let answer = renewing!(call, options => {
            let mut request = Request::new(Method::GET, path.clone());
            request.apply_options(&options);
            call.client.execute(request).await
        })?;
        let status = answer.status();
        match status {
            StatusCode::OK => serde_json::from_slice::<WireVersion>(answer.body())
                .ok()
                .and_then(WireVersion::stored)
                .map(Some)
                .ok_or(CdrError::Unread {
                    operation,
                    status,
                    request_id: call.request_id,
                }),
            // NOTE: docs/architecture.md section 9.1: a 404 on a read of the EHR's data is absent inputs.
            StatusCode::NOT_FOUND => Ok(None),
            _ => Err(refusal(
                operation,
                call.request_id,
                status,
                match status {
                    StatusCode::BAD_REQUEST => Refusal::Malformed,
                    StatusCode::FORBIDDEN => Refusal::Forbidden,
                    _ => Refusal::Undocumented,
                },
            )),
        }
    }

    async fn template(&self, id: &TemplateId) -> Result<Template, CdrError> {
        let operation = Operation::FetchTemplate;
        let text = |request_id: &RequestId, body: &[u8]| {
            String::from_utf8(body.to_vec()).map_err(|_not_utf8| CdrError::Unread {
                operation,
                status: StatusCode::OK,
                request_id: request_id.clone(),
            })
        };
        match id {
            TemplateId::Adl14(template_id) => {
                let params = DefinitionTemplateAdl14GetParams {
                    template_id: template_id.clone(),
                    accept: Some(OPT_XML.to_owned()),
                };
                let call = self.prepare(operation, Needs::Template(id)).await?;
                let outcome = renewing!(call, options => {
                    DefinitionClient::new(&call.client)
                        .with_options(options)
                        .definition_template_adl1_4_get(&params)
                        .await
                })?;
                let request_id = call.request_id;
                let (status, class) = match outcome {
                    DefinitionTemplateAdl14GetOutcome::Ok { body, .. } => {
                        return text(&request_id, &body).map(Template::Adl14);
                    }
                    DefinitionTemplateAdl14GetOutcome::BadRequest { .. } => {
                        (StatusCode::BAD_REQUEST, Refusal::Malformed)
                    }
                    DefinitionTemplateAdl14GetOutcome::NotFound { .. } => {
                        (StatusCode::NOT_FOUND, Refusal::NotFound)
                    }
                    DefinitionTemplateAdl14GetOutcome::NotAcceptable { .. } => {
                        (StatusCode::NOT_ACCEPTABLE, Refusal::NotAcceptable)
                    }
                };
                Err(refusal(operation, request_id, status, class))
            }
            TemplateId::Adl2(template_id) => {
                let params = DefinitionTemplateAdl2GetParams {
                    template_id: template_id.clone(),
                    accept: Some(ADL2_TEXT.to_owned()),
                };
                let call = self.prepare(operation, Needs::Template(id)).await?;
                let outcome = renewing!(call, options => {
                    DefinitionClient::new(&call.client)
                        .with_options(options)
                        .definition_template_adl2_get(&params)
                        .await
                })?;
                let request_id = call.request_id;
                let (status, class) = match outcome {
                    DefinitionTemplateAdl2GetOutcome::Ok { body, .. } => {
                        return text(&request_id, &body).map(Template::Adl2);
                    }
                    DefinitionTemplateAdl2GetOutcome::BadRequest { .. } => {
                        (StatusCode::BAD_REQUEST, Refusal::Malformed)
                    }
                    DefinitionTemplateAdl2GetOutcome::NotFound { .. } => {
                        (StatusCode::NOT_FOUND, Refusal::NotFound)
                    }
                };
                Err(refusal(operation, request_id, status, class))
            }
        }
    }

    async fn commit(&self, ehr: &EhrId, commit: &Commit) -> Result<ContributionUid, CdrError> {
        let operation = Operation::Commit;
        let body = contribution(commit);
        let params = ContributionCreateParams {
            ehr_id: ehr.as_str().to_owned(),
            prefer: Some(PREFER_MINIMAL.to_owned()),
            accept: None,
            content_type: None,
            openehr_template_id: None,
        };
        let call = self.prepare(operation, Needs::Commit).await?;
        let outcome = renewing!(call, options => {
            EhrClient::new(&call.client)
                .with_options(options)
                .contribution_create(&params, &body)
                .await
        })?;
        let request_id = call.request_id;
        let (status, class) = match outcome {
            ContributionCreateOutcome::Created { headers, .. } => {
                return contribution_uid(headers.etag.as_deref(), headers.location.as_deref())
                    .ok_or(CdrError::Unread {
                        operation,
                        status: StatusCode::CREATED,
                        request_id,
                    });
            }
            ContributionCreateOutcome::NoContent { headers } => {
                return contribution_uid(headers.etag.as_deref(), headers.location.as_deref())
                    .ok_or(CdrError::Unread {
                        operation,
                        status: StatusCode::NO_CONTENT,
                        request_id,
                    });
            }
            ContributionCreateOutcome::BadRequest { body } => {
                (StatusCode::BAD_REQUEST, commit_bad_request(&body))
            }
            ContributionCreateOutcome::NotFound { .. } => {
                (StatusCode::NOT_FOUND, Refusal::NotFound)
            }
            ContributionCreateOutcome::Conflict { .. } => (StatusCode::CONFLICT, Refusal::Conflict),
        };
        Err(refusal(operation, request_id, status, class))
    }
}
