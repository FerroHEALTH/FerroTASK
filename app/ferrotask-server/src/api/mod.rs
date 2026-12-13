// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The REST API, the openEHR ITS-REST binding of the PROC 2.0.0 and CDS
//! 3.0.0 drafts under `/ferrotask/rest/openehr/v1` (`docs/architecture.md`
//! section 11.1; each draft's chapter "REST binding (ITS)").
//!
//! Every path segment names a draft class, attribute or collection: a
//! definition at `/definition/proc/{definition_id}`, a work plan execution
//! at `/work_plan_execution/{uid}` and, for one patient, also under
//! `/ehr/{ehr_id}/`, a task at `/task_execution/{uid}`. A lifecycle move is
//! a `POST` of its event to the record ([`binding`]), and every refusal
//! answers RFC 9457 problem details ([`error`]). A decision record is
//! explained by reference at `/decision_record/{uid}` ([`explanations`]). [`routes`] builds the router
//! and the list of its operations from one table, and `openapi.json` beside
//! the crate describes them; a test holds the two equal.
//!
//! Every request is made for a [`Principal`] the [`Admit`] port gives:
//! the person, their identity as an event's actor and the CDR port acting
//! for them, through which every read of a patient's record is checked
//! (section 9.5). A record sealed under the key of an EHR the caller does
//! not read answers `404`, as an unknown one does.

pub mod acts;
pub mod approvals;
pub mod binding;
pub mod change_sets;
pub mod definitions;
pub mod deployments;
pub mod error;
pub mod evaluations;
pub mod execution_ops;
pub mod executions;
pub mod explanations;
pub mod grant;
pub mod grants;
pub mod group_ops;
pub mod halts;
pub mod listing;
pub mod onward;
pub mod proposal_ops;
pub mod settings;
pub mod task_ops;
pub mod tasks;
pub mod user_mappings;
pub mod worklist;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRequestParts, State};
use axum::handler::Handler;
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, post, put};
use ferrotask_cdr::adapter::ItsRestCdr;

use crate::audit::cdr::Recorded;
use ferrotask_engine::arm::events::NotifyRefusal;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::control::ControlError;
use ferrotask_engine::execution::{EndError, ReplaceError};
use ferrotask_engine::perform::TransitionRefusal;
use ferrotask_engine::phase::UpdateError;
use ferrotask_store::execution::ExecutionError;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::{Kek, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use http::Method;
use http::request::Parts;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use uuid::Uuid;

use crate::api::error::{ApiError, proc};
use crate::api::grant::Grant;
use crate::commit::HeldPoints;
use crate::halt::HaltService;
use crate::journal::Lane;
use crate::priority::Priorities;
use crate::scheduler::Service;
use crate::settings::rights::Person;
use crate::settings::service::SettingsService;
use crate::settings::snapshot::SettingsCache;

/// The path every route of the REST API is mounted under, below `{base}`,
/// as FerroEHR serves ITS-REST under `/ferroehr/rest/openehr/v1`.
pub const BASE: &str = "/ferrotask/rest/openehr/v1";

/// The data category an API operation's events follow.
pub const DATA_CATEGORY: &str = "default";

/// The caller of one request: the person, their identity as the `actor`
/// of the events the operation records, and the CDR port acting for them.
///
/// Its `Debug` rendering names no subject.
#[derive(Clone)]
pub struct Principal {
    /// The person, by token subject and roles.
    pub person: Person,
    /// The person as the events of their acts name them.
    pub actor: PartyProxy,
    /// The `PERFORMER_SPEC` roles the person holds (section 7.7).
    pub roles: Vec<DvCodedText>,
    /// The CDR port acting for the person (section 9.5), each call that
    /// reaches patient data recorded in the person's name (section 11.5).
    pub cdr: Recorded<ItsRestCdr>,
    /// What the person's token grants under the route's rule (section
    /// 11.5).
    pub grant: Grant,
}

impl Principal {
    /// Whether the caller's grant covers the route on `resource`, a record
    /// of the EHR `ehr`, or of none ([`Grant::authorise`]).
    ///
    /// # Errors
    ///
    /// As [`Grant::authorise`].
    pub fn authorise(&self, resource: &str, ehr: Option<&str>) -> Result<(), ApiError> {
        self.grant.authorise(resource, ehr)
    }

    /// Whether the caller's grant covers `permission` in `family` on
    /// `resource`, a record of the EHR `ehr`, or of none.
    ///
    /// # Errors
    ///
    /// As [`grant::Grant::covers`].
    pub fn covers(
        &self,
        family: crate::smart::table::Family,
        permission: ferrohealth_smart::openehr::smart_scopes::Permission,
        resource: &str,
        ehr: Option<&str>,
    ) -> Result<(), ApiError> {
        self.grant.covers(family, permission, resource, ehr)
    }
}

impl std::fmt::Debug for Principal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Principal")
            .field("person", &self.person)
            .finish_non_exhaustive()
    }
}

