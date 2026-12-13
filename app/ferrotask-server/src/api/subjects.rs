// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A person's EHR, resolved as the caller from the `PARTY_REF` a request
//! names: an execution's subject, a subscription filter's subjects.

use ferrotask_engine::focus::{self, Resolution};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::base_types::identification::party_ref::PartyRef;

use crate::api::Principal;
use crate::api::error::{ApiError, proc};

/// The EHR of the person `reference` names, resolved as `principal`.
///
/// # Errors
///
/// [`proc::SUBJECT`] when the EHR cannot be resolved, and [`proc::CDR`]
/// when the CDR cannot be asked.
pub(crate) async fn ehr_of_party(
    principal: &Principal,
    reference: PartyRef,
) -> Result<HierObjectId, ApiError> {
    let resolution = focus::resolve(&principal.cdr, Some(ObjectRef::PartyRef(reference)))
        .await
        .map_err(|error| match error {
            focus::ReachedError::Cdr(error) => ApiError::cdr(&error),
            error => ApiError::new(proc::SUBJECT, error.to_string()),
        })?;
    let Resolution::Patient { ehr, .. } = resolution else {
        return Err(ApiError::new(
            proc::SUBJECT,
            "the individual subject's EHR cannot be resolved",
        ));
    };
    Ok(ehr)
}
