// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The one access table: every route of the REST API and the operator API
//! with the SMART on openEHR family and permission it needs and the roles
//! beside it.
//!
//! The scopes are SMART on openEHR's (`master08 §Resource Scopes`,
//! `<compartment>/<resource>.<permissions>`), with the resource families the
//! PROC 2.0.0 and CDS 3.0.0 drafts' chapters "REST binding (ITS)" add to the
//! draft's closed list (`docs/architecture.md` section 11.5): `plan-`,
//! `execution-` and `task-` over a work plan's `DEFINITION_ID`, `module-`
//! and `evaluation-` over a `MODULE_ID`, and `admin-` over an area of the
//! governance records. A route names its resource in its path, holds it in
//! the record it touches, or covers every resource; a route whose resource
//! is a record's is checked by its handler once the record is read
//! ([`crate::api::Principal::authorise`]). A route the table does not name
//! fails closed. The families and their rules are FerroTASK's own design,
//! registered through `ferrohealth-smart`'s product families.

use std::sync::LazyLock;

use ferrohealth_smart::openehr::smart_scopes::{Extension, Families, Permission};
use http::Method;

use crate::api::BASE as API;
use crate::api::error::Terminology;
use crate::api::operator::BASE as OPERATOR;

/// Who, beside the scope, a route admits.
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
    /// An operator (section 12, the operator API's instance reads).
    Operator,
}

/// A resource family of the drafts' binding chapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// `plan-<definitionId>`: Task Planning definitions.
    Plan,
    /// `module-<moduleId>`: decision modules.
    Module,
    /// `execution-<definitionId>`: work plan executions of a definition.
    Execution,
    /// `task-<definitionId>`: task executions of a definition's executions.
    Task,
    /// `evaluation-<moduleId>`: evaluations and decision records of a
    /// module.
    Evaluation,
    /// `admin-<area>`: governance records with no clinical data.
    Admin,
}

impl Family {
    /// Every family, in registration order.
    pub const ALL: [Self; 6] = [
        Self::Plan,
        Self::Module,
        Self::Execution,
        Self::Task,
        Self::Evaluation,
        Self::Admin,
    ];

    /// The family's name, the text before the `-` of its scopes.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Module => "module",
            Self::Execution => "execution",
            Self::Task => "task",
            Self::Evaluation => "evaluation",
            Self::Admin => "admin",
        }
    }

    /// The terminology of the refusal codes of the family's routes.
    #[must_use]
    pub const fn terminology(self) -> Terminology {
        match self {
            Self::Module | Self::Evaluation => Terminology::Cds,
            Self::Plan | Self::Execution | Self::Task | Self::Admin => Terminology::Proc,
        }
    }

    /// The family as `ferrohealth-smart` registers it.
    ///
    /// # Panics
    ///
    /// Never: [`FAMILIES`] registers every family, which a unit test holds.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "families() registers every Family::ALL entry, which every_family_is_registered checks"
    )]
    pub fn extension(self) -> Extension {
        FAMILIES
            .get(self.name())
            .expect("every family should be registered")
    }
}

/// The families' registry, read by the guard and by every handler.
pub static FAMILIES: LazyLock<Families> = LazyLock::new(families);

/// The registry: the record families are an EHR's data, so a `patient/`
/// grant counts on them for the launch context's EHR, and a bare `system/`
/// wildcard on execution and task records counts only for a listed system.
#[expect(
    clippy::expect_used,
    reason = "the names and capabilities are constants that every_family_is_registered builds"
)]
fn families() -> Families {
    const PROC: &str = "openehr-proc-permission-v1";
    const CDS: &str = "openehr-cds-permission-v1";
    let family = |name: &'static str, capability: &'static str| {
        Extension::new(name)
            .and_then(|extension| extension.with_capability(capability))
            .expect("a family name and capability should be well formed")
    };
    Families::new([
        family("plan", PROC),
        family("module", CDS),
        family("execution", PROC)
            .with_ehr_data()
            .with_backend_only_wildcard(),
        family("task", PROC)
            .with_ehr_data()
            .with_backend_only_wildcard(),
        family("evaluation", CDS).with_ehr_data(),
        family("admin", PROC),
    ])
    .expect("every family should be registered once")
}

/// Where a route's resource, the id its scope's pattern matches, is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    /// The record the route touches or the body it carries, which the
    /// handler reads before it authorises.
    Record,
    /// The governance area, for an `admin-` route.
    Area(&'static str),
    /// No one resource: only a pattern that covers every id grants it.
    Every,
    /// No resource and no token: the route answers no data of any person
    /// (the ITS-REST System API's `OPTIONS` on the base).
    Public,
}