/// The future an [`Admit`] answers.
pub type Admission<'a> = Pin<Box<dyn Future<Output = Result<Principal, Response>> + Send + 'a>>;

/// The port that admits a request's caller: the SMART resource server,
/// which has checked the token and the route's scope before a handler
/// runs (section 11.5).
pub trait Admit: Send + Sync + 'static {
    /// Returns the caller of the request whose head is `parts`, or the
    /// refusal that answers it.
    fn principal<'a>(&'a self, parts: &'a mut Parts) -> Admission<'a>;
}

/// What every route reads: the store, the settings, the journal lane, the
/// service identity, the keys that open sealed records and the port that
/// admits each caller.
#[derive(Clone)]
pub struct Api {
    admit: Arc<dyn Admit>,
    store: Store,
    cache: Arc<SettingsCache>,
    lane: Arc<Lane>,
    service: Service,
    kek: Arc<Kek>,
    lookup: Arc<LookupKeys>,
    operations: Option<Arc<Operations>>,
    priorities: Option<Priorities>,
    module_trust: Arc<ferrotask_cds::trust::Keyring>,
    catalog: Arc<crate::hooks::catalog::StoreCatalog>,
    terminologies: Arc<crate::hooks::terminology::Terminologies>,
}

/// The held commit points a replica decides, through the CDR port acting
/// for the service identity.
pub type Points = HeldPoints<Recorded<ItsRestCdr>>;

/// The services the settings and halt routes take their steps through.
#[derive(Debug)]
pub struct Operations {
    /// The settings service.
    pub settings: SettingsService,
    /// The halt service.
    pub halts: HaltService,
    /// The decisions on held commit points.
    pub held: Points,
    /// The contests of unattended acts.
    pub contests: crate::contest::Contests,
    /// The user mappings.
    pub mappings: crate::user_mapping::UserMappings,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api").finish_non_exhaustive()
    }
}

/// The keys an [`Api`] opens and seals a patient's records with.
#[derive(Debug, Clone)]
pub struct Keys {
    /// The key-encryption key every subject key is wrapped under.
    pub kek: Arc<Kek>,
    /// The lookup keys that find an EHR's subject key.
    pub lookup: Arc<LookupKeys>,
}

impl Api {
    /// The API over `store` and `cache`, journalling through `lane`, acting
    /// on its own account as `service`, opening sealed records under
    /// `keys` and admitting each caller through `admit`.
    #[must_use]
    pub fn new(
        admit: Arc<dyn Admit>,
        store: Store,
        cache: Arc<SettingsCache>,
        lane: Arc<Lane>,
        service: Service,
        keys: Keys,
    ) -> Self {
        let catalog = Arc::new(crate::hooks::catalog::StoreCatalog::new(
            store.clone(),
            ferrotask_cds::trust::Keyring::default(),
        ));
        Self {
            admit,
            store,
            cache,
            lane,
            service,
            kek: keys.kek,
            lookup: keys.lookup,
            catalog,
            operations: None,
            priorities: None,
            module_trust: Arc::default(),
            terminologies: Arc::default(),
        }
    }

