// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The access record of every view of an instance (`docs/architecture.md`
//! sections 11.5 and 12; Regulation (EU) 2025/327 Annex II 3.2).
//!
//! The record names the operator, the patient summary category, the time,
//! FerroTASK as the origin and each EHR whose instance the view showed,
//! which the server holds and never answers. Its place is reserved before
//! the instance is read, so a view whose record has no place reads nothing,
//! and a view whose record cannot then be stored withholds its answer.

use std::collections::BTreeSet;

use ehds_logging::category::Category;
use ehds_logging::classify::Evidence;
use ehds_logging::record::{Action, DataSubject, EhrAt, Outcome, PatientLookup};

use crate::api::error::{ApiError, proc};
use crate::audit::{Access, AccessLog};
use crate::settings::rights::Person;

/// The detail of a view whose access record cannot be kept.
pub const UNRECORDED: &str = "the access record of this view cannot be stored";

/// Who views an instance, through which operation, and where FerroTASK and
/// the CDR the viewed EHRs belong to are.
#[derive(Debug, Clone)]
pub struct View<'a> {
    /// The operator.
    pub operator: &'a Person,
    /// The operator API's operation id.
    pub operation: &'static str,
    /// The instance viewed, by its uid, or none for a listing.
    pub resource: Option<&'a str>,
    /// FerroTASK's public base URL, the record's origin.
    pub origin: &'a str,
    /// The base URL of the CDR the EHRs belong to, when the `cdr` setting
    /// names one; a view showing an EHR without it is withheld.
    pub cdr: Option<String>,
}

/// What a view read: the document it answers and the EHRs its instances
/// belong to.
#[derive(Debug)]
pub struct Viewed<T> {
    /// The document.
    pub document: T,
    /// The EHR ids of the instances the document shows.
    pub ehrs: BTreeSet<String>,
    /// How many instance records it shows.
    pub delivered: usize,
}

/// Reads `read` as `view` and returns its document once the access record
/// is stored.
///
/// # Errors
///
/// [`proc::UNAVAILABLE`] when the record has no place, and then `read` is
/// never polled, or when the record cannot be stored after the read, and
/// then the document is withheld; the refusal of `read` otherwise.
pub async fn viewed<T>(
    log: &AccessLog,
    view: View<'_>,
    read: impl Future<Output = Result<Viewed<T>, ApiError>>,
) -> Result<T, ApiError> {
    let unrecorded = |_unrecorded| ApiError::new(proc::UNAVAILABLE, UNRECORDED);
    let place = log.reserve().await.map_err(unrecorded)?;
    let viewed = read.await?;
    // NOTE: Regulation (EU) 2025/327 Annex II 3.2: a record that cannot name the CDR holding an EHR it shows is no record, so the view is withheld.
    let endpoint = match (view.cdr.as_deref(), viewed.ehrs.is_empty()) {
        (Some(cdr), _) => cdr,
        (None, true) => view.origin,
        (None, false) => return Err(ApiError::new(proc::UNAVAILABLE, UNRECORDED)),
    };
    place
        .store(access(&view, endpoint, &viewed.ehrs, viewed.delivered))
        .await
        .map_err(unrecorded)?;
    Ok(viewed.document)
}

/// The access of `view`, which showed the instances of `ehrs` at the CDR
/// `endpoint`, `delivered` records in all.
fn access(view: &View<'_>, endpoint: &str, ehrs: &BTreeSet<String>, delivered: usize) -> Access {
    Access {
        accessor: crate::audit::step::operator(view.operator, None),
        action: Action::Read,
        operation: view.operation,
        outcome: Outcome::Success,
        description: None,
        subject: DataSubject {
            ehrs: ehrs
                .iter()
                .map(|ehr| EhrAt {
                    endpoint: endpoint.to_owned(),
                    ehr_id: ehr.clone(),
                    // NOTE: docs/architecture.md section 11.5; FerroTASK holds no identity service, so the record names the EHR id.
                    patient: PatientLookup::Unsupported,
                })
                .collect(),
            ..DataSubject::default()
        },
        // NOTE: docs/architecture.md section 12: plan state is plan-of-care data, Annex I's patient summary category.
        evidence: Evidence::default().constructed(Category::PatientSummary),
        delivered: Some(delivered),
        origin: Some(view.origin.to_owned()),
        resource: view.resource.map(str::to_owned),
        stored_query: None,
        request_id: None,
        correlation: None,
    }
}
