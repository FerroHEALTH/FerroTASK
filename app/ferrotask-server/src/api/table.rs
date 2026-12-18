// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The route table: every REST API route with its operation name and
//! handler, in the order `routes` adds them.

use super::{
    Routes, approvals, change_sets, definitions, execution_ops, executions, group_ops, halts,
    listing, modules, pending, proposal_ops, records, settings, task_ops, tasks, worklist,
};
use http::Method;

impl Routes {
    /// The definition tree: one address per work plan definition or
    /// decision module, its kind read from its content, with its approval
    /// records (approvals, retirements, A2b grants and their withdrawals)
    /// and its lifecycle move, and the test report of a decision module.
    pub(super) fn definitions(self) -> Self {
        self.route(
            &Method::POST,
            "/definition",
            "load_definition",
            definitions::load,
        )
        .route(
            &Method::GET,
            "/definition",
            "list_definitions",
            definitions::listing::list,
        )
        .route(
            &Method::GET,
            "/definition/{definition_id}",
            "get_definition",
            definitions::get,
        )
        .route(
            &Method::GET,
            "/definition/{definition_id}/approval",
            "list_approvals",
            approvals::list,
        )
        .route(
            &Method::POST,
            "/definition/{definition_id}/approval",
            "approve",
            approvals::approve,
        )
        .route(
            &Method::GET,
            "/definition/{definition_id}/approval/{row}",
            "get_approval",
            approvals::get,
        )
        .route(
            &Method::POST,
            "/definition/{definition_id}/retirement",
            "retire",
            approvals::retire,
        )
        .route(
            &Method::PUT,
            "/definition/{definition_id}/lifecycle_state",
            "set_lifecycle_state",
            definitions::set_lifecycle,
        )
        .route(
            &Method::GET,
            "/definition/{definition_id}/test_report",
            "get_test_report",
            modules::test_loaded,
        )
        .route(
            &Method::POST,
            "/test_report",
            "run_tests",
            modules::test_posted,
        )
    }

    /// The routes of the runtime settings and the halts (sections 25.1,
    /// 25.10 and 25.11).
    pub(super) fn governance(self) -> Self {
        self.subscriptions()
            .route(&Method::GET, "/setting", "list_settings", settings::list)
            .route(
                &Method::GET,
                "/setting/{group}",
                "get_setting",
                settings::get,
            )
            .route(
                &Method::POST,
                "/change_request",
                "propose_change",
                settings::propose,
            )
            .route(
                &Method::GET,
                "/change_request",
                "list_change_requests",
                settings::requests,
            )
            .route(
                &Method::GET,
                "/change_request/{id}",
                "get_change_request",
                settings::request,
            )
            .route(
                &Method::POST,
                "/change_request/{id}/decision",
                "decide_change_request",
                settings::decide,
            )
            .route(
                &Method::DELETE,
                "/change_request/{id}",
                "withdraw_change_request",
                settings::withdraw,
            )
            .route(&Method::GET, "/halt", "list_halts", halts::list)
            .route(&Method::POST, "/halt", "halt", halts::halt)
            .route(&Method::GET, "/halt/{id}", "get_halt", halts::get)
            .route(
                &Method::DELETE,
                "/halt/{id}",
                "release_halt",
                halts::release,
            )
            .route(
                &Method::POST,
                "/held_commit/{commit_id}/decision",
                "decide_held_commit",
                halts::decide,
            )
            .route(
                &Method::POST,
                "/pending_commit/{commit_id}/retry",
                "retry_pending_commit",
                pending::retry,
            )
    }
}

impl Routes {
    /// The routes of the execution, task and decision records.
    pub(super) fn records(self) -> Self {
        self.route(
            &Method::POST,
            "/work_plan_execution",
            "create_execution",
            executions::create,
        )
        .route(
            &Method::GET,
            "/work_plan_execution",
            "list_executions",
            listing::executions,
        )
        .route(
            &Method::GET,
            "/work_plan_execution/{uid}",
            "get_execution",
            executions::get,
        )
        .route(
            &Method::PUT,
            "/work_plan_execution/{uid}",
            "update_execution",
            execution_ops::update,
        )
        .route(
            &Method::POST,
            "/work_plan_execution/{uid}/status",
            "change_status",
            executions::status,
        )
        .route(
            &Method::POST,
            "/work_plan_execution/{uid}/notification",
            "notify",
            execution_ops::notify,
        )
        .route(
            &Method::GET,
            "/work_plan_execution/{uid}/history",
            "read_history",
            executions::recorded::history,
        )
        .route(
            &Method::GET,
            "/work_plan_execution/{uid}/history/{sequence}",
            "read_history_event",
            executions::recorded::event,
        )
        .route(
            &Method::GET,
            "/decision_record/{uid}",
            "get_decision_record",
            records::get,
        )
        .route(
            &Method::GET,
            "/task_plan_execution/{uid}",
            "get_plan_execution",
            listing::get_plan,
        )
        .route(
            &Method::POST,
            "/change_set",
            "apply_change_set",
            change_sets::post,
        )
        .route(
            &Method::GET,
            "/change_set/{uid}",
            "get_change_set",
            change_sets::get,
        )
        .tasks()
        .groups()
    }

    /// The routes of the task executions and the worklist.
    fn tasks(self) -> Self {
        self.route(&Method::POST, "/task_execution", "retry", task_ops::retry)
            .route(
                &Method::GET,
                "/task_execution/{uid}",
                "get_task",
                tasks::get,
            )
            .route(
                &Method::PATCH,
                "/task_execution/{uid}",
                "update_task",
                task_ops::patch,
            )
            .route(
                &Method::POST,
                "/task_execution/{uid}/transition",
                "transition",
                tasks::transition,
            )
            .route(
                &Method::POST,
                "/task_execution/{uid}/allocation",
                "allocate",
                task_ops::allocate,
            )
            .route(&Method::GET, "/worklist", "query_worklist", worklist::get)
            .route(
                &Method::POST,
                "/worklist",
                "query_worklist_by_filter",
                worklist::post,
            )
    }

    /// The routes of the groups, the proposals and the holds.
    fn groups(self) -> Self {
        self.route(
            &Method::GET,
            "/group_execution/{uid}",
            "get_group",
            group_ops::get_group,
        )
        .route(
            &Method::POST,
            "/group_execution/{uid}/discretionary_item",
            "add_discretionary_item",
            group_ops::add_discretionary_item,
        )
        .route(
            &Method::POST,
            "/group_execution/{uid}/branch_choice",
            "choose_branch",
            proposal_ops::choose_branch,
        )
        .route(
            &Method::GET,
            "/proposal/{uid}",
            "get_proposal",
            proposal_ops::get_proposal,
        )
        .route(
            &Method::POST,
            "/proposal/{uid}/decision",
            "decide_proposal",
            proposal_ops::decide,
        )
        .route(&Method::GET, "/hold/{uid}", "get_hold", group_ops::get_hold)
        .route(
            &Method::POST,
            "/hold/{uid}/acknowledgement",
            "acknowledge_hold",
            group_ops::acknowledge_hold,
        )
    }
}
