// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The server's integration suite: the configuration's refusals, the
//! anchor key and certificates, the
//! `ferrotask` binary served, probed and stopped, the runtime settings'
//! schema and rights, the `OpenAPI` documents against the routes served, the
//! terminology adapter against a stubbed
//! terminology server, the post-quantum key exchange, the FerroPULSE
//! installation report against its vendored schema, and, behind
//! `FERROTASK_E2E=1`, `migrate`, `serve` and the settings against
//! PostgreSQL 19, or 18 under `FERROTASK_E2E_POSTGRES=18`, and the
//! ITS-REST cases against the reference CDR, or EHRbase under
//! `FERROTASK_E2E_CDR=ehrbase`.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod access;
#[cfg(test)]
mod access_record;
#[cfg(test)]
mod anchor_keys;
#[cfg(test)]
mod api_e2e;
#[cfg(test)]
mod api_journeys_e2e;
#[cfg(test)]
mod approvals_e2e;
#[cfg(test)]
mod artefact;
#[cfg(test)]
mod artefact_trust;
#[cfg(test)]
mod callback_e2e;
#[cfg(test)]
mod cdr;
#[cfg(test)]
mod cds_binding_e2e;
#[cfg(test)]
mod cds_trust;
#[cfg(test)]
mod change_e2e;
#[cfg(test)]
mod commit_e2e;
#[cfg(test)]
mod commit_erasure_e2e;
#[cfg(test)]
mod commit_lease_e2e;
#[cfg(test)]
mod compartment_e2e;
#[cfg(test)]
mod config;
#[cfg(test)]
mod contest_e2e;
#[cfg(test)]
mod declaration;
#[cfg(test)]
mod definition_list_grant_e2e;
#[cfg(test)]
mod deploy_e2e;
#[cfg(test)]
mod deployment_scope_e2e;
#[cfg(test)]
mod dispatch_lane_e2e;
#[cfg(test)]
mod documented_scopes;
#[cfg(test)]
mod e2e;
#[cfg(test)]
mod ehrbase_e2e;
#[cfg(test)]
mod erasure_cdr_e2e;
#[cfg(test)]
mod erasure_e2e;
#[cfg(test)]
mod evaluation;
#[cfg(test)]
mod evaluation_e2e;
#[cfg(test)]
mod executing;
#[cfg(test)]
mod external_request_e2e;
#[cfg(test)]
mod feedback_e2e;
#[cfg(test)]
mod halt_e2e;
#[cfg(test)]
mod hold_expiry_e2e;
#[cfg(test)]
mod hook_trigger;
#[cfg(test)]
mod hooks_e2e;
#[cfg(test)]
mod hooks_module;
#[cfg(test)]
mod https_stub;
#[cfg(test)]
mod idle_e2e;
#[cfg(test)]
mod journal_lost_e2e;
#[cfg(test)]
mod journal_wake_e2e;
#[cfg(test)]
mod lane_wake_e2e;
#[cfg(test)]
mod limits;
#[cfg(test)]
mod module_dry_run_e2e;
#[cfg(test)]
mod module_lifecycle_e2e;
#[cfg(test)]
mod module_load_e2e;
#[cfg(test)]
mod module_test_report_e2e;
#[cfg(test)]
mod onward;
#[cfg(test)]
mod openapi;
#[cfg(test)]
mod operator;
#[cfg(test)]
mod outage_e2e;
#[cfg(test)]
mod person_committer_e2e;
#[cfg(test)]
mod plan_e2e;
#[cfg(test)]
mod plan_grant_e2e;
#[cfg(test)]
mod poll_identity_e2e;
#[cfg(test)]
mod poll_scope;
#[cfg(test)]
mod post_quantum;
#[cfg(test)]
mod pre_bump_signatures;
#[cfg(test)]
mod problems;
#[cfg(test)]
mod publication;
#[cfg(test)]
mod reconcile;
#[cfg(test)]
mod reconcile_e2e;
#[cfg(test)]
mod recovery_e2e;
#[cfg(test)]
mod reevaluate_e2e;
#[cfg(test)]
mod reference_cdr_auth_e2e;
#[cfg(test)]
mod reference_cdr_e2e;
#[cfg(test)]
mod replay_e2e;
#[cfg(test)]
mod restore_drill_e2e;
#[cfg(test)]
mod restore_replay_e2e;
#[cfg(test)]
mod restored;
#[cfg(test)]
mod run;
#[cfg(test)]
mod scheduler_drain_e2e;
#[cfg(test)]
mod scheduler_e2e;
#[cfg(test)]
mod service_scope_e2e;
#[cfg(test)]
mod settings;
#[cfg(test)]
mod settings_e2e;
#[cfg(test)]
mod smart;
#[cfg(test)]
mod standby_e2e;
#[cfg(test)]
mod subject_keys;
#[cfg(test)]
mod subscription_e2e;
#[cfg(test)]
mod support;
#[cfg(test)]
mod system;
#[cfg(test)]
mod task_e2e;
#[cfg(test)]
mod terminology;
#[cfg(test)]
mod tp_cases;
#[cfg(test)]
mod transition_route_e2e;
#[cfg(test)]
mod transition_timed;
#[cfg(test)]
mod unconfirmed_e2e;
#[cfg(test)]
mod usage_report;
#[cfg(test)]
mod user_mapping_e2e;
#[cfg(test)]
mod watch_e2e;
#[cfg(test)]
mod withdraw_e2e;
#[cfg(test)]
mod worklist_cdr;
#[cfg(test)]
mod worklist_e2e;
#[cfg(test)]
mod worklist_reads_e2e;
