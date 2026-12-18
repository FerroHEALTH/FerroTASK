// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Who may change what (`docs/architecture.md` section 25.11): the roles a
//! token carries, the class of a settings change, and the classification
//! of a change from one value of a group to another.
//!
//! A change that widens what the engine does or reads needs a second
//! person; a change in the safe direction takes effect on one person's act.
//! The server decides each change by these types and the console draws
//! them. No specification governs this: our own design.

use crate::settings::GroupValue;
use crate::settings::schema::{CdsClient, Systems};

/// A role the resource server reads from a person's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// The bootstrap administrator claim.
    Administrator,
    /// The `roles.clinical_approver` claim.
    ClinicalApprover,
    /// The `roles.privacy_officer` claim.
    PrivacyOfficer,
    /// The `roles.operator` claim.
    Operator,
    /// The `roles.reviewer` claim.
    Reviewer,
    /// The `roles.assigner` claim: the right to assign and reassign tasks.
    Assigner,
    /// The `roles.record_corrector` claim: the right to correct records.
    RecordCorrector,
}

impl Role {
    /// Every role, in order.
    pub const ALL: [Self; 7] = [
        Self::Administrator,
        Self::ClinicalApprover,
        Self::PrivacyOfficer,
        Self::Operator,
        Self::Reviewer,
        Self::Assigner,
        Self::RecordCorrector,
    ];

    /// Returns the role's name, as an access record codes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Administrator => "administrator",
            Self::ClinicalApprover => "clinical_approver",
            Self::PrivacyOfficer => "privacy_officer",
            Self::Operator => "operator",
            Self::Reviewer => "reviewer",
            Self::Assigner => "assigner",
            Self::RecordCorrector => "record_corrector",
        }
    }
}

/// The class of a change, from the strictest it touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Removing a client, key or system, or turning `unattended_clinical`
    /// off: one administrator or clinical approver, at once.
    SafeDirection,
    /// `journal`, `limits`, the default language, a client's card language:
    /// one administrator, at once.
    Operational,
    /// Adding or widening `cds_clients`, `cdr`, `systems`, `roles`: a second
    /// administrator approves.
    Security,
    /// `terminology`, the time zone, `automation`: a clinical approver or a
    /// second administrator approves.
    ClinicalSafety,
    /// Turning `unattended_clinical` on: a clinical approver approves.
    UnattendedOn,
    /// `retention`, `decision_record`: the privacy officer approves.
    Privacy,
}

impl Class {
    /// Every class, in order.
    pub const ALL: [Self; 6] = [
        Self::SafeDirection,
        Self::Operational,
        Self::Security,
        Self::ClinicalSafety,
        Self::UnattendedOn,
        Self::Privacy,
    ];

    /// Returns whether one person's act makes the change effective.
    #[must_use]
    pub const fn at_once(self) -> bool {
        matches!(self, Self::SafeDirection | Self::Operational)
    }

    /// Returns the roles of which a person holds one to propose a change of
    /// this class.
    #[must_use]
    pub const fn proposers(self) -> &'static [Role] {
        match self {
            Self::SafeDirection | Self::ClinicalSafety | Self::UnattendedOn => {
                &[Role::Administrator, Role::ClinicalApprover]
            }
            Self::Operational | Self::Security | Self::Privacy => &[Role::Administrator],
        }
    }

    /// Returns the roles of which a person other than the proposer holds
    /// one to approve a change of this class.
    #[must_use]
    pub const fn approvers(self) -> &'static [Role] {
        match self {
            Self::SafeDirection | Self::Operational | Self::Security => &[Role::Administrator],
            Self::ClinicalSafety => &[Role::ClinicalApprover, Role::Administrator],
            Self::UnattendedOn => &[Role::ClinicalApprover],
            Self::Privacy => &[Role::PrivacyOfficer],
        }
    }
}

/// Returns the class of the change from `old` to `new`, both of one group.
#[must_use]
pub fn classify(old: &GroupValue, new: &GroupValue) -> Class {
    match (old, new) {
        (GroupValue::Journal(_) | GroupValue::Limits(_) | GroupValue::Worklist(_), _) => {
            Class::Operational
        }
        (GroupValue::Locale(o), GroupValue::Locale(n)) => {
            if o.time_zone == n.time_zone {
                Class::Operational
            } else {
                Class::ClinicalSafety
            }
        }
        (GroupValue::Automation(o), GroupValue::Automation(n)) => {
            match (o.unattended_clinical, n.unattended_clinical) {
                (false, true) => Class::UnattendedOn,
                (true, false) => Class::SafeDirection,
                _ => Class::ClinicalSafety,
            }
        }
        (GroupValue::Terminology(_), _) => Class::ClinicalSafety,
        (GroupValue::Retention(_) | GroupValue::DecisionRecord(_), _) => Class::Privacy,
        (GroupValue::CdsClients(o), GroupValue::CdsClients(n)) => clients(o, n),
        (GroupValue::Systems(o), GroupValue::Systems(n)) => {
            if removes_only(o, n) {
                Class::SafeDirection
            } else {
                Class::Security
            }
        }
        _ => Class::Security,
    }
}

