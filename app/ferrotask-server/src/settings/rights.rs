// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Who may change what (`docs/architecture.md` section 25.11).
//!
//! A change that widens what the engine does or reads needs a second
//! person; a change in the safe direction takes effect on one person's act.
//! No specification governs this: our own design.

use std::collections::BTreeSet;

use crate::smart::cds::algorithms;
use ferrotask_operator_api::settings::GroupValue;
use ferrotask_operator_api::settings::schema::{CdsClient, Systems};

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

/// The person acting, by token subject and roles. `Debug` names no
/// subject.
#[derive(Clone, PartialEq, Eq)]
pub struct Person {
    subject: String,
    roles: BTreeSet<Role>,
}

impl std::fmt::Debug for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Person")
            .field("roles", &self.roles)
            .finish_non_exhaustive()
    }
}

impl Person {
    /// Creates the person `subject` holding `roles`.
    #[must_use]
    pub fn new(subject: impl Into<String>, roles: impl IntoIterator<Item = Role>) -> Self {
        Self {
            subject: subject.into(),
            roles: roles.into_iter().collect(),
        }
    }

    /// Returns the token subject.
    #[must_use]
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Returns the roles the person holds, in order.
    pub fn roles(&self) -> impl Iterator<Item = Role> + '_ {
        self.roles.iter().copied()
    }

    /// Returns whether the person holds `role`.
    #[must_use]
    pub fn holds(&self, role: Role) -> bool {
        self.roles.contains(&role)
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
    /// Returns whether one person's act makes the change effective.
    #[must_use]
    pub const fn at_once(self) -> bool {
        matches!(self, Self::SafeDirection | Self::Operational)
    }

    /// Returns whether `person` may propose a change of this class.
    #[must_use]
    pub fn may_propose(self, person: &Person) -> bool {
        match self {
            Self::SafeDirection | Self::ClinicalSafety | Self::UnattendedOn => {
                person.holds(Role::Administrator) || person.holds(Role::ClinicalApprover)
            }
            Self::Operational | Self::Security | Self::Privacy => person.holds(Role::Administrator),
        }
    }

    /// Returns whether `approver` may approve a change of this class that
    /// `proposer` proposed; the proposer never approves.
    #[must_use]
    pub fn may_approve(self, approver: &Person, proposer: &str) -> bool {
        if approver.subject() == proposer {
            return false;
        }
        match self {
            Self::SafeDirection | Self::Operational | Self::Security => {
                approver.holds(Role::Administrator)
            }
            Self::ClinicalSafety => {
                approver.holds(Role::ClinicalApprover) || approver.holds(Role::Administrator)
            }
            Self::UnattendedOn => approver.holds(Role::ClinicalApprover),
            Self::Privacy => approver.holds(Role::PrivacyOfficer),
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
                && algorithms(client)
                    .iter()
                    .all(|algorithm| algorithms(before).contains(algorithm))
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
                && algorithms(before) == algorithms(after)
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
    use super::{Class, Person, Role, classify};
    use ferrotask_operator_api::settings::GroupValue;
    use ferrotask_operator_api::settings::schema::{
        Automation, CdsClient, Locale, Organisation, Systems,
    };

    fn admin(subject: &str) -> Person {
        Person::new(subject, [Role::Administrator])
    }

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
    fn a_proposer_never_approves() {
        for class in [
            Class::Security,
            Class::ClinicalSafety,
            Class::Privacy,
            Class::UnattendedOn,
        ] {
            let person = Person::new(
                "p1",
                [
                    Role::Administrator,
                    Role::ClinicalApprover,
                    Role::PrivacyOfficer,
                ],
            );
            assert!(!class.may_approve(&person, "p1"), "{class:?}");
        }
    }

    #[test]
    fn each_class_takes_its_approver() {
        let clinician = Person::new("c1", [Role::ClinicalApprover]);
        let privacy = Person::new("o1", [Role::PrivacyOfficer]);
        assert!(
            Class::Security.may_approve(&admin("a2"), "a1"),
            "a second administrator"
        );
        assert!(
            !Class::Security.may_approve(&clinician, "a1"),
            "not a clinician"
        );
        assert!(
            Class::ClinicalSafety.may_approve(&clinician, "a1"),
            "a clinical approver"
        );
        assert!(
            Class::ClinicalSafety.may_approve(&admin("a2"), "a1"),
            "or a second administrator"
        );
        assert!(
            Class::UnattendedOn.may_approve(&clinician, "a1"),
            "a clinical approver"
        );
        assert!(
            !Class::UnattendedOn.may_approve(&admin("a2"), "a1"),
            "never an administrator alone"
        );
        assert!(
            Class::Privacy.may_approve(&privacy, "a1"),
            "the privacy officer"
        );
        assert!(
            !Class::Privacy.may_approve(&admin("a2"), "a1"),
            "not an administrator"
        );
    }

    #[test]
    fn operational_and_safe_changes_take_effect_at_once() {
        assert!(Class::Operational.at_once(), "operational");
        assert!(Class::SafeDirection.at_once(), "safe direction");
        assert!(
            !Class::Security.at_once(),
            "security waits for a second person"
        );
        assert!(
            Class::SafeDirection.may_propose(&Person::new("c1", [Role::ClinicalApprover])),
            "a clinician may stop A2b"
        );
        assert!(
            !Class::Operational.may_propose(&Person::new("c1", [Role::ClinicalApprover])),
            "not limits"
        );
    }

    #[test]
    fn narrowing_a_clients_algorithms_is_safe_and_widening_them_is_security() {
        use ferrohealth_smart::jws::algorithm::Algorithm;
        let all = client("https://a.example", None);
        let mut post_quantum = all.clone();
        post_quantum.algorithms = Some(vec![Algorithm::MlDsa65.name().to_owned()]);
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
