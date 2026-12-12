// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The REST API under `/api/v1` (`docs/architecture.md` section 11.1).
//!
//! Each route binds one operation of the PROC 2.0.0 draft's "Service
//! model" to HTTP, in the draft's informative resource layout under the
//! plural resource group names the SMART guard scopes by: `artefacts`
//! (`load_definition`, `validate_definition`, `get_definition`),
//! `deployments`, `executions` (`create_execution`, `activate`,
//! `get_execution`, `read_history`, and in [`operations`]
//! `update_execution`, `suspend_execution`, `resume_execution`,
//! `cancel_execution`, `abandon_execution`, `replace_execution`,
//! `mark_execution_in_error` and `notify`) and `tasks` (`transition` and
//! the task's read). [`routes`] builds the router and the list of its
//! operations from one table, and `openapi.json` beside the crate
//! describes them; a test holds the two equal.
//!
//! Every request is made for a [`Principal`] the [`Admit`] port gives:
//! the person, their identity as an event's actor and the CDR port acting
//! for them, through which every read of a patient's record is checked
//! (section 9.5). A record sealed under the key of an EHR the caller does
//! not read answers `404`, as an unknown one does. The binding is our own
//! design: no specification defines one.

pub mod artefacts;
pub mod deployments;
pub mod executions;
pub mod onward;
pub mod operations;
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
use ferrotask_engine::arm::events::NotifyRefusal;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::control::ControlError;
use ferrotask_engine::execution::{EndError, ReplaceError};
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

use crate::api::problem::{ApiError, Kind};
use crate::journal::Lane;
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
    /// The `PERFORMER_SPEC` roles the person holds (section 7.7).
    pub roles: Vec<DvCodedText>,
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
        }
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

    /// The routes `add` adds to these.
    fn with(self, add: fn(Self) -> Self) -> Self {
        add(self)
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
    .with(execution_operations)
}

/// The routes of the execution operations of [`operations`].
fn execution_operations(routes: Routes) -> Routes {
    routes
        .route(
            &Method::POST,
            "/executions/{uid}/$update_execution",
            "update_execution",
            operations::update,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/$suspend_execution",
            "suspend_execution",
            operations::suspend,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/$resume_execution",
            "resume_execution",
            operations::resume,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/$cancel_execution",
            "cancel_execution",
            operations::cancel,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/$abandon_execution",
            "abandon_execution",
            operations::abandon,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/$replace_execution",
            "replace_execution",
            operations::replace,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/$mark_execution_in_error",
            "mark_execution_in_error",
            operations::mark_in_error,
        )
        .route(
            &Method::POST,
            "/executions/{uid}/notification",
            "notify",
            operations::notify,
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
        ExecutorError::Update(refusal @ UpdateError::NotPlanned(_)) => {
            ApiError::new(Kind::Refused, refusal.to_string())
        }
        ExecutorError::Update(refusal) => ApiError::new(Kind::Unprocessable, refusal.to_string()),
        ExecutorError::End(refusal) => end_refused(&refusal),
        ExecutorError::Replace(refusal) => match *refusal {
            ReplaceError::End(refusal) => end_refused(&refusal),
            refusal => ApiError::new(Kind::Unprocessable, refusal.to_string()),
        },
        ExecutorError::Control(refusal @ ControlError::NoRightToCorrect) => {
            ApiError::new(Kind::NotEntitled, refusal.to_string())
        }
        ExecutorError::Control(
            refusal @ (ControlError::NotActive(_)
            | ControlError::NotSuspended(_)
            | ControlError::InError),
        ) => ApiError::new(Kind::Refused, refusal.to_string()),
        ExecutorError::Notify(refusal @ NotifyRefusal::NotAllowed) => {
            ApiError::new(Kind::NotEntitled, refusal.to_string())
        }
        ExecutorError::Retry(refusal) => ApiError::new(Kind::Refused, refusal.to_string()),
        ExecutorError::NoServiceIdentity => ApiError::new(
            Kind::Refused,
            "no service identity is configured to attribute an engine-created record to",
        ),
        error => ApiError::store(&error),
    }
}

/// The refusal of an execution's end: one that has ended is refused in its
/// state, anything else is the store's.
fn end_refused(refusal: &EndError) -> ApiError {
    match refusal {
        EndError::Ended(_) => ApiError::new(Kind::Refused, refusal.to_string()),
        refusal => ApiError::store(refusal),
    }
}

/// The state every handler reads.
type Shared = State<Api>;

#[cfg(test)]
mod tests;
