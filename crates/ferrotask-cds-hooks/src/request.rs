// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The body a CDS Client posts to a CDS Service (CDS Hooks 2.0.1, Calling a
//! CDS Service), with the hook context and the FHIR R4 resources it
//! carries.
//!
//! The context members the library's hooks share are typed: `userId`,
//! `patientId` and `encounterId` as the strings they are, `selections` as
//! its references, and `draftOrders` as the FHIR R4 `Bundle` the hook
//! definitions name ("For context fields that may contain multiple FHIR
//! resources, the field SHOULD be defined as a FHIR Bundle"). Every other
//! member is kept as its raw JSON, since a deployment may bind any hook.
//! No `Debug` rendering shows an identifier, a resource or a token.

use std::collections::BTreeMap;
use std::fmt;

use fhir_types::r4::bundle::Bundle;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

/// A hook call's body.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRequest {
    /// The hook that triggered the call.
    pub hook: String,
    /// The UUID of this hook call.
    pub hook_instance: String,
    /// The base URL of the CDS Client's FHIR server.
    #[serde(default)]
    pub fhir_server: Option<String>,
    /// The access token to the CDS Client's FHIR server, which FerroTASK
    /// never uses (`docs/architecture.md` section 11.3).
    #[serde(default)]
    pub fhir_authorization: Option<FhirAuthorization>,
    /// The hook context.
    pub context: Context,
    /// The FHIR data the CDS Client prefetched, which FerroTASK asks for
    /// none of and never reads.
    #[serde(default)]
    pub prefetch: Option<BTreeMap<String, Box<RawValue>>>,
}

impl fmt::Debug for HookRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookRequest")
            .field("hook", &self.hook)
            .field("fhir_authorization", &self.fhir_authorization.is_some())
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

/// The `fhirAuthorization` of a hook call (CDS Hooks 2.0.1, Passing the
/// Access Token to the CDS Service). `Debug` shows none of its values.
#[derive(Deserialize)]
pub struct FhirAuthorization {
    /// The access token to the CDS Client's FHIR server.
    pub access_token: String,
    /// `Bearer`.
    pub token_type: String,
    /// The token's lifetime in seconds.
    pub expires_in: u64,
    /// The scopes the token grants.
    pub scope: String,
    /// The OAuth 2.0 client identifier of the CDS Service.
    pub subject: String,
    /// The FHIR id of the patient the token is scoped to.
    #[serde(default)]
    pub patient: Option<String>,
}

impl fmt::Debug for FhirAuthorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FhirAuthorization").finish_non_exhaustive()
    }
}

/// The hook context (CDS Hooks 2.0.1, Context).
#[derive(Default)]
pub struct Context {
    /// The user, a FHIR reference such as `Practitioner/123`.
    pub user_id: Option<String>,
    /// The FHIR id of the patient in context.
    pub patient_id: Option<String>,
    /// The FHIR id of the encounter in context.
    pub encounter_id: Option<String>,
    /// The references of the selected orders (`order-select`).
    pub selections: Option<Vec<String>>,
    /// The draft orders (`order-select`, `order-sign`), as a FHIR R4
    /// `Bundle`.
    pub draft_orders: Option<Box<Bundle>>,
    /// Every other member, by name, as its JSON.
    pub other: BTreeMap<String, Box<RawValue>>,
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("user_id", &self.user_id.is_some())
            .field("patient_id", &self.patient_id.is_some())
            .field("encounter_id", &self.encounter_id.is_some())
            .field("selections", &self.selections.as_ref().map(Vec::len))
            .field("draft_orders", &self.draft_orders.is_some())
            .field("other", &self.other.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl<'de> Deserialize<'de> for Context {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ContextVisitor)
    }
}

/// Reads a context object member by member.
struct ContextVisitor;

impl<'de> Visitor<'de> for ContextVisitor {
    type Value = Context;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a CDS Hooks context object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Context, A::Error> {
        let mut context = Context::default();
        while let Some(name) = map.next_key::<String>()? {
            match name.as_str() {
                "userId" => context.user_id = Some(map.next_value()?),
                "patientId" => context.patient_id = Some(map.next_value()?),
                "encounterId" => context.encounter_id = Some(map.next_value()?),
                "selections" => context.selections = Some(map.next_value()?),
                "draftOrders" => context.draft_orders = Some(Box::new(map.next_value()?)),
                _ => {
                    let value: Box<RawValue> = map.next_value()?;
                    context.other.insert(name, value);
                }
            }
        }
        Ok(context)
    }
}

#[cfg(test)]
mod tests {
    use super::HookRequest;

    #[test]
    fn a_patient_view_call_reads_its_user_and_patient_and_keeps_other_members() {
        let request: HookRequest = serde_json::from_str(
            r#"{
              "hookInstance": "d1577c69-dfbe-44ad-ba6d-3e05e953b2ea",
              "fhirServer": "https://fhir.example.org",
              "hook": "patient-view",
              "fhirAuthorization": {
                "access_token": "secret", "token_type": "Bearer", "expires_in": 300,
                "scope": "user/Patient.read", "subject": "cds-service"
              },
              "context": {"userId": "Practitioner/example", "patientId": "1288992", "encounterId": "89284", "site": {"a": 1}}
            }"#,
        )
        .unwrap();
        assert_eq!("patient-view", request.hook);
        assert_eq!(
            Some("Practitioner/example"),
            request.context.user_id.as_deref()
        );
        assert_eq!(Some("1288992"), request.context.patient_id.as_deref());
        assert_eq!(
            vec!["site"],
            request.context.other.keys().collect::<Vec<_>>()
        );
        let debug = format!("{request:?}");
        for value in ["secret", "Practitioner/example", "1288992", "89284"] {
            assert!(!debug.contains(value), "{debug}");
        }
    }

    #[test]
    fn draft_orders_are_a_fhir_r4_bundle() {
        let request: HookRequest = serde_json::from_str(
            r#"{
              "hookInstance": "d1577c69-dfbe-44ad-ba6d-3e05e953b2ea",
              "hook": "order-sign",
              "context": {
                "userId": "PractitionerRole/123", "patientId": "1288992",
                "draftOrders": {"resourceType": "Bundle", "type": "collection", "entry": [
                  {"resource": {"resourceType": "MedicationRequest", "id": "smart-MedicationRequest-103",
                    "status": "draft", "intent": "order", "subject": {"reference": "Patient/1288992"},
                    "medicationCodeableConcept": {"text": "Amoxicillin"}}}
                ]}
              }
            }"#,
        )
        .unwrap();
        let bundle = request.context.draft_orders.unwrap();
        assert_eq!(1, bundle.entry.len());
    }

    #[test]
    fn a_draft_orders_member_that_is_no_bundle_is_refused() {
        let refused = serde_json::from_str::<HookRequest>(
            r#"{"hookInstance": "x", "hook": "order-sign",
               "context": {"draftOrders": {"resourceType": "Bundle", "type": "collection", "bogus": 1}}}"#,
        );
        assert!(refused.is_err());
    }

    #[test]
    fn a_call_without_context_or_hook_instance_is_refused() {
        assert!(
            serde_json::from_str::<HookRequest>(r#"{"hook": "patient-view", "context": {}}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<HookRequest>(r#"{"hook": "patient-view", "hookInstance": "x"}"#)
                .is_err()
        );
    }
}
