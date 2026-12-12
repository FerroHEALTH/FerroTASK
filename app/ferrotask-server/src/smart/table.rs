// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The one scope table: every resource group of the REST API, the classes
//! its routes address, the scope a read and a change of it need, and the
//! roles the record limits it to.
//!
//! A route belongs to the group of the class its path addresses
//! (`docs/architecture.md` sections 11.1 and 11.5): the first segment under
//! the binding's base, or under `/ehr/{ehr_id}/` the third. A `GET` or
//! `HEAD` needs the group's read scope, every other method its write
//! scope. Each scope is a FerroTASK scope in the extension form of SMART
//! App Launch 2.2.0, Scopes and Launch Context, §Extensibility ("any string
//! starting with `__`"), until the SMART on openEHR resource types of the
//! drafts' binding chapters can be parsed. A path whose class names no
//! group fails closed. No specification governs the table: our own design.

use http::Method;

use crate::api::BASE as API;
use crate::api::error::Terminology;

/// Who, beside the scope, a group admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Roles {
    /// Any caller the scope admits; the service checks what it must.
    Scoped,
    /// An administrator (section 11.3, the user mapping).
    Administrator,
    /// A clinical approver or an administrator (section 25.10, the halts).
    ClinicalApproverOrAdministrator,
    /// An administrator, a clinical approver or the privacy officer, each
    /// of whom proposes or approves a settings class (section 25.11).
    SettingsStaff,
}

/// One resource group of section 11.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    /// The group's name, which its scopes carry.
    pub name: &'static str,
    /// The classes the group's routes address.
    pub classes: &'static [&'static str],
    /// The terminology of the group's refusal codes.
    pub terminology: Terminology,
    /// The scope a `GET` or `HEAD` needs.
    pub read: &'static str,
    /// The scope every other method needs.
    pub write: &'static str,
    /// Who, beside the scope, the group admits.
    pub roles: Roles,
}

impl Group {
    /// Returns the scope `method` needs on the group.
    #[must_use]
    pub fn scope(&self, method: &Method) -> &'static str {
        if method == Method::GET || method == Method::HEAD {
            self.read
        } else {
            self.write
        }
    }
}

/// Returns the group `name` over `classes`, its scopes named after it.
macro_rules! group {
    ($name:literal, $classes:expr, $terminology:expr, $roles:expr) => {
        Group {
            name: $name,
            classes: $classes,
            terminology: $terminology,
            read: concat!("__ferrotask.", $name, ".read"),
            write: concat!("__ferrotask.", $name, ".write"),
            roles: $roles,
        }
    };
}

