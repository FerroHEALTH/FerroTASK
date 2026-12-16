// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::{Code, Terminology};
use http::StatusCode;

const fn cds(code: &'static str, status: StatusCode) -> Code {
    Code::of(Terminology::Cds, code, status)
}

/// The body, a header or a path parameter is not what the route reads.
pub const REQUEST: Code = cds("B-REQUEST", StatusCode::BAD_REQUEST);
/// The request changes a record and carries no `If-Match`.
pub const IF_MATCH: Code = cds("B-IF-MATCH", StatusCode::BAD_REQUEST);
/// The request carries no valid access token.
pub const UNAUTHENTICATED: Code = cds("B-UNAUTHENTICATED", StatusCode::UNAUTHORIZED);
/// The access token does not permit the request.
pub const FORBIDDEN: Code = cds("B-FORBIDDEN", StatusCode::FORBIDDEN);
/// The record does not exist or the caller may not read it.
pub const NOT_FOUND: Code = cds("B-NOT-FOUND", StatusCode::NOT_FOUND);
/// Other content is loaded under the module's identifier.
pub const IDENTIFIER: Code = cds("B-IDENTIFIER", StatusCode::CONFLICT);
/// The record's state refuses the change.
pub const STATE: Code = cds("B-STATE", StatusCode::CONFLICT);
/// The module may not be deployed: it has no approval in force, or a
/// halt holds it (the FerroHEALTH governance profile, "Routes and
/// codes").
pub const NOT_DEPLOYABLE: Code = cds("B-NOT-DEPLOYABLE", StatusCode::CONFLICT);
/// The decision record was lost in a point-in-time restore.
pub const LOST_IN_RESTORE: Code = cds("B-LOST-IN-RESTORE", StatusCode::GONE);
/// The entity tag `If-Match` names is not the current one.
pub const STALE: Code = cds("B-STALE", StatusCode::PRECONDITION_FAILED);
/// Feedback names a card the result did not emit.
pub const CARD: Code = cds("B-CARD", StatusCode::UNPROCESSABLE_ENTITY);
/// The CDR refused or failed a call the operation needs.
pub const CDR: Code = cds("B-CDR", StatusCode::BAD_GATEWAY);
/// The engine could not read or write its store, or could not check
/// the access token.
pub const UNAVAILABLE: Code = cds("B-UNAVAILABLE", StatusCode::SERVICE_UNAVAILABLE);