    /// The API, loading a `published` decision module only when its
    /// signature verifies under a key of `keyring` for its signer's
    /// namespace (CDS 3.0.0 draft master12, "Digests and signatures").
    #[must_use]
    pub fn with_module_trust(mut self, keyring: ferrotask_cds::trust::Keyring) -> Self {
        self.catalog = Arc::new(crate::hooks::catalog::StoreCatalog::new(
            self.store.clone(),
            keyring.clone(),
        ));
        self.module_trust = Arc::new(keyring);
        self
    }

    /// The API, reverting through `priorities` every A2b priority whose
    /// authorisation a withdrawal or a retirement ends (section 10.1).
    #[must_use]
    pub fn with_priorities(mut self, priorities: Priorities) -> Self {
        self.priorities = Some(priorities);
        self
    }

    /// Sweeps the A2b priorities once a change that may end an
    /// authorisation committed.
    async fn after_change(&self) {
        if let Some(priorities) = &self.priorities {
            priorities.after_change().await;
        }
    }

    /// The settings this request reads, once.
    fn settings(&self) -> Result<Arc<crate::settings::snapshot::Snapshot>, ApiError> {
        self.cache.current().map_err(|_unserved| {
            ApiError::new(proc::UNAVAILABLE, "the runtime settings cannot be served")
        })
    }

    /// The API, taking the settings and halt routes' steps through
    /// `operations`; without them those routes answer `503`.
    #[must_use]
    pub fn with_operations(mut self, operations: Operations) -> Self {
        self.operations = Some(Arc::new(operations));
        self
    }

    /// The services of the settings and halt routes.
    fn operations(&self) -> Result<&Operations, ApiError> {
        self.operations.as_deref().ok_or_else(|| {
            ApiError::new(
                proc::UNAVAILABLE,
                "this replica takes no settings or halt step: it has no access record lane",
            )
        })
    }

    /// The instant of an act, read from the database's clock, the one clock
    /// of section 25.4.
    async fn now(&self) -> Result<Iso8601DateTime, ApiError> {
        let micros: i64 =
            sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
                .fetch_one(self.store.pool())
                .await
                .map_err(|error| ApiError::store(&error))?;
        let at =
            jiff::Timestamp::from_microsecond(micros).map_err(|error| ApiError::store(&error))?;
        Ok(Iso8601DateTime {
            value: at.to_string(),
        })
    }

    /// The subject key `key_id` when `principal` reads the EHR it is the key
    /// of; `404` otherwise, as for an unknown record.
    async fn readable_key(
        &self,
        principal: &Principal,
        key_id: Uuid,
    ) -> Result<SubjectKey, ApiError> {
        let opened = subject::with_ehr(self.store.pool(), key_id, &self.kek)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let Some((key, ehr)) = opened else {
            return Err(not_found());
        };
        if principal
            .cdr
            .reads_ehr(&EhrId::new(ehr))
            .await
            .map_err(|error| ApiError::cdr(&error))?
        {
            Ok(key)
        } else {
            Err(not_found())
        }
    }

    /// Each key of `key_ids` whose EHR `principal` reads, by key id.
    async fn readable_keys(
        &self,
        principal: &Principal,
        key_ids: impl IntoIterator<Item = Uuid>,
    ) -> Result<BTreeMap<Uuid, SubjectKey>, ApiError> {
        let mut keys = BTreeMap::new();
        for key_id in key_ids {
            match self.readable_key(principal, key_id).await {
                Ok(key) => {
                    keys.insert(key_id, key);
                }
                Err(error) if error.status() == http::StatusCode::NOT_FOUND => {}
                Err(error) => return Err(error),
            }
        }
        Ok(keys)
    }
}

/// The refusal of a record that does not exist or may not be read.
fn not_found() -> ApiError {
    ApiError::new(proc::NOT_FOUND, "no such record is readable")
}

impl FromRequestParts<Api> for Principal {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, api: &Api) -> Result<Self, Self::Rejection> {
        api.admit.principal(parts).await
    }
}

