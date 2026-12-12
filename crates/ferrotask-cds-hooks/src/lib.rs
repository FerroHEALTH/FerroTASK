// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Hooks 2.0.1 wire types of FerroTASK's CDS Service
//! (`docs/architecture.md` section 11.2).
//!
//! [`discovery`] is the Discovery response, [`request`] the body a CDS
//! Client posts to a service, with its hook context and the FHIR R4
//! resources it carries as `fhir-types` resources, [`response`] the CDS
//! Service Response with its cards, and [`feedback`] the Feedback request.
//! The response type has no `systemActions` member at all: every suggestion
//! FerroTASK returns is one a user accepts (CDS Hooks 2.0.1, CDS Service
//! Response; CDS 3.0.0 draft master09, "Card rendering to CDS Hooks").
//! [`coding`] is the CDS Hooks `Coding` data type the others share.

pub mod coding;
pub mod discovery;
pub mod feedback;
pub mod request;
pub mod response;

/// The hooks a deployment commonly binds, by the names the CDS Hooks
/// library defines; a deployment may name any other hook.
pub mod hooks {
    /// `patient-view`: a patient's record is opened.
    pub const PATIENT_VIEW: &str = "patient-view";
    /// `order-select`: a clinician selects one or more orders.
    pub const ORDER_SELECT: &str = "order-select";
    /// `order-sign`: a clinician is ready to sign one or more orders.
    pub const ORDER_SIGN: &str = "order-sign";
    /// `encounter-start`: an encounter starts.
    pub const ENCOUNTER_START: &str = "encounter-start";
    /// `encounter-discharge`: a patient is discharged.
    pub const ENCOUNTER_DISCHARGE: &str = "encounter-discharge";
}
