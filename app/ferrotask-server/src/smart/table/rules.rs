// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every route of the REST API and the operator API, with the rule each
//! meets (`docs/architecture.md` sections 11.1, 11.5 and 12).

use super::{Family, Resource, Roles, Rule, Surface};
use ferrohealth_smart::openehr::smart_scopes::Permission;
use http::Method;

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

/// Returns the rule of the operator API's read `route`, below [`OPERATOR`](crate::api::operator::BASE):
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

/// Returns the rule of every route, in the order the guard reads them.
#[expect(
    clippy::too_many_lines,
    reason = "the route table is one literal list, an entry per route"
)]
pub(super) fn every() -> Vec<Rule> {
    use Family::{Evaluation, Execution, Module, Task};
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
        rule(
            Method::GET,
            "/definition/{definition_id}/test_report",
            Module,
            Read,
            Record,
        ),
        rule(Method::POST, "/test_report", Module, Create, Record),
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
            "/pending_commit/{commit_id}/retry",
            Update,
            "operator",
            Roles::Operator,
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
        operator("/execution_count"),
        operator("/daily_count"),
        operator("/deployment"),
        operator("/queue"),
        operator("/commit_point"),
        operator("/acceptance_rate"),
        operator("/operator_action"),
    ]
}