/// One operation of the REST API: its method, its path under [`BASE`] and
/// its `operationId` in the `OpenAPI` document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Operation {
    /// The method.
    pub method: &'static str,
    /// The path under [`BASE`], in the `OpenAPI` template form.
    pub path: &'static str,
    /// The operation's id, the PROC 2.0.0 draft's operation name where it
    /// has one.
    pub id: &'static str,
}

/// The router of the REST API and the operations it serves, built from one
/// table.
#[derive(Debug)]
pub struct Routes {
    router: Router<Api>,
    operations: Vec<Operation>,
}

impl Routes {
    fn route<H, T>(
        mut self,
        method: &Method,
        path: &'static str,
        id: &'static str,
        handler: H,
    ) -> Self
    where
        H: Handler<T, Api>,
        T: 'static,
    {
        let (routed, name): (MethodRouter<Api>, &'static str) = match *method {
            Method::GET => (get(handler), "get"),
            Method::PUT => (put(handler), "put"),
            Method::DELETE => (delete(handler), "delete"),
            _ => (post(handler), "post"),
        };
        self.operations.push(Operation {
            method: name,
            path,
            id,
        });
        self.router = self.router.route(path, routed);
        self
    }

    /// The operations served, in path and method order.
    #[must_use]
    pub fn operations(&self) -> Vec<Operation> {
        let mut operations = self.operations.clone();
        operations.sort();
        operations
    }

    /// The router, with `api` as its state, to nest under [`BASE`].
    pub fn router(self, api: Api) -> Router {
        self.router.with_state(api)
    }
}

/// The routes of the REST API.
#[must_use]
pub fn routes() -> Routes {
    Routes {
        router: Router::new(),
        operations: Vec::new(),
    }
    .route(
        &Method::POST,
        "/definition/proc",
        "load_definition",
        definitions::load,
    )
    .route(
        &Method::POST,
        "/definition/validation",
        "validate_definition",
        definitions::validate,
    )
    .route(
        &Method::GET,
        "/definition/proc/{definition_id}",
        "get_definition",
        definitions::get,
    )
    .route(&Method::POST, "/deployment", "deploy", deployments::deploy)
    .artefacts_proc()
    .artefacts_cds()
    .modules()
    .governance()
    .route(
        &Method::GET,
        "/deployment/{deployment_id}",
        "get_deployment",
        deployments::get,
    )
    .route(
        &Method::PUT,
        "/deployment/{deployment_id}",
        "redeploy",
        deployments::redeploy,
    )
    .records()
    .evaluations()
}

/// The list, load report, approval and retirement routes of the artefacts
/// of kind `$kind` under `/definition/$segment`, whose identifier is the
/// path parameter `$id` and whose operations are named after `$noun`.
macro_rules! artefact_routes {
    ($name:ident, $kind:ty, $segment:literal, $id:literal, $noun:literal) => {
        impl Routes {
            fn $name(self) -> Self {
                self.route(
                    &Method::GET,
                    concat!("/definition/", $segment),
                    concat!("list_", $noun, "s"),
                    definitions::list::<$kind>,
                )
                .route(
                    &Method::GET,
                    concat!("/definition/", $segment, "/{", $id, "}/load_report"),
                    concat!("get_", $noun, "_load_report"),
                    definitions::report::<$kind>,
                )
                .route(
                    &Method::GET,
                    concat!("/definition/", $segment, "/{", $id, "}/approval"),
                    concat!("list_", $noun, "_approvals"),
                    approvals::list::<$kind>,
                )
                .route(
                    &Method::POST,
                    concat!("/definition/", $segment, "/{", $id, "}/approval"),
                    concat!("approve_", $noun),
                    approvals::approve::<$kind>,
                )
                .route(
                    &Method::GET,
                    concat!("/definition/", $segment, "/{", $id, "}/approval/{row}"),
                    concat!("get_", $noun, "_approval"),
                    approvals::get::<$kind>,
                )
                .route(
                    &Method::POST,
                    concat!("/definition/", $segment, "/{", $id, "}/retirement"),
                    concat!("retire_", $noun),
                    approvals::retire::<$kind>,
                )
            }
        }
    };
}

