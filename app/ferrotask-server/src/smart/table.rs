// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The one scope table: every resource group of the REST API, the scope a
//! read and a change of it need, and the roles the record limits it to.
//!
//! A route belongs to the group its first path segment under `/api/v1`
//! names (`docs/architecture.md` section 11.1). A `GET` or `HEAD` needs the
//! group's read scope, every other method its write scope. Each scope is a
//! FerroTASK scope in the extension form of SMART App Launch 2.2.0, Scopes
//! and Launch Context, §Extensibility ("any string starting with `__`"),
//! since no SMART scope names a work plan, a task or a decision module. A
//! path whose first segment names no group fails closed. No specification
//! governs the table: our own design.

use http::Method;

/// The path every REST API route is mounted under, below `{base}`.
pub const API: &str = "/api/v1";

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
    /// The first path segment under `/api/v1`.
    pub segment: &'static str,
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

/// Returns the group of `segment`, its scopes named after it.
macro_rules! group {
    ($segment:literal, $roles:expr) => {
        Group {
            segment: $segment,
            read: concat!("__ferrotask.", $segment, ".read"),
            write: concat!("__ferrotask.", $segment, ".write"),
            roles: $roles,
        }
    };
}

/// Every resource group of the REST API (section 11.1).
pub static GROUPS: [Group; 18] = [
    group!("artefacts", Roles::Scoped),
    group!("approvals", Roles::Scoped),
    group!("grants", Roles::Scoped),
    group!("deployments", Roles::Scoped),
    group!("executions", Roles::Scoped),
    group!("groups", Roles::Scoped),
    group!("tasks", Roles::Scoped),
    group!("proposals", Roles::Scoped),
    group!("holds", Roles::Scoped),
    group!("worklist", Roles::Scoped),
    group!("explanations", Roles::Scoped),
    group!("contests", Roles::Scoped),
    group!("user-mappings", Roles::Administrator),
    group!("settings", Roles::SettingsStaff),
    group!("halts", Roles::ClinicalApproverOrAdministrator),
    group!("callbacks", Roles::Scoped),
    group!("evaluations", Roles::Scoped),
    group!("subscriptions", Roles::Scoped),
];

/// What a path under `{base}` is to the guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Outside the REST API: the health routes and CDS Hooks, which the
    /// bearer guard does not hold.
    Outside,
    /// A route of `group`.
    Group(&'static Group),
    /// Under `/api/v1` and in no group, which fails closed.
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
    let segment = rest
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default();
    GROUPS
        .iter()
        .find(|group| group.segment == segment)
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
    use super::{GROUPS, Place, place, scopes};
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
    fn a_route_takes_its_group_by_its_first_segment() {
        let Place::Group(group) = place("/api/v1/tasks/7/transition") else {
            panic!("a task route has its group");
        };
        assert_eq!(group.segment, "tasks");
        assert_eq!(group.scope(&Method::GET), "__ferrotask.tasks.read");
        assert_eq!(group.scope(&Method::POST), "__ferrotask.tasks.write");
        assert_eq!(group.scope(&Method::HEAD), "__ferrotask.tasks.read");
        assert_eq!(group.scope(&Method::DELETE), "__ferrotask.tasks.write");
    }

    #[test]
    fn an_unscoped_route_under_the_api_fails_closed() {
        assert_eq!(place("/api/v1/unlisted"), Place::Unknown);
        assert_eq!(place("/api/v1"), Place::Unknown);
        assert_eq!(place("/api/v1/"), Place::Unknown);
        assert_eq!(place("/api/v1/taskslist"), Place::Unknown);
    }

    #[test]
    fn the_health_routes_and_cds_hooks_lie_outside() {
        assert_eq!(place("/health/ready"), Place::Outside);
        assert_eq!(place("/cds-services"), Place::Outside);
        assert_eq!(place("/api/v10/tasks"), Place::Outside);
    }

    #[test]
    fn every_group_segment_is_unique() {
        let unique: std::collections::BTreeSet<_> = GROUPS.iter().map(|g| g.segment).collect();
        assert_eq!(unique.len(), GROUPS.len());
    }
}
