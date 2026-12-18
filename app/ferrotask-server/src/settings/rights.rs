// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The person acting on the settings, by token subject and roles.
//!
//! Whether they may propose or approve a change follows the classes and
//! roles of [`ferrotask_operator_api::settings::rights`]
//! (`docs/architecture.md` section 25.11). No specification governs this:
//! our own design.

use std::collections::BTreeSet;

use ferrotask_operator_api::settings::rights::{Class, Role};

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
    /// Returns whether the person may propose a change of `class`.
    #[must_use]
    pub fn may_propose(&self, class: Class) -> bool {
        class.proposers().iter().any(|role| self.holds(*role))
    }

    /// Returns whether the person may approve a change of `class` that
    /// `proposer` proposed; the proposer never approves.
    #[must_use]
    pub fn may_approve(&self, class: Class, proposer: &str) -> bool {
        self.subject() != proposer && class.approvers().iter().any(|role| self.holds(*role))
    }
}

#[cfg(test)]
mod tests {
    use super::Person;
    use ferrotask_operator_api::settings::rights::{Class, Role};

    fn admin(subject: &str) -> Person {
        Person::new(subject, [Role::Administrator])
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
            assert!(!person.may_approve(class, "p1"), "{class:?}");
        }
    }

    #[test]
    fn each_class_takes_its_approver() {
        let clinician = Person::new("c1", [Role::ClinicalApprover]);
        let privacy = Person::new("o1", [Role::PrivacyOfficer]);
        assert!(
            admin("a2").may_approve(Class::Security, "a1"),
            "a second administrator"
        );
        assert!(
            !clinician.may_approve(Class::Security, "a1"),
            "not a clinician"
        );
        assert!(
            clinician.may_approve(Class::ClinicalSafety, "a1"),
            "a clinical approver"
        );
        assert!(
            admin("a2").may_approve(Class::ClinicalSafety, "a1"),
            "or a second administrator"
        );
        assert!(
            clinician.may_approve(Class::UnattendedOn, "a1"),
            "a clinical approver"
        );
        assert!(
            !admin("a2").may_approve(Class::UnattendedOn, "a1"),
            "never an administrator alone"
        );
        assert!(
            privacy.may_approve(Class::Privacy, "a1"),
            "the privacy officer"
        );
        assert!(
            !admin("a2").may_approve(Class::Privacy, "a1"),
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
            Person::new("c1", [Role::ClinicalApprover]).may_propose(Class::SafeDirection),
            "a clinician may stop A2b"
        );
        assert!(
            !Person::new("c1", [Role::ClinicalApprover]).may_propose(Class::Operational),
            "not limits"
        );
    }
}