/// A client list change: removing clients or keys is the safe direction,
/// changing only card languages is operational, and anything else is
/// security.
fn clients(old: &[CdsClient], new: &[CdsClient]) -> Class {
    let narrowed = new.iter().all(|client| {
        old.iter().any(|before| {
            before.iss == client.iss
                && client.jku.iter().all(|jku| before.jku.contains(jku))
                && (client.jwks_uri.is_none() || client.jwks_uri == before.jwks_uri)
                && client.clock_tolerance_seconds <= before.clock_tolerance_seconds
                && client.language == before.language
                && client
                    .algorithms()
                    .iter()
                    .all(|algorithm| before.algorithms().contains(algorithm))
        })
    });
    if narrowed {
        return Class::SafeDirection;
    }
    let languages_only = old.len() == new.len()
        && old.iter().zip(new).all(|(before, after)| {
            before.iss == after.iss
                && before.jku == after.jku
                && before.jwks_uri == after.jwks_uri
                && before.clock_tolerance_seconds == after.clock_tolerance_seconds
                && before.algorithms() == after.algorithms()
        });
    if languages_only {
        Class::Operational
    } else {
        Class::Security
    }
}

/// Returns whether `new` only removes systems and organisations `old`
/// holds.
fn removes_only(old: &Systems, new: &Systems) -> bool {
    new.services
        .iter()
        .all(|system| old.services.contains(system))
        && new
            .organisations
            .iter()
            .all(|organisation| old.organisations.contains(organisation))
}

#[cfg(test)]
mod tests {
    use super::{Class, classify};
    use crate::settings::GroupValue;
    use crate::settings::schema::{Automation, CdsClient, Locale, Organisation, Systems};

    fn client(iss: &str, language: Option<&str>) -> CdsClient {
        CdsClient {
            iss: iss.to_owned(),
            jku: vec![format!("{iss}/jwks")],
            jwks_uri: None,
            clock_tolerance_seconds: 60,
            language: language.map(str::to_owned),
            algorithms: None,
        }
    }

    fn organisation(id: &str) -> Organisation {
        Organisation {
            namespace: "local".to_owned(),
            id: id.to_owned(),
            endpoint: format!("https://{id}.example"),
            client_id: id.to_owned(),
        }
    }

    #[test]
    fn removing_an_organisation_is_the_safe_direction_and_adding_one_is_security() {
        let both = GroupValue::Systems(Systems {
            services: Vec::new(),
            organisations: vec![organisation("radiology"), organisation("pharmacy")],
        });
        let one = GroupValue::Systems(Systems {
            services: Vec::new(),
            organisations: vec![organisation("radiology")],
        });
        assert_eq!(Class::SafeDirection, classify(&both, &one));
        assert_eq!(Class::Security, classify(&one, &both));
        let mut moved = organisation("radiology");
        moved.endpoint = "https://elsewhere.example".to_owned();
        let moved = GroupValue::Systems(Systems {
            services: Vec::new(),
            organisations: vec![moved],
        });
        assert_eq!(Class::Security, classify(&one, &moved), "a new endpoint");
    }

    #[test]
    fn narrowing_a_clients_algorithms_is_safe_and_widening_them_is_security() {
        use ferrohealth_smart::jws::algorithm::Algorithm;
        let all = client("https://a.example", None);
        let mut post_quantum = all.clone();
        post_quantum.algorithms = Some(vec![Algorithm::MlDsa65]);
        assert_eq!(
            Class::SafeDirection,
            classify(
                &GroupValue::CdsClients(vec![all.clone()]),
                &GroupValue::CdsClients(vec![post_quantum.clone()])
            )
        );
        assert_eq!(
            Class::Security,
            classify(
                &GroupValue::CdsClients(vec![post_quantum]),
                &GroupValue::CdsClients(vec![all])
            )
        );
    }

    #[test]
    fn a_change_is_classed_by_its_direction() {
        let on = GroupValue::Automation(Automation {
            unattended_clinical: true,
        });
        let off = GroupValue::Automation(Automation {
            unattended_clinical: false,
        });
        assert_eq!(Class::UnattendedOn, classify(&off, &on), "turning A2b on");
        assert_eq!(Class::SafeDirection, classify(&on, &off), "turning A2b off");
        let a = client("https://a.example", None);
        let b = client("https://b.example", None);
        assert_eq!(
            Class::Security,
            classify(
                &GroupValue::CdsClients(vec![a.clone()]),
                &GroupValue::CdsClients(vec![a.clone(), b.clone()])
            ),
            "adding a client"
        );
        assert_eq!(
            Class::SafeDirection,
            classify(
                &GroupValue::CdsClients(vec![a.clone(), b]),
                &GroupValue::CdsClients(vec![a.clone()])
            ),
            "removing a client"
        );
        assert_eq!(
            Class::Operational,
            classify(
                &GroupValue::CdsClients(vec![a]),
                &GroupValue::CdsClients(vec![client("https://a.example", Some("nl"))])
            ),
            "a card language"
        );
        let zone = |z: Option<&str>| {
            GroupValue::Locale(Locale {
                default_language: None,
                time_zone: z.map(str::to_owned),
                territory: None,
            })
        };
        assert_eq!(
            Class::ClinicalSafety,
            classify(&zone(None), &zone(Some("Europe/Amsterdam"))),
            "the time zone"
        );
    }
}
