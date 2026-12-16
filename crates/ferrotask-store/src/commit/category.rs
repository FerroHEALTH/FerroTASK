// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The data category a commit point's history is retained as, which the
//! statement that claims, locks or decides the point reads, so it costs no
//! statement of its own.

/// The SQL column, over a `commit_point` row, of the data category its
/// history is retained as: its execution's, or that of the decision record
/// that owns it, whose event kind is the parameter `$decision`. It is read
/// by the statement that claims, locks or decides the point.
// NOTE: FerroHEALTH governance profile, "Deployments": an execution's records are retained as the data category of the deployment it was created through.
macro_rules! category_column {
    ($decision:literal) => {
        concat!(
            "COALESCE((SELECT e.data_category FROM work_plan_execution e ",
            "WHERE e.execution_id = commit_point.execution_id), ",
            "(SELECT h.data_category FROM history h ",
            "WHERE h.instance_id = commit_point.decision_uid AND h.event_kind = $",
            $decision,
            "))"
        )
    };
}

use super::CommitPointError;

/// The category the point's statement read, refused when the decision
/// record that owns the point is not held.
///
/// # Errors
///
/// Returns [`CommitPointError::NoDecision`] for no category.
pub(super) fn known(category: Option<&str>) -> Result<String, CommitPointError> {
    category
        .map(str::to_owned)
        .ok_or(CommitPointError::NoDecision)
}
