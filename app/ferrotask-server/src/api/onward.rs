// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The [`Admit`] port over the SMART guard and the CDR's token exchange
//! (`docs/architecture.md` sections 9.5, 11.3 and 11.5).
//!
//! The guard has checked the caller's token and the route's scope and
//! names the person ([`crate::smart::guard::Acting`]); this port exchanges
//! the caller's own bearer token for one the CDR accepts for that person,
//! through `[credentials.onward]`, and never falls back to the service
//! identity. The person is the `actor` of the events they cause, named by
//! the token's issuer and subject.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::response::{IntoResponse, Response};
use ferrotask_cdr::adapter::{ItsRestCdr, Location};
use ferrotask_cdr::onward::{CdrOnward, OnwardRefusal};
use http::header;
use http::request::Parts;
use openehr_base::containers::NonEmptyVec;
use openehr_rm::v1_2::common::generic::party_identified::{PartyIdentified, PartyIdentifiedData};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::basic::dv_identifier::DvIdentifier;

use crate::api::error::{ApiError, proc};
use crate::api::grant::Grant;
use crate::api::{Admission, Admit, Principal};
use crate::audit::AccessLog;
use crate::audit::cdr::Recorder;
use crate::smart::guard::Acting;
use crate::smart::honours::Honours;

/// The `type` of the identifier that names a person by their token's
/// subject. No specification governs it: our own design.
pub const SUBJECT_TYPE: &str = "sub";

/// The admission of a guarded request's caller, with their CDR port.
pub struct Onward {
    exchange: CdrOnward,
    cdr: ItsRestCdr,
    log: AccessLog,
    origin: Arc<dyn Location>,
    honours: Honours,
}

impl std::fmt::Debug for Onward {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Onward")
            .field("issuer", &self.exchange.issuer())
            .finish_non_exhaustive()
    }
}

impl Onward {
    /// The port exchanging through `onward`, its CDR calls over the
    /// connection pool and location of `cdr`, each call that reaches patient
    /// data recorded in `log` as from the CDR `origin` names, each caller's
    /// grant honoured by `honours`.
    #[must_use]
    pub fn new(
        onward: CdrOnward,
        cdr: ItsRestCdr,
        log: AccessLog,
        origin: impl Location + 'static,
        honours: Honours,
    ) -> Self {
        Self {
            exchange: onward,
            cdr,
            log,
            origin: Arc::new(origin),
            honours,
        }
    }
}

/// The person `subject` of `issuer` as an event's actor.
#[must_use]
pub fn actor(issuer: Option<&str>, subject: &str) -> PartyProxy {
    PartyProxy::from(PartyIdentified::from(PartyIdentifiedData {
        external_ref: None,
        name: None,
        identifiers: Some(NonEmptyVec::of(DvIdentifier {
            issuer: issuer.map(str::to_owned),
            assigner: None,
            id: subject.to_owned(),
            r#type: Some(SUBJECT_TYPE.to_owned()),
        })),
    }))
}

/// The bearer token of the request's `Authorization` header.
fn bearer(parts: &Parts) -> Option<String> {
    let value = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().to_owned())
}

/// The refusal of a caller whose token is not exchanged.
fn refused(refusal: &OnwardRefusal) -> Response {
    match refusal {
        OnwardRefusal::NoSubjectToken | OnwardRefusal::ForeignIssuer => ApiError::new(
            proc::FORBIDDEN,
            "the access token cannot be exchanged for the CDR",
        )
        .into_response(),
        OnwardRefusal::NoCeiling => ApiError::new(
            proc::CDR,
            "the cdr runtime setting names no scope ceiling for the token exchange",
        )
        .into_response(),
        _ => {
            let mut refused = ApiError::new(
                proc::CDR,
                "the CDR's authorization server refused the exchange",
            );
            if let Some(status) = refusal.status() {
                refused = refused.detail(format!("upstream_status {}", status.as_u16()));
            }
            refused.into_response()
        }
    }
}

impl Admit for Onward {
    fn principal<'a>(&'a self, parts: &'a mut Parts) -> Admission<'a> {
        Box::pin(async move {
            let acting = Acting::from_request_parts(parts, &()).await?;
            let unauthenticated = || {
                ApiError::new(proc::UNAUTHENTICATED, crate::smart::guard::UNAUTHENTICATED)
                    .into_response()
            };
            let caller = acting.access().caller().ok_or_else(unauthenticated)?;
            let token = bearer(parts).ok_or_else(unauthenticated)?;
            let identity = self
                .exchange
                .for_caller(caller, token.into())
                .await
                .map_err(|refusal| refused(&refusal))?;
            let mut accessor = crate::audit::step::operator(acting.person(), None);
            accessor.issuer = caller.issuer().map(str::to_owned);
            let origin = Arc::clone(&self.origin);
            let recorder = Recorder::new(self.log.clone(), accessor, move || origin.base_url());
            Ok(Principal {
                person: acting.person().clone(),
                actor: actor(caller.issuer(), caller.subject()),
                roles: acting.performer_roles().to_vec(),
                cdr: recorder.wrap(self.cdr.acting_for(identity)),
                grant: Grant::of(caller, &self.honours).at(parts),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use http::Request;

    use super::{SUBJECT_TYPE, actor, bearer};

    fn parts(authorization: Option<&str>) -> http::request::Parts {
        let mut request = Request::builder().uri("/ferrotask/rest/openehr/v1/task_execution");
        if let Some(value) = authorization {
            request = request.header("Authorization", value);
        }
        request.body(()).unwrap().into_parts().0
    }

    #[test]
    fn the_bearer_token_is_read_from_its_header_by_its_scheme() {
        assert_eq!(Some("abc".to_owned()), bearer(&parts(Some("Bearer abc"))));
        assert_eq!(Some("abc".to_owned()), bearer(&parts(Some("bearer abc"))));
        assert_eq!(None, bearer(&parts(Some("Basic abc"))));
        assert_eq!(None, bearer(&parts(None)));
    }

    #[test]
    fn the_actor_names_the_person_by_issuer_and_subject_only() {
        let actor =
            serde_json::to_string(&actor(Some("https://issuer.example"), "nurse-1")).unwrap();
        assert!(actor.contains("\"PARTY_IDENTIFIED\""), "{actor}");
        assert!(actor.contains("nurse-1"), "{actor}");
        assert!(actor.contains(SUBJECT_TYPE), "{actor}");
        assert!(!actor.contains("\"name\""), "{actor}");
    }
}