/// The API a route is served under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The REST API, the drafts' binding under [`API`].
    Rest,
    /// The operator API of section 12 under [`OPERATOR`], outside the binding.
    Operator,
}

impl Surface {
    /// Returns the base path the surface's routes are mounted under.
    #[must_use]
    pub const fn base(self) -> &'static str {
        match self {
            Self::Rest => API,
            Self::Operator => OPERATOR,
        }
    }
}

/// One route of the REST API or the operator API and what it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The API the route is served under.
    pub surface: Surface,
    /// The method.
    pub method: Method,
    /// The route template below the binding's base.
    pub route: &'static str,
    /// The resource family.
    pub family: Family,
    /// The permission.
    pub permission: Permission,
    /// Where the resource is.
    pub resource: Resource,
    /// Who, beside the scope, the route admits.
    pub roles: Roles,
    /// The second family of a definition or deployment route, whose record
    /// is or deploys a work plan definition or a decision module.
    pub also: Option<Family>,
}

impl Rule {
    /// The families the route's record may be of.
    #[must_use]
    pub fn families(&self) -> Vec<Family> {
        std::iter::once(self.family).chain(self.also).collect()
    }

    /// The scope of every family [`Rule::example_scope`] names, for the
    /// family and the second family alike.
    #[must_use]
    pub fn example_scopes(&self) -> Vec<String> {
        if self.resource == Resource::Public {
            return Vec::new();
        }
        self.families()
            .into_iter()
            .map(|family| {
                Self {
                    family,
                    also: None,
                    ..self.clone()
                }
                .example_scope()
            })
            .collect()
    }

    /// The scope that grants the route for every resource to a user,
    /// `user/<family>-*.<permission>`, or the area's for an `admin-` route.
    #[must_use]
    pub fn example_scope(&self) -> String {
        let letter = match self.permission {
            Permission::Create => 'c',
            Permission::Read => 'r',
            Permission::Update => 'u',
            Permission::Delete => 'd',
            Permission::Search => 's',
        };
        let pattern = match self.resource {
            Resource::Area(area) => area,
            Resource::Record | Resource::Every => "*",
            Resource::Public => return String::from("no token"),
        };
        format!("user/{}-{pattern}.{letter}", self.family.name())
    }
}

/// Returns the rule of `method` on `route` for `family`, admitting any
/// caller its scope admits.
const fn rule(
    method: Method,
    route: &'static str,
    family: Family,
    permission: Permission,
    resource: Resource,
) -> Rule {
    Rule {
        surface: Surface::Rest,
        method,
        route,
        family,
        permission,
        resource,
        roles: Roles::Scoped,
        also: None,
    }
}

/// Returns the rule of a definition or deployment route, `method` on
/// `route`, whose record is or deploys a work plan definition (`plan-`) or a
/// decision module (`module-`) and is checked by its handler once it is read.
const fn artefact(method: Method, route: &'static str, permission: Permission) -> Rule {
    Rule {
        surface: Surface::Rest,
        method,
        route,
        family: Family::Plan,
        permission,
        resource: Resource::Record,
        roles: Roles::Scoped,
        also: Some(Family::Module),
    }
}

/// Returns the rule of `method` on `route` that takes no token.
const fn public(method: Method, route: &'static str) -> Rule {
    Rule {
        surface: Surface::Rest,
        method,
        route,
        family: Family::Plan,
        permission: Permission::Read,
        resource: Resource::Public,
        roles: Roles::Scoped,
        also: None,
    }
}

/// Returns the rule of an `admin-` route over `area`, admitting `roles`.
const fn admin(
    method: Method,
    route: &'static str,
    permission: Permission,
    area: &'static str,
    roles: Roles,
) -> Rule {
    Rule {
        surface: Surface::Rest,
        method,
        route,
        family: Family::Admin,
        permission,
        resource: Resource::Area(area),
        roles,
        also: None,
    }
}

/// Returns the rule of the operator API's read `route`, below [`OPERATOR`]:
/// `admin-operator.r` and the operator role (sections 11.5 and 12).
const fn operator(route: &'static str) -> Rule {
    Rule {
        surface: Surface::Operator,
        method: Method::GET,
        route,
        family: Family::Admin,
        permission: Permission::Read,
        resource: Resource::Area("operator"),
        roles: Roles::Operator,
        also: None,
    }
}