artefact_routes!(
    artefacts_proc,
    approvals::Proc,
    "proc",
    "definition_id",
    "definition"
);
artefact_routes!(artefacts_cds, approvals::Cds, "cds", "module_id", "module");

impl Routes {
    /// The evaluation service's routes and the unattended acts and their
    /// contests (CDS 3.0.0 draft master14).
    fn evaluations(self) -> Self {
        self.route(
            &Method::POST,
            "/ehr/{ehr_id}/evaluation",
            "evaluate",
            evaluations::evaluate,
        )
        .route(
            &Method::GET,
            "/ehr/{ehr_id}/evaluation/{uid}",
            "get_result",
            evaluations::get_result,
        )
        .route(
            &Method::GET,
            "/ehr/{ehr_id}/unattended_act",
            "list_unattended_acts",
            acts::list,
        )
        .route(
            &Method::GET,
            "/ehr/{ehr_id}/unattended_act/{uid}",
            "get_unattended_act",
            acts::get,
        )
        .route(
            &Method::POST,
            "/ehr/{ehr_id}/unattended_act/{uid}/contest",
            "contest",
            acts::contest,
        )
        .route(
            &Method::POST,
            "/ehr/{ehr_id}/unattended_act/{uid}/contest/{cid}/review",
            "review_contest",
            acts::review,
        )
    }
}

impl Routes {
    /// The routes only work plan definitions or decision modules have: the
    /// lifecycle move of a definition, and the load, read and A2b grants of
    /// a module.
    fn modules(self) -> Self {
        self.route(
            &Method::PUT,
            "/definition/proc/{definition_id}/lifecycle_state",
            "set_lifecycle_state",
            definitions::set_lifecycle,
        )
        .route(
            &Method::POST,
            "/definition/cds",
            "load_module",
            definitions::load_cds,
        )
        .route(
            &Method::GET,
            "/definition/cds/{module_id}",
            "get_module",
            definitions::get_module,
        )
        .route(
            &Method::GET,
            "/definition/cds/{module_id}/data_requirement",
            "data_requirements",
            evaluations::data_requirements,
        )
        .route(
            &Method::GET,
            "/definition/cds/{module_id}/automation_grant",
            "list_grants",
            grants::list,
        )
        .route(
            &Method::POST,
            "/definition/cds/{module_id}/automation_grant",
            "enable_grant",
            grants::enable,
        )
        .route(
            &Method::GET,
            "/definition/cds/{module_id}/automation_grant/{grant}",
            "get_grant",
            grants::get,
        )
        .route(
            &Method::DELETE,
            "/definition/cds/{module_id}/automation_grant/{grant}",
            "withdraw_grant",
            grants::withdraw,
        )
    }

