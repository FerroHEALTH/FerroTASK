// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `OPTIONS` on the base: the ITS-REST 1.1.0 System API's conformance
//! manifest, its `Options` with no member added (`docs/architecture.md`
//! section 11.1).
//!
//! The PROC 2.0.0 draft, "Base URL, service key and media types", requires
//! the manifest to name the draft's revision and the classes claimed; it
//! carries them, with the CDS 3.0.0 draft's, in `conformance_profile`,
//! which ITS-REST types as a free string.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use axum::Json;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::api::Operation;

/// The drafts' revisions and the conformance classes FerroTASK claims of
/// each, the classes its conformance tests pass.
pub const CONFORMANCE_PROFILE: &str = "openehr_proc 2.0.0-draft: D L E W S R; \
     openehr_cds 3.0.0-draft: Core Data Automation CDS-Hooks REST";

/// The ITS-REST 1.1.0 System API's `Options`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Options {
    /// The product.
    pub solution: &'static str,
    /// The running version.
    pub solution_version: &'static str,
    /// The licensor.
    pub vendor: &'static str,
    /// The ITS-REST release the binding follows.
    pub restapi_specs_version: &'static str,
    /// The drafts' revisions and the classes claimed.
    pub conformance_profile: &'static str,
    /// The top-level resources the route table serves.
    pub endpoints: Vec<String>,
}

/// The top-level resources of `operations`, each the first segment of an
/// operation's path, once each and in order; the base itself is none.
#[must_use]
pub fn endpoints(operations: &[Operation]) -> Vec<String> {
    operations
        .iter()
        .filter_map(|operation| {
            let rest = operation.path.strip_prefix('/')?;
            let first = rest.split('/').next().filter(|first| !first.is_empty())?;
            Some(format!("/{first}"))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The endpoints of the REST API's route table, read once.
static ENDPOINTS: LazyLock<Vec<String>> = LazyLock::new(|| endpoints(&crate::api::operations()));

/// The manifest the base answers.
#[must_use]
pub fn manifest() -> Options {
    Options {
        solution: "FerroTASK",
        solution_version: env!("CARGO_PKG_VERSION"),
        vendor: "Cadasto B.V.",
        restapi_specs_version: "1.1.0",
        conformance_profile: CONFORMANCE_PROFILE,
        endpoints: ENDPOINTS.clone(),
    }
}

/// `OPTIONS /`: the conformance manifest, with the methods the base allows
/// in `Allow` (ITS-REST 1.1.0 System API, "Options", `200_options`).
pub async fn options() -> Response {
    let mut answer = Json(manifest()).into_response();
    answer
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("OPTIONS"));
    answer
}

impl crate::api::Routes {
    /// The System API's route: `OPTIONS` on the base.
    pub(super) fn system(self) -> Self {
        self.route(&http::Method::OPTIONS, "/", "options", options)
    }
}

#[cfg(test)]
mod tests {
    use super::endpoints;
    use crate::api::Operation;
    use crate::api::query::Admits;

    fn operation(path: &'static str) -> Operation {
        Operation {
            method: "get",
            path,
            id: "case",
            admits: Admits::none("case"),
        }
    }

    #[test]
    fn the_endpoints_are_the_first_segments_once_each_and_not_the_base() {
        let operations = [
            operation("/"),
            operation("/work_plan_execution/{uid}"),
            operation("/definition"),
            operation("/work_plan_execution"),
        ];
        assert_eq!(
            vec![
                String::from("/definition"),
                String::from("/work_plan_execution")
            ],
            endpoints(&operations)
        );
    }
}