/// Every route of the REST API and the operator API with what it needs
/// (sections 11.1, 11.5 and 12).
pub static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    use Family::{Evaluation, Execution, Task};
    use Permission::{Create, Delete, Read, Search, Update};
    use Resource::{Every, Record};
    vec![
        // NOTE: no specification governs this: our own design; ITS-REST 1.1.0 System API gives OPTIONS `security: []`, and its manifest holds no data of any person.
        public(Method::OPTIONS, "/"),
        artefact(Method::POST, "/definition", Create),
        artefact(Method::GET, "/definition", Search),
        artefact(Method::GET, "/definition/{definition_id}", Read),
        artefact(Method::GET, "/definition/{definition_id}/approval", Read),
        artefact(Method::POST, "/definition/{definition_id}/approval", Update),
        artefact(
            Method::GET,
            "/definition/{definition_id}/approval/{row}",
            Read,
        ),
        artefact(
            Method::POST,
            "/definition/{definition_id}/retirement",
            Delete,
        ),
        artefact(
            Method::PUT,
            "/definition/{definition_id}/lifecycle_state",
            Update,
        ),
        artefact(Method::POST, "/deployment", Update),
        artefact(Method::GET, "/deployment/{deployment_id}", Read),
        artefact(Method::PUT, "/deployment/{deployment_id}", Update),
        artefact(Method::DELETE, "/deployment/{deployment_id}", Delete),
        artefact(Method::GET, "/deployment/{deployment_id}/history", Read),
        rule(
            Method::POST,
            "/work_plan_execution",
            Execution,
            Create,
            Record,
        ),
        rule(
            Method::GET,
            "/work_plan_execution/{uid}",
            Execution,
            Read,
            Record,
        ),
        rule(
            Method::POST,
            "/work_plan_execution/{uid}/status",
            Execution,
            Update,
            Record,
        ),
        rule(
            Method::GET,
            "/work_plan_execution/{uid}/history",
            Execution,
            Read,
            Record,
        ),
        rule(
            Method::GET,
            "/work_plan_execution/{uid}/history/{sequence}",
            Execution,
            Read,
            Record,
        ),
        rule(Method::GET, "/task_execution/{uid}", Task, Read, Record),
        rule(
            Method::POST,
            "/task_execution/{uid}/transition",
            Task,
            Update,
            Record,
        ),
        rule(
            Method::PUT,
            "/work_plan_execution/{uid}",
            Execution,
            Update,
            Record,
        ),
        rule(
            Method::POST,
            "/work_plan_execution/{uid}/notification",
            Execution,
            Update,
            Record,
        ),
        rule(
            Method::GET,
            "/work_plan_execution",
            Execution,
            Search,
            Every,
        ),
        rule(
            Method::GET,
            "/task_plan_execution/{uid}",
            Execution,
            Read,
            Record,
        ),
        rule(
            Method::GET,
            "/group_execution/{uid}",
            Execution,
            Read,
            Record,
        ),
        rule(
            Method::POST,
            "/group_execution/{uid}/discretionary_item",
            Execution,
            Update,
            Record,
        ),
        rule(
            Method::POST,
            "/group_execution/{uid}/branch_choice",
            Execution,
            Update,
            Record,
        ),
        rule(Method::GET, "/proposal/{uid}", Execution, Read, Record),
        rule(
            Method::POST,
            "/proposal/{uid}/decision",
            Execution,
            Update,
            Record,
        ),
        rule(Method::POST, "/change_set", Execution, Update, Record),
        rule(Method::GET, "/change_set/{uid}", Execution, Read, Record),
        rule(
            Method::POST,
            "/task_execution/{uid}/allocation",
            Task,
            Update,
            Record,
        ),
        rule(Method::POST, "/task_execution", Task, Create, Record),
        rule(Method::PATCH, "/task_execution/{uid}", Task, Update, Record),
        rule(Method::GET, "/hold/{uid}", Task, Read, Record),
        rule(
            Method::POST,
            "/hold/{uid}/acknowledgement",
            Task,
            Update,
            Record,
        ),
        rule(Method::GET, "/worklist", Task, Search, Every),
        rule(Method::POST, "/worklist", Task, Search, Every),
        rule(Method::POST, "/callback_notification", Task, Update, Every),
        rule(
            Method::GET,
            "/decision_record/{uid}",
            Evaluation,
            Read,
            Record,
        ),
        rule(Method::POST, "/evaluation", Evaluation, Create, Record),
        rule(Method::GET, "/evaluation/{uid}", Evaluation, Read, Record),
        rule(
            Method::POST,
            "/decision_record/{uid}/feedback",
            Evaluation,
            Create,
            Record,
        ),
        rule(Method::GET, "/deployment", Evaluation, Search, Every),
        rule(Method::GET, "/unattended_act", Evaluation, Read, Record),
        rule(
            Method::GET,
            "/unattended_act/{uid}",
            Evaluation,
            Read,
            Record,
        ),
        rule(
            Method::POST,
            "/unattended_act/{uid}/contest",
            Evaluation,
            Update,
            Record,
        ),
        rule(
            Method::POST,
            "/unattended_act/{uid}/contest/{cid}/review",
            Evaluation,
            Update,
            Record,
        ),
        admin(
            Method::GET,
            "/setting",
            Search,
            "setting",
            Roles::SettingsStaff,
        ),
        admin(
            Method::GET,
            "/setting/{group}",
            Read,
            "setting",
            Roles::SettingsStaff,
        ),
        admin(
            Method::POST,
            "/change_request",
            Create,
            "change_request",
            Roles::SettingsStaff,
        ),
        admin(
            Method::GET,
            "/change_request",
            Search,
            "change_request",
            Roles::SettingsStaff,
        ),
        admin(
            Method::GET,
            "/change_request/{id}",
            Read,
            "change_request",
            Roles::SettingsStaff,
        ),
        admin(
            Method::POST,
            "/change_request/{id}/decision",
            Update,
            "change_request",
            Roles::SettingsStaff,
        ),
        admin(
            Method::DELETE,
            "/change_request/{id}",
            Delete,
            "change_request",
            Roles::SettingsStaff,
        ),
        admin(
            Method::GET,
            "/halt",
            Search,
            "halt",
            Roles::ClinicalApproverOrAdministrator,
        ),
        admin(
            Method::POST,
            "/halt",
            Create,
            "halt",
            Roles::ClinicalApproverOrAdministrator,
        ),
        admin(
            Method::GET,
            "/halt/{id}",
            Read,
            "halt",
            Roles::ClinicalApproverOrAdministrator,
        ),
        admin(
            Method::DELETE,
            "/halt/{id}",
            Delete,
            "halt",
            Roles::ClinicalApproverOrAdministrator,
        ),
        admin(
            Method::POST,
            "/held_commit/{commit_id}/decision",
            Update,
            "halt",
            Roles::ClinicalApproverOrAdministrator,
        ),
        admin(
            Method::POST,
            "/subscription",
            Create,
            "subscription",
            Roles::Scoped,
        ),
        admin(
            Method::GET,
            "/subscription/{uid}",
            Read,
            "subscription",
            Roles::Scoped,
        ),
        admin(
            Method::DELETE,
            "/subscription/{uid}",
            Delete,
            "subscription",
            Roles::Scoped,
        ),
        operator("/work_plan_execution"),
        operator("/work_plan_execution/{uid}"),
        operator("/work_plan_execution/{uid}/history"),
        operator("/deployment"),
        operator("/queue"),
        operator("/commit_point"),
        operator("/acceptance_rate"),
        operator("/operator_action"),
    ]
});

