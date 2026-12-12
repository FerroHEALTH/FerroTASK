// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The REST API under `/api/v1` (`docs/architecture.md` section 11.1).
//!
//! Each route binds one operation of the PROC 2.0.0 draft's "Service
//! model" to HTTP, in the draft's informative resource layout under the
//! plural resource group names the SMART guard scopes by: `artefacts`
//! (`load_definition`, `validate_definition`, `get_definition`),
//! `deployments`, `executions` (`create_execution`, `activate`,
//! `get_execution`, `read_history`) and `tasks` (`transition` and the
//! task's read). [`routes`] builds the router and the list of its
//! operations from one table, and `openapi.json` beside the crate
//! describes them; a test holds the two equal.
//!
//! Every request is made for a [`Principal`] the [`Admit`] port gives:
//! the person, their identity as an event's actor and the CDR port acting
//! for them, through which every read of a patient's record is checked
//! (section 9.5). A record sealed under the key of an EHR the caller does
//! not read answers `404`, as an unknown one does. The binding is our own
//! design: no specification defines one.

pub mod approvals;
pub mod artefacts;
pub mod deployments;
pub mod executions;
pub mod grants;
pub mod onward;
pub mod problem;
pub mod tasks;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRequestParts, State};
use axum::handler::Handler;
use axum::response::Response;
use axum::routing::{MethodRouter, get, post};
use ferrotask_cdr::adapter::ItsRestCdr;

use crate::audit::cdr::Recorded;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_store::execution::ExecutionError;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::{Kek, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use http::Method;
use http::request::Parts;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;

use crate::api::problem::{ApiError, Kind};
use crate::journal::Lane;
use crate::priority::Priorities;
use crate::scheduler::Service;
use crate::settings::rights::Person;
use crate::settings::snapshot::SettingsCache;

/// The path every route of the REST API is mounted under.
pub const BASE: &str = "/api/v1";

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
    /// The CDR port acting for the person (section 9.5), each call that
    /// reaches patient data recorded in the person's name (section 11.5).
    pub cdr: Recorded<ItsRestCdr>,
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
    priorities: Option<Priorities>,
    module_trust: Arc<ferrotask_cds::trust::Keyring>,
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
        Self {
            admit,
            store,
            cache,
            lane,
            service,
            kek: keys.kek,
            lookup: keys.lookup,
            priorities: None,
            module_trust: Arc::default(),
        }
    }

    /// The API, loading a `published` decision module only when its
    /// signature verifies under a key of `keyring` for its signer's
    /// namespace (CDS 3.0.0 draft master12, "Digests and signatures").
    #[must_use]
    pub fn with_module_trust(mut self, keyring: ferrotask_cds::trust::Keyring) -> Self {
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

    /// The settings every request of this call reads, once.
    fn settings(&self) -> Result<Arc<crate::settings::snapshot::Snapshot>, ApiError> {
        self.cache.current().map_err(|_unserved| {
            ApiError::new(
                Kind::StoreUnavailable,
                "the runtime settings cannot be served",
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
    /// of; [`Kind::NotFound`] otherwise, as for an unknown record.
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
                Err(error) if error.problem().status() == http::StatusCode::NOT_FOUND => {}
                Err(error) => return Err(error),
            }
        }
        Ok(keys)
    }
}

/// The refusal of a record that does not exist or may not be read.
fn not_found() -> ApiError {
    ApiError::new(Kind::NotFound, "no such record is readable")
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
        let routed: MethodRouter<Api> = match *method {
            Method::GET => get(handler),
            _ => post(handler),
        };
        self.operations.push(Operation {
            method: if *method == Method::GET {
                "get"
            } else {
                "post"
            },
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
        "/artefacts",
        "load_definition",
        artefacts::load,
    )
    .route(
        &Method::POST,
        "/artefacts/$validate",
        "validate_definition",
        artefacts::validate,
    )
    .route(
        &Method::GET,
        "/artefacts/{content_hash}",
        "get_definition",
        artefacts::get,
    )
    .route(
        &Method::GET,
        "/artefacts",
        "list_definitions",
        artefacts::list,
    )
    .route(
        &Method::GET,
        "/artefacts/{content_hash}/report",
        "get_load_report",
        artefacts::report,
    )
    .route(
        &Method::POST,
        "/artefacts/{content_hash}/$lifecycle",
        "set_lifecycle_state",
        artefacts::lifecycle,
    )
    .route(
        &Method::GET,
        "/approvals",
        "list_approvals",
        approvals::list,
    )
    .route(
        &Method::POST,
        "/approvals/{content_hash}/$approve",
        "approve",
        approvals::approve,
    )
    .route(
        &Method::POST,
        "/approvals/{content_hash}/$retire",
        "retire",
        approvals::retire,
    )
    .route(&Method::GET, "/grants", "list_grants", grants::list)
    .route(&Method::POST, "/grants", "enable_grant", grants::enable)
    .route(
        &Method::POST,
        "/grants/{grant_id}/$withdraw",
        "withdraw_grant",
        grants::withdraw,
    )
    .route(&Method::POST, "/deployments", "deploy", deployments::deploy)
    .route(
        &Method::POST,
        "/executions",
        "create_execution",
        executions::create,
    )
    .route(
        &Method::GET,
        "/executions/{uid}",
        "get_execution",
        executions::get,
    )
    .route(
        &Method::POST,
        "/executions/{uid}/$activate",
        "activate",
        executions::activate,
    )
    .route(
        &Method::GET,
        "/executions/{uid}/history",
        "read_history",
        executions::history,
    )
    .route(&Method::GET, "/tasks/{uid}", "get_task", tasks::get)
    .route(
        &Method::POST,
        "/tasks/{uid}/$transition",
        "transition",
        tasks::transition,
    )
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
    Uuid::try_parse(text)
        .map_err(|_not_uuid| ApiError::new(Kind::InvalidRequest, "the uid is no UUID"))
}

/// The refusal that answers an executor's failure: the draft's refusals by
/// their state, a stale row version as `412`, an unknown record as `404`,
/// anything else as the store's.
fn executor_error(error: ExecutorError) -> ApiError {
    match error {
        ExecutorError::Conflict { .. } | ExecutorError::Execution(ExecutionError::Conflict) => {
            ApiError::new(Kind::Stale, "the record changed since it was read")
        }
        ExecutorError::Create(refusal) => ApiError::new(Kind::Unprocessable, refusal.to_string()),
        ExecutorError::Execution(
            refusal @ (ExecutionError::Artefact(_)
            | ExecutionError::Ended(_)
            | ExecutionError::NotPlanned(_)),
        ) => ApiError::new(Kind::Refused, refusal.to_string()),
        ExecutorError::Activate(refusal) => ApiError::new(Kind::Refused, refusal.to_string()),
        ExecutorError::Origin(refusal) => ApiError::new(Kind::Unprocessable, refusal.to_string()),
        ExecutorError::Transition(refusal) => ApiError::new(Kind::Refused, refusal.to_string()),
        ExecutorError::Execution(ExecutionError::Unknown)
        | ExecutorError::NotATask
        | ExecutorError::NotInDefinition => not_found(),
        ExecutorError::NoServiceIdentity => ApiError::new(
            Kind::Refused,
            "no service identity is configured to attribute an engine-created record to",
        ),
        error => ApiError::store(&error),
    }
}

/// The state every handler reads.
type Shared = State<Api>;

#[cfg(test)]
mod tests;