    /// The routes of the runtime settings and the halts (sections 25.1,
    /// 25.10 and 25.11).
    fn governance(self) -> Self {
        self.route(&Method::GET, "/setting", "list_settings", settings::list)
            .route(
                &Method::GET,
                "/setting/{group}",
                "get_setting",
                settings::get,
            )
            .route(
                &Method::POST,
                "/setting/{group}/change_request",
                "propose_setting",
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
            .route(
                &Method::GET,
                "/user_mapping",
                "list_user_mappings",
                user_mappings::list,
            )
            .route(
                &Method::POST,
                "/user_mapping/change_request",
                "propose_user_mapping",
                user_mappings::propose,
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
                &Method::GET,
                "/held_commit",
                "list_held_commits",
                halts::held,
            )
            .route(
                &Method::POST,
                "/held_commit/{commit_id}/decision",
                "decide_held_commit",
                halts::decide,
            )
            .route(
                &Method::GET,
                "/safe_mode",
                "get_safe_mode",
                halts::safe_mode,
            )
            .route(&Method::DELETE, "/safe_mode", "lift_safe_mode", halts::lift)
    }
}

impl Routes {
    /// The routes of the execution, task and decision records.
    fn records(self) -> Self {
        self.route(
            &Method::POST,
            "/ehr/{ehr_id}/work_plan_execution",
            "create_execution",
            executions::create,
        )
        .route(
            &Method::POST,
            "/work_plan_execution",
            "create_group_execution",
            executions::create_group,
        )
        .route(
            &Method::GET,
            "/work_plan_execution/{uid}",
            "get_execution",
            executions::get,
        )
        .route(
            &Method::GET,
            "/ehr/{ehr_id}/work_plan_execution/{uid}",
            "get_ehr_execution",
            executions::get_in_ehr,
        )
        .route(
            &Method::POST,
            "/work_plan_execution/{uid}/status",
            "change_status",
            executions::status,
        )
        .route(
            &Method::GET,
            "/work_plan_execution/{uid}/history",
            "read_history",
            executions::history,
        )
        .route(
            &Method::GET,
            "/work_plan_execution/{uid}/history/{sequence}",
            "read_history_event",
            executions::event,
        )
        .route(
            &Method::GET,
            "/decision_record/{uid}",
            "get_decision_record",
            explanations::get,
        )
        .route(
            &Method::GET,
            "/task_execution/{uid}",
            "get_task",
            tasks::get,
        )
        .route(
            &Method::GET,
            "/ehr/{ehr_id}/task_execution/{uid}",
            "get_ehr_task",
            tasks::get_in_ehr,
        )
        .route(
            &Method::POST,
            "/task_execution/{uid}/transition",
            "transition",
            tasks::transition,
        )
        .record_operations()
    }

