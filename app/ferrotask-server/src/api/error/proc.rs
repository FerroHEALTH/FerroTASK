// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use super::{Code, Terminology};
use http::StatusCode;

const fn proc(code: &'static str, status: StatusCode) -> Code {
    Code::of(Terminology::Proc, code, status)
}

/// The body, a header or a path parameter is not what the route reads.
pub const REQUEST: Code = proc("P-REQUEST", StatusCode::BAD_REQUEST);
/// The request changes a record and carries no `If-Match`.
pub const IF_MATCH: Code = proc("P-IF-MATCH", StatusCode::BAD_REQUEST);
/// The request carries no valid access token.
pub const UNAUTHENTICATED: Code = proc("P-UNAUTHENTICATED", StatusCode::UNAUTHORIZED);
/// The access token does not permit the request.
pub const FORBIDDEN: Code = proc("P-FORBIDDEN", StatusCode::FORBIDDEN);
/// The record does not exist or the caller may not read it.
pub const NOT_FOUND: Code = proc("P-NOT-FOUND", StatusCode::NOT_FOUND);
/// The entity tag `If-Match` names is not the current one.
pub const STALE: Code = proc("P-STALE", StatusCode::PRECONDITION_FAILED);
/// Other content is loaded under the definition's identifier.
pub const IDENTIFIER: Code = proc("P-IDENTIFIER", StatusCode::CONFLICT);
/// The definition is not loaded, or not in a state the operation
/// admits.
pub const DEFINITION: Code = proc("P-DEFINITION", StatusCode::CONFLICT);
/// The definition may not be deployed.
pub const NOT_DEPLOYABLE: Code = proc("P-NOT-DEPLOYABLE", StatusCode::CONFLICT);
/// A published definition carries no approval of its digest (PROC
/// 2.0.0 draft, "Approval and publication").
pub const NOT_APPROVED: Code = proc("P-NOT-APPROVED", StatusCode::CONFLICT);
/// The move is not in the table for the record's current state.
pub const STATE: Code = proc("P-STATE", StatusCode::CONFLICT);
/// A parameter is missing, unknown or ill-typed.
pub const PARAMETER: Code = proc("P-PARAMETER", StatusCode::UNPROCESSABLE_ENTITY);
/// The time zone is not an IANA zone name.
pub const ZONE: Code = proc("P-ZONE", StatusCode::UNPROCESSABLE_ENTITY);
/// A subject does not match `subject_kind`, or its EHR cannot be
/// resolved.
pub const SUBJECT: Code = proc("P-SUBJECT", StatusCode::UNPROCESSABLE_ENTITY);
/// A composition or entries the task does not take.
pub const COMMIT: Code = proc("P-COMMIT", StatusCode::UNPROCESSABLE_ENTITY);
/// The automation policy refuses an approval's confirmation, a grant
/// or a load check (`docs/architecture.md` section 10.2).
pub const POLICY: Code = proc("P-POLICY", StatusCode::UNPROCESSABLE_ENTITY);
/// Entries break `Inv_entries_per_patient`.
pub const ENTRIES: Code = proc("P-ENTRIES", StatusCode::UNPROCESSABLE_ENTITY);
/// No open dispatch has the callback's correlation id, or the caller is
/// not its target.
pub const CORRELATION: Code = proc("P-CORRELATION", StatusCode::NOT_FOUND);
/// A performer cancels a required task.
pub const REQUIRED: Code = proc("P-REQUIRED", StatusCode::CONFLICT);
/// The task has an owner, or the caller does not own it.
pub const OWNER: Code = proc("P-OWNER", StatusCode::CONFLICT);
/// The proposal is not `pending`.
pub const NOT_PENDING: Code = proc("P-NOT-PENDING", StatusCode::CONFLICT);
/// The hold is not `open`.
pub const NOT_OPEN: Code = proc("P-NOT-OPEN", StatusCode::CONFLICT);
/// A discretionary item's `max_additions` is reached.
pub const MAX: Code = proc("P-MAX", StatusCode::CONFLICT);
/// The task is not `cancelled`, `abandoned` or `failed`, or its group is
/// terminal.
pub const RETRY: Code = proc("P-RETRY", StatusCode::CONFLICT);
/// A replacement's definition is of another concept.
pub const CONCEPT: Code = proc("P-CONCEPT", StatusCode::CONFLICT);
/// The caller may not cause the move.
pub const CAUSE: Code = proc("P-CAUSE", StatusCode::FORBIDDEN);
/// The caller may not decide the proposal or acknowledge the hold.
pub const DECIDER: Code = proc("P-DECIDER", StatusCode::FORBIDDEN);
/// The notification is not admitted by its event's `from`.
pub const FROM: Code = proc("P-FROM", StatusCode::FORBIDDEN);
/// The caller lacks the right to correct records.
pub const RIGHT: Code = proc("P-RIGHT", StatusCode::FORBIDDEN);
/// The party does not match the task's `PERFORMER_SPEC`.
pub const PERFORMER: Code = proc("P-PERFORMER", StatusCode::UNPROCESSABLE_ENTITY);
/// A bulk member is not a coordination task.
pub const COORDINATION: Code = proc("P-COORDINATION", StatusCode::UNPROCESSABLE_ENTITY);
/// The discretionary item is not offered.
pub const OFFERED: Code = proc("P-OFFERED", StatusCode::UNPROCESSABLE_ENTITY);
/// The operation failed in the service.
pub const FAILED: Code = proc("P-FAILED", StatusCode::INTERNAL_SERVER_ERROR);
/// The CDR refused or failed a call the operation needs.
pub const CDR: Code = proc("P-CDR", StatusCode::BAD_GATEWAY);
/// The service could not read or write its store, or could not check
/// the access token.
pub const UNAVAILABLE: Code = proc("P-UNAVAILABLE", StatusCode::SERVICE_UNAVAILABLE);
/// Every code of the terminology the binding answers with, in the
/// draft's table order.
pub const ALL: [Code; 36] = [
    REQUEST,
    IF_MATCH,
    UNAUTHENTICATED,
    FORBIDDEN,
    NOT_FOUND,
    STALE,
    IDENTIFIER,
    DEFINITION,
    NOT_DEPLOYABLE,
    STATE,
    PARAMETER,
    ZONE,
    SUBJECT,
    COMMIT,
    POLICY,
    ENTRIES,
    CORRELATION,
    REQUIRED,
    OWNER,
    NOT_PENDING,
    NOT_OPEN,
    MAX,
    RETRY,
    CONCEPT,
    CAUSE,
    DECIDER,
    FROM,
    RIGHT,
    PERFORMER,
    COORDINATION,
    OFFERED,
    FAILED,
    CDR,
    UNAVAILABLE,
    Code::of(Terminology::Proc, "D1", StatusCode::UNPROCESSABLE_ENTITY),
    Code::of(Terminology::Proc, "D8", StatusCode::UNPROCESSABLE_ENTITY),
];