/// Every resource group of the REST API (section 11.1).
pub static GROUPS: [Group; 18] = [
    group!(
        "artefacts",
        &["definition"],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!("approvals", &["approval"], Terminology::Proc, Roles::Scoped),
    group!(
        "grants",
        &["automation_grant"],
        Terminology::Cds,
        Roles::Scoped
    ),
    group!(
        "deployments",
        &["deployment", "versioned_deployment"],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!(
        "executions",
        &[
            "work_plan_execution",
            "task_plan_execution",
            "history_segment"
        ],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!(
        "groups",
        &["group_execution"],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!(
        "tasks",
        &["task_execution"],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!("proposals", &["proposal"], Terminology::Proc, Roles::Scoped),
    group!("holds", &["hold"], Terminology::Proc, Roles::Scoped),
    group!(
        "worklist",
        &["worklist", "population", "change_set"],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!(
        "explanations",
        &["decision_record"],
        Terminology::Cds,
        Roles::Scoped
    ),
    group!(
        "contests",
        &["unattended_act"],
        Terminology::Cds,
        Roles::Scoped
    ),
    group!(
        "user-mappings",
        &["user_mapping"],
        Terminology::Proc,
        Roles::Administrator
    ),
    group!(
        "settings",
        &["setting"],
        Terminology::Proc,
        Roles::SettingsStaff
    ),
    group!(
        "halts",
        &["halt", "safe_mode"],
        Terminology::Proc,
        Roles::ClinicalApproverOrAdministrator
    ),
    group!(
        "callbacks",
        &["callback_notification"],
        Terminology::Proc,
        Roles::Scoped
    ),
    group!(
        "evaluations",
        &["evaluation", "decision_trigger", "decision_service"],
        Terminology::Cds,
        Roles::Scoped
    ),
    group!(
        "subscriptions",
        &["subscription"],
        Terminology::Proc,
        Roles::Scoped
    ),
];

/// What a path under `{base}` is to the guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Outside the REST API: the health routes and CDS Hooks, which the
    /// bearer guard does not hold.
    Outside,
    /// A route of `group`.
    Group(&'static Group),
    /// Under the binding's base and in no group, which fails closed.
    Unknown,
}

/// Returns what `relative`, a path below `{base}`, is.
#[must_use]
pub fn place(relative: &str) -> Place {
    let Some(rest) = relative.strip_prefix(API) else {
        return Place::Outside;
    };
    if !(rest.is_empty() || rest.starts_with('/')) {
        return Place::Outside;
    }
    let mut segments = rest.trim_start_matches('/').split('/');
    let first = segments.next().unwrap_or_default();
    let class = if first == "ehr" {
        segments.nth(1).unwrap_or_default()
    } else {
        first
    };
    GROUPS
        .iter()
        .find(|group| group.classes.contains(&class))
        .map_or(Place::Unknown, Place::Group)
}

/// Returns every scope the table enforces, in table order.
#[must_use]
pub fn scopes() -> Vec<&'static str> {
    GROUPS
        .iter()
        .flat_map(|group| [group.read, group.write])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{API, GROUPS, Place, place, scopes};
    use ferrohealth_smart::scope::is_extension_scope;
    use http::Method;

    #[test]
    fn every_scope_is_a_smart_extension_scope_and_unique() {
        let all = scopes();
        for scope in &all {
            assert!(is_extension_scope(scope), "{scope} is no extension scope");
        }
        let unique: std::collections::BTreeSet<_> = all.iter().collect();
        assert_eq!(unique.len(), all.len(), "a scope is named twice");
    }

    #[test]
    fn a_route_takes_the_group_of_the_class_it_addresses() {
        let Place::Group(group) = place(&format!("{API}/task_execution/7/transition")) else {
            panic!("a task route has its group");
        };
        assert_eq!(group.name, "tasks");
        assert_eq!(group.scope(&Method::GET), "__ferrotask.tasks.read");
        assert_eq!(group.scope(&Method::POST), "__ferrotask.tasks.write");
        assert_eq!(group.scope(&Method::HEAD), "__ferrotask.tasks.read");
        assert_eq!(group.scope(&Method::DELETE), "__ferrotask.tasks.write");
        let Place::Group(group) = place(&format!("{API}/ehr/e1/work_plan_execution/9")) else {
            panic!("a route under an EHR has the group of its class");
        };
        assert_eq!(group.name, "executions");
    }

    #[test]
    fn an_unscoped_route_under_the_api_fails_closed() {
        for path in ["/unlisted", "", "/", "/task_executions", "/ehr", "/ehr/e1"] {
            assert_eq!(place(&format!("{API}{path}")), Place::Unknown, "{path}");
        }
    }

    #[test]
    fn the_health_routes_and_cds_hooks_lie_outside() {
        assert_eq!(place("/health/ready"), Place::Outside);
        assert_eq!(place("/cds-services"), Place::Outside);
        assert_eq!(place(&format!("{API}0/task_execution")), Place::Outside);
    }

    #[test]
    fn every_class_belongs_to_one_group() {
        let classes: Vec<_> = GROUPS.iter().flat_map(|g| g.classes.iter()).collect();
        let unique: std::collections::BTreeSet<_> = classes.iter().collect();
        assert_eq!(unique.len(), classes.len());
        let names: std::collections::BTreeSet<_> = GROUPS.iter().map(|g| g.name).collect();
        assert_eq!(names.len(), GROUPS.len());
    }
}