/// What a request under `{base}` is to the guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Outside the REST API and the operator API: the health routes and CDS
    /// Hooks, which the bearer guard does not hold.
    Outside,
    /// The route of `rule`.
    Rule(&'static Rule),
    /// Under the base of either API and named by no rule, which fails
    /// closed.
    Unknown,
}

/// The API `relative`, a path below `{base}`, is under, and its path below
/// that API's base; `None` outside both.
#[must_use]
pub fn below_api(relative: &str) -> Option<(Surface, &str)> {
    [Surface::Rest, Surface::Operator]
        .into_iter()
        .find_map(|surface| {
            let rest = relative.strip_prefix(surface.base())?;
            (rest.is_empty() || rest.starts_with('/')).then_some((surface, rest))
        })
}

/// Returns what `method` on `template`, a matched route template below
/// `{base}`, or on `relative` when no route matched, is.
#[must_use]
pub fn place(method: &Method, template: Option<&str>, relative: &str) -> Place {
    if below_api(relative).is_none() {
        return Place::Outside;
    }
    let Some((surface, route)) = template.and_then(below_api) else {
        return Place::Unknown;
    };
    // The base itself is the route `/`, as the route table names it.
    let route = if route.is_empty() { "/" } else { route };
    let method = if method == Method::HEAD {
        &Method::GET
    } else {
        method
    };
    RULES
        .iter()
        .find(|rule| rule.surface == surface && rule.route == route && rule.method == method)
        .map_or(Place::Unknown, Place::Rule)
}

#[cfg(test)]
mod tests {
    use super::{API, FAMILIES, Family, OPERATOR, Place, RULES, Resource, Roles, Surface, place};
    use http::Method;

