// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR's declaration that it binds a system caller by every EHDS Art 8
//! restriction (`docs/architecture.md` section 11.3).
//!
//! The reference CDR carries the capability [`RESTRICTION_BINDS_SYSTEM`] in
//! its SMART discovery document, `GET {rest_root}/.well-known/smart-configuration`
//! (SMART on openEHR master04 §Service Discovery), served without a token;
//! `{rest_root}` is the ITS-REST base URL without its two last segments. No
//! SMART or openEHR specification defines the capability: it is FerroEHR's
//! own extension. A CDR that serves no discovery document (`404`) declares
//! nothing.

use http::{Method, StatusCode};
use openehr_its::rest::client::{CallOptions, Request};
use serde::Deserialize;

use crate::adapter::{ItsRestCdr, failure};
use crate::error::{CdrError, Operation, RequestId};
use crate::existence::rest_root;

/// The capability the reference CDR declares (FerroEHR
/// `app/ferroehr-rest/src/smart/discovery.rs`, `RESTRICTION_BINDS_SYSTEM`).
pub const RESTRICTION_BINDS_SYSTEM: &str = "ferroehr-restriction-binds-system";

/// The discovery document's path below the REST root.
const PATH: &str = "/.well-known/smart-configuration";

/// The members of the discovery document the read takes (SMART App Launch
/// 2.2.0, Conformance, `capabilities`).
#[derive(Deserialize)]
struct Discovery {
    #[serde(default)]
    capabilities: Vec<String>,
}

impl ItsRestCdr {
    /// Returns whether the CDR declares [`RESTRICTION_BINDS_SYSTEM`]:
    /// `false` for a discovery document without it and for a CDR that
    /// serves none.
    ///
    /// # Errors
    ///
    /// Returns [`CdrError::Unread`] for a document that does not read, and
    /// another [`CdrError`] for a refusal, a failure or an unreachable CDR,
    /// which leave the declaration unknown.
    pub async fn binds_system_caller(&self) -> Result<bool, CdrError> {
        let operation = Operation::Discovery;
        let client = self.client_at(rest_root(&self.base_url()?)?)?;
        let request_id = RequestId::random();
        let options = CallOptions::default()
            .with_header("x-request-id", request_id.as_str())
            .map_err(|_header| CdrError::Request {
                operation,
                reason: "the request id is not a header value",
            })?;
        let mut request = Request::new(Method::GET, PATH.to_owned());
        request.apply_options(&options);
        let answer = client
            .execute(request)
            .await
            .map_err(|source| failure(operation, &request_id, source))?;
        let status = answer.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        if status != StatusCode::OK {
            return Err(CdrError::Refused {
                operation,
                status,
                class: crate::error::Refusal::Undocumented,
                request_id,
            });
        }
        let document: Discovery =
            serde_json::from_slice(answer.body()).map_err(|_unread| CdrError::Unread {
                operation,
                status,
                request_id,
            })?;
        Ok(document
            .capabilities
            .iter()
            .any(|capability| capability == RESTRICTION_BINDS_SYSTEM))
    }
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::*;

    #[test]
    fn the_rest_root_drops_the_api_and_version_segments() {
        let base = Url::parse("https://cdr.example/ferroehr/rest/openehr/v1").expect("url");
        assert_eq!(
            rest_root(&base).expect("root").as_str(),
            "https://cdr.example/ferroehr/rest"
        );
        let short = Url::parse("https://cdr.example/v1").expect("url");
        assert!(matches!(rest_root(&short), Err(CdrError::BaseUrl)));
    }
}
