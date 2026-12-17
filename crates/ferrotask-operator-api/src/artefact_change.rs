// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a caller sends to change an artefact: a lifecycle move, a row of
//! its approval records and its retirement (`docs/architecture.md` sections
//! 10.2, 11.1 and 25.10).
//!
//! `PUT /definition/{id}/lifecycle_state` takes a [`LifecycleMove`],
//! `POST /definition/{id}/approval` an [`ApprovalPost`] by its `_type`: an
//! approval with the confirmed action classes, an A2b grant with the
//! controller's recorded basis, or the withdrawal of a grant, and
//! `POST /definition/{id}/retirement` a [`Retire`]. The server
//! reads these types and the console writes them, so both compile against
//! one wire shape. None carries instance data.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A lifecycle move: the state a loaded artefact moves to (PROC 2.0.0
/// draft, `set_lifecycle_state`).
///
/// The state stays text, so a state the draft does not name is refused by
/// the move's rule (D8) and never by the reader.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleMove {
    /// The state to move to, `deprecated` or `rejected`.
    pub lifecycle_state: String,
}

/// A row a caller posts to an artefact's approval records, by its `_type`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "_type")]
pub enum ApprovalPost {
    /// An approval of the draft artefact.
    #[serde(rename = "APPROVAL")]
    Approval(Approve),
    /// An A2b grant on the approved artefact.
    #[serde(rename = "AUTOMATION_GRANT")]
    Grant(Enable),
    /// The withdrawal of a grant in force.
    #[serde(rename = "GRANT_WITHDRAWAL")]
    Withdrawal(Withdraw),
}

/// One operation whose declared class the approver confirms.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedOperation {
    /// `SYSTEM_CALL.service`.
    pub service: String,
    /// `SYSTEM_CALL.operation`.
    pub operation: String,
    /// The class the approver confirms.
    pub class: String,
}

/// An approval the caller asks for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    /// The class of every output, by output name, as confirmed.
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    /// The class of every configured operation the artefact calls.
    #[serde(default)]
    pub operations: Vec<ConfirmedOperation>,
    /// Why it is approved.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
}

/// The grounds of GDPR Art 22(2) (profile, `ART22_GROUND`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Art22Ground {
    /// Art 22(2)(a), necessary for a contract.
    Contract,
    /// Art 22(2)(b), authorised by Union or Member State law.
    Law,
    /// Art 22(2)(c), the data subject's explicit consent.
    ExplicitConsent,
}

impl Art22Ground {
    /// Every ground, in the Article's order.
    pub const ALL: [Self; 3] = [Self::Contract, Self::Law, Self::ExplicitConsent];

    /// Returns the ground as the profile spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Contract => "contract",
            Self::Law => "law",
            Self::ExplicitConsent => "explicit_consent",
        }
    }
}

/// The GDPR Art 9(2) grounds Art 22(4) admits (profile, `ART9_GROUND`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Art9Ground {
    /// Art 9(2)(a).
    ExplicitConsent,
    /// Art 9(2)(g).
    SubstantialPublicInterest,
}

impl Art9Ground {
    /// Every ground, in the Article's order.
    pub const ALL: [Self; 2] = [Self::ExplicitConsent, Self::SubstantialPublicInterest];

    /// Returns the ground as the profile spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExplicitConsent => "explicit_consent",
            Self::SubstantialPublicInterest => "substantial_public_interest",
        }
    }
}

/// The controller's basis a grant records (section 10.2); a member left
/// out is refused by the grant's checks, never defaulted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Basis {
    /// The GDPR Art 22(2) ground.
    pub art22: Option<Art22Ground>,
    /// The GDPR Art 9(2) ground.
    pub art9: Option<Art9Ground>,
    /// The reference to the suitable measures.
    pub measures_reference: Option<String>,
    /// The reference to the controller's Art 35 assessment.
    pub assessment_reference: Option<String>,
}

/// A grant the caller asks for: the profile's `AUTOMATION_GRANT` without
/// what the service assigns.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Enable {
    /// On a module, the outputs granted, each of class `score`.
    #[serde(default)]
    pub outputs: Vec<String>,
    /// On a work plan definition, the plan items whose patient-derived
    /// priority is granted.
    #[serde(default)]
    pub tasks: Vec<String>,
    /// Why it is granted.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
    /// The controller's recorded basis.
    #[serde(default)]
    pub basis: Basis,
}

/// A withdrawal the caller asks for: the grant it ends and why.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Withdraw {
    /// The grant's row, `grant-{n}`.
    pub grant: String,
    /// Why it is withdrawn.
    pub reason: String,
}

/// A retirement the caller asks for: why the artefact is retired and the
/// customer's risk assessment reference (section 25.10).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Retire {
    /// Why it is retired.
    pub reason: String,
    /// The customer's risk assessment reference.
    pub risk_reference: String,
}

#[cfg(test)]
mod tests {
    use super::{ApprovalPost, Art9Ground, Art22Ground, Retire, Withdraw};

    #[test]
    fn a_retirement_reads_its_reason_and_risk_reference_and_nothing_else() {
        let read: Retire =
            serde_json::from_str(r#"{"reason":"synthetic","risk_reference":"RISK-9"}"#)
                .expect("the retirement reads");
        assert_eq!("RISK-9", read.risk_reference);
        assert!(
            serde_json::from_str::<Retire>(r#"{"reason":"synthetic"}"#).is_err(),
            "a retirement with no risk reference is refused"
        );
        assert!(
            serde_json::from_str::<Retire>(
                r#"{"reason":"synthetic","risk_reference":"RISK-9","tag":"x"}"#
            )
            .is_err(),
            "a member the retirement does not define is refused"
        );
    }

    #[test]
    fn a_row_is_named_by_its_type() {
        let posted = ApprovalPost::Withdrawal(Withdraw {
            grant: String::from("grant-1"),
            reason: String::from("synthetic"),
        });
        let text = serde_json::to_string(&posted).expect("the row serializes");
        assert!(text.contains("\"_type\":\"GRANT_WITHDRAWAL\""), "{text}");
        let read: ApprovalPost = serde_json::from_str(&text).expect("the row reads");
        assert_eq!(posted, read);
    }

    #[test]
    fn each_ground_is_spelled_as_the_profile_spells_it() {
        for ground in Art22Ground::ALL {
            let text = serde_json::to_string(&ground).expect("the ground serializes");
            assert_eq!(format!("\"{}\"", ground.as_str()), text);
        }
        for ground in Art9Ground::ALL {
            let text = serde_json::to_string(&ground).expect("the ground serializes");
            assert_eq!(format!("\"{}\"", ground.as_str()), text);
        }
    }
}