    /// The routes of the execution lists, the population, a task plan's
    /// and a history segment's reads.
    fn record_operations(self) -> Self {
        self.route(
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
        .route(
            &Method::GET,
            "/work_plan_execution",
            "list_executions",
            listing::executions,
        )
        .route(
            &Method::GET,
            "/ehr/{ehr_id}/work_plan_execution",
            "list_executions_in_ehr",
            listing::executions_in_ehr,
        )
        .route(
            &Method::POST,
            "/work_plan_execution/query",
            "list_executions_by_filter",
            listing::executions_by_filter,
        )
        .route(
            &Method::GET,
            "/population",
            "query_population",
            listing::get_population,
        )
        .route(
            &Method::POST,
            "/population",
            "query_population_by_filter",
            listing::post_population,
        )
        .route(
            &Method::GET,
            "/task_plan_execution/{uid}",
            "get_plan_execution",
            listing::get_plan,
        )
        .route(
            &Method::GET,
            "/history_segment/{uid}",
            "get_history_segment",
            listing::get_segment,
        )
        .record_moves()
    }

    /// The routes of the worklist, the groups, the holds and the execution
    /// and task operations.
    fn record_moves(self) -> Self {
        self.route(&Method::GET, "/worklist", "query_worklist", worklist::get)
            .route(
                &Method::POST,
                "/worklist",
                "query_worklist_by_filter",
                worklist::post,
            )
            .route(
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
            .route(
                &Method::PUT,
                "/work_plan_execution/{uid}",
                "update_execution",
                execution_ops::update,
            )
            .route(
                &Method::POST,
                "/work_plan_execution/{uid}/notification",
                "notify",
                execution_ops::notify,
            )
            .route(
                &Method::POST,
                "/task_execution/{uid}/allocation",
                "allocate",
                task_ops::allocate,
            )
            .route(&Method::POST, "/task_execution", "retry", task_ops::retry)
            .route(
                &Method::PUT,
                "/task_execution/{uid}/priority",
                "set_priority",
                task_ops::set_priority,
            )
            .route(
                &Method::DELETE,
                "/task_execution/{uid}/priority",
                "clear_priority_pin",
                task_ops::clear_pin,
            )
            .route(
                &Method::PUT,
                "/task_execution/{uid}/business_status",
                "set_business_status",
                task_ops::set_business_status,
            )
    }
}

/// Every operation `serve` mounts under [`BASE`]: the routes of
/// [`routes`] and the `callback` endpoint of [`crate::callback`], in path
/// and method order.
#[must_use]
pub fn operations() -> Vec<Operation> {
    let mut operations = routes().operations();
    if let Some(path) = crate::callback::ROUTE.strip_prefix(BASE) {
        operations.push(Operation {
            method: "post",
            path,
            id: "callback",
        });
    }
    operations.sort();
    operations
}

/// Reads a path's `uid` as the UUID every record this store keeps is named
/// by.
fn uid(text: &str) -> Result<Uuid, ApiError> {
    Uuid::try_parse(text).map_err(|_not_uuid| ApiError::new(proc::REQUEST, "the uid is no UUID"))
}

/// The refusal that answers an executor's failure: the draft's refusals by
/// their state, a stale row version as `412`, an unknown record as `404`,
/// anything else as the store's.
fn executor_error(error: ExecutorError) -> ApiError {
    match error {
        ExecutorError::Conflict { .. } | ExecutorError::Execution(ExecutionError::Conflict) => {
            ApiError::new(proc::STALE, "the record changed since it was read")
        }
        ExecutorError::Create(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::Execution(refusal @ ExecutionError::Artefact(_)) => {
            ApiError::new(proc::DEFINITION, refusal.to_string())
        }
        ExecutorError::Execution(
            refusal @ (ExecutionError::Ended(_) | ExecutionError::NotPlanned(_)),
        ) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Activate(refusal) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Origin(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::Transition(refusal) => transition_refused(&refusal),
        ExecutorError::Execution(ExecutionError::Unknown)
        | ExecutorError::NotATask
        | ExecutorError::NotInDefinition => not_found(),
        ExecutorError::Update(refusal @ UpdateError::NotPlanned(_)) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::Update(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::End(refusal) => end_refused(&refusal),
        ExecutorError::Replace(refusal) => match *refusal {
            ReplaceError::End(refusal) => end_refused(&refusal),
            refusal @ ReplaceError::ConceptDiffers => {
                ApiError::new(proc::CONCEPT, refusal.to_string())
            }
            refusal => ApiError::new(proc::STATE, refusal.to_string()),
        },
        ExecutorError::Execution(refusal @ ExecutionError::NotANewVersion) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::Control(refusal @ ControlError::NoRightToCorrect) => {
            ApiError::new(proc::RIGHT, refusal.to_string())
        }
        ExecutorError::Control(
            refusal @ (ControlError::NotActive(_)
            | ControlError::NotSuspended(_)
            | ControlError::InError),
        ) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Notify(refusal @ NotifyRefusal::NotAllowed) => {
            ApiError::new(proc::FROM, refusal.to_string())
        }
        ExecutorError::Retry(refusal) => ApiError::new(proc::RETRY, refusal.to_string()),
        ExecutorError::NoServiceIdentity => ApiError::new(
            proc::STATE,
            "no service identity is configured to attribute an engine-created record to",
        ),
        error => ApiError::store(&error),
    }
}

/// The draft's code for a refused transition.
fn transition_refused(refusal: &TransitionRefusal) -> ApiError {
    let code = match refusal {
        TransitionRefusal::Required => proc::REQUIRED,
        TransitionRefusal::NotOwner => proc::OWNER,
        TransitionRefusal::NotCorrector => proc::RIGHT,
        TransitionRefusal::EntriesNeedCommit => proc::COMMIT,
        TransitionRefusal::NoOverride | TransitionRefusal::NoReason => proc::PARAMETER,
        _ => proc::STATE,
    };
    ApiError::new(code, refusal.to_string())
}

/// The refusal of an execution's end: one that has ended is refused in its
/// state, anything else is the store's.
fn end_refused(refusal: &EndError) -> ApiError {
    match refusal {
        EndError::Ended(_) => ApiError::new(proc::STATE, refusal.to_string()),
        refusal => ApiError::store(refusal),
    }
}

/// The state every handler reads.
type Shared = State<Api>;

#[cfg(test)]
mod tests;