    #[test]
    fn every_family_is_registered() {
        for family in Family::ALL {
            assert_eq!(family.name(), family.extension().name());
        }
        assert_eq!(
            vec!["openehr-proc-permission-v1", "openehr-cds-permission-v1"],
            FAMILIES.capabilities()
        );
    }

    #[test]
    fn a_route_takes_its_rule_by_its_template_and_method() {
        let route = format!("{API}/task_execution/{{uid}}/transition");
        let Place::Rule(rule) = place(&Method::POST, Some(&route), &route) else {
            panic!("a task route has its rule");
        };
        assert_eq!(Family::Task, rule.family);
        assert_eq!("user/task-*.u", rule.example_scope());
        let read = format!("{API}/work_plan_execution");
        let Place::Rule(rule) = place(&Method::HEAD, Some(&read), &read) else {
            panic!("a HEAD reads as a GET");
        };
        assert_eq!(Resource::Every, rule.resource);
        let definition = format!("{API}/definition/{{definition_id}}");
        let Place::Rule(rule) = place(&Method::GET, Some(&definition), &definition) else {
            panic!("a definition read has its rule");
        };
        assert_eq!(
            vec!["user/plan-*.r", "user/module-*.r"],
            rule.example_scopes()
        );
    }

    #[test]
    fn an_unnamed_route_under_the_api_fails_closed() {
        let unknown = format!("{API}/unlisted");
        assert_eq!(Place::Unknown, place(&Method::GET, None, &unknown));
        assert_eq!(
            Place::Unknown,
            place(&Method::DELETE, Some(&unknown), &unknown)
        );
        let task = format!("{API}/task_execution/{{uid}}");
        assert_eq!(Place::Unknown, place(&Method::DELETE, Some(&task), &task));
    }

    #[test]
    fn the_health_routes_and_cds_hooks_lie_outside() {
        assert_eq!(
            Place::Outside,
            place(&Method::GET, Some("/health/ready"), "/health/ready")
        );
        assert_eq!(
            Place::Outside,
            place(&Method::POST, None, "/cds-services/sepsis")
        );
        assert_eq!(
            Place::Outside,
            place(&Method::GET, None, &format!("{API}0/task_execution"))
        );
    }

    #[test]
    fn an_operator_route_needs_admin_operator_read_and_the_operator_role() {
        let route = format!("{OPERATOR}/work_plan_execution/{{uid}}");
        let Place::Rule(rule) = place(&Method::GET, Some(&route), &route) else {
            panic!("an operator route has its rule");
        };
        assert_eq!(Roles::Operator, rule.roles);
        assert_eq!("user/admin-operator.r", rule.example_scope());
        let rest = format!("{API}/work_plan_execution/{{uid}}");
        let Place::Rule(rest) = place(&Method::GET, Some(&rest), &rest) else {
            panic!("the REST route keeps its own rule");
        };
        assert_eq!(Family::Execution, rest.family);
        for rule in RULES
            .iter()
            .filter(|rule| rule.surface == Surface::Operator)
        {
            assert_eq!(
                (Method::GET, Roles::Operator),
                (rule.method.clone(), rule.roles)
            );
            assert_eq!(Resource::Area("operator"), rule.resource, "{}", rule.route);
        }
        let unknown = format!("{OPERATOR}/unlisted");
        assert_eq!(
            Place::Unknown,
            place(&Method::GET, Some(&unknown), &unknown)
        );
        assert_eq!(
            Place::Unknown,
            place(&Method::DELETE, Some(&route), &route),
            "an operator route only reads"
        );
    }

    #[test]
    fn options_on_the_base_takes_no_token_and_nothing_else_is_public() {
        let Place::Rule(rule) = place(&Method::OPTIONS, Some(API), API) else {
            panic!("OPTIONS on the base has its rule");
        };
        assert_eq!(Resource::Public, rule.resource);
        assert_eq!(Vec::<String>::new(), rule.example_scopes());
        let public: Vec<_> = RULES
            .iter()
            .filter(|rule| rule.resource == Resource::Public)
            .map(|rule| (rule.method.clone(), rule.route))
            .collect();
        assert_eq!(vec![(Method::OPTIONS, "/")], public);
        let definition = format!("{API}/definition");
        assert_eq!(
            Place::Unknown,
            place(&Method::OPTIONS, Some(&definition), &definition)
        );
    }

    #[test]
    fn every_rule_is_unique() {
        let unique: std::collections::BTreeSet<_> = RULES
            .iter()
            .map(|rule| (rule.surface.base(), rule.route, rule.method.as_str()))
            .collect();
        assert_eq!(unique.len(), RULES.len());
    }
}
