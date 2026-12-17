// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The REST API, the openEHR ITS-REST binding of the PROC 2.0.0 and CDS
//! 3.0.0 drafts under `/ferrotask/rest/openehr/v1` (`docs/architecture.md`
//! section 11.1; each draft's chapter "REST binding (ITS)").
//!
//! Every path segment names a draft class, attribute or collection, and
//! every resource has one address: a definition at
//! `/definition/{definition_id}`, a work plan execution at
//! `/work_plan_execution/{uid}`, a task at `/task_execution/{uid}`. A
//! record names its patient in its own `ehr_id`, and a list takes
//! `?ehr_id=`. A lifecycle move is
//! a `POST` of its event to the record ([`binding`]), and every refusal
//! answers RFC 9457 problem details ([`error`]). A kept result's decision
//! record is `/decision_record/{uid}` ([`records`]). [`routes`] builds the router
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
pub mod decisions;
pub mod definitions;
pub mod deployments;
pub mod entry;
pub mod error;
pub mod evaluations;
pub mod execution_ops;
pub mod executions;
pub mod external;
pub mod grant;
pub mod grants;
pub mod group_ops;
pub mod halts;
pub mod listing;
pub mod modules;
pub mod onward;
pub mod operator;
pub mod proposal_ops;
pub mod query;
pub mod records;
pub mod settings;
mod subjects;
pub mod subscriptions;
pub mod system;
mod table;
pub mod task_ops;
pub mod tasks;
pub mod user_mappings;
pub mod worklist;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRequestParts, State};
use axum::handler::Handler;
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, options, patch, post, put};
use ferrotask_cdr::adapter::ItsRestCdr;

use crate::audit::cdr::Recorded;
use ferrotask_engine::arm::events::NotifyRefusal;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::control::ControlError;
use ferrotask_engine::execution::{EndError, ReplaceError};
use ferrotask_engine::perform::TransitionRefusal;
use ferrotask_engine::phase::{CreateError, UpdateError};
use ferrotask_store::clock;
use ferrotask_store::execution::ExecutionError;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::{Kek, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, Keyring};
use http::Method;
use http::request::Parts;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use uuid::Uuid;

use crate::api::error::{ApiError, proc};
use crate::api::grant::Grant;
use crate::api::query::Admits;
use crate::commit::HeldPoints;
use crate::halt::HaltService;
use crate::journal::Lane;
use crate::scheduler::Service;
use crate::settings::rights::Person;
use crate::settings::service::SettingsService;
use crate::settings::snapshot::SettingsCache;

/// The path every route of the REST API is mounted under, below `{base}`,
/// as FerroEHR serves ITS-REST under `/ferroehr/rest/openehr/v1`.
pub const BASE: &str = ferrotask_operator_api::paths::REST;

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

    /// Whether the caller's grant covers the route in `family` on the
    /// artefact `resource` ([`Grant::authorise_as`]).
    ///
    /// # Errors
    ///
    /// As [`Grant::authorise_as`].
    pub fn authorise_as(
        &self,
        family: crate::smart::table::Family,
        resource: &str,
    ) -> Result<(), ApiError> {
        self.grant.authorise_as(family, resource)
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
    keyring: Keyring,
    operations: Option<Arc<Operations>>,
    artefact_trust: Arc<ferrotask_cds::trust::Keyring>,
    catalog: Arc<crate::hooks::catalog::StoreCatalog>,
    terminologies: Arc<crate::hooks::terminology::Terminologies>,
    subscriptions: bool,
    external: Option<Arc<external::ExternalRequests>>,
    reads: Arc<crate::worklist::reads::ReadAnswers>,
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
    /// What an operator view's access record is written through.
    pub viewing: operator::Viewing,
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
            keyring: Keyring::new(
                store.pool().clone(),
                Arc::clone(&keys.kek),
                Arc::clone(&keys.lookup),
            ),
            admit,
            store,
            cache,
            lane,
            service,
            reads: Arc::default(),
            kek: keys.kek,
            lookup: keys.lookup,
            catalog,
            operations: None,
            artefact_trust: Arc::default(),
            terminologies: Arc::default(),
            subscriptions: false,
            external: None,
        }
    }

    /// The API, loading a `published` decision module or Task Planning
    /// definition only when a signature verifies under a key of `keyring`
    /// for its signer's namespace (CDS 3.0.0 draft master12, "Digests and
    /// signatures"; PROC 2.0.0 draft, "Approval and publication").
    #[must_use]
    pub fn with_artefact_trust(mut self, keyring: ferrotask_cds::trust::Keyring) -> Self {
        self.catalog = Arc::new(crate::hooks::catalog::StoreCatalog::new(
            self.store.clone(),
            keyring.clone(),
        ));
        self.artefact_trust = Arc::new(keyring);
        self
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
        let at = clock::now(self.store.pool())
            .await
            .map_err(|error| ApiError::store(&error))?;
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
}

/// The refusal of a record that does not exist or may not be read.
pub(crate) fn not_found() -> ApiError {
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
    /// The query parameters it admits.
    pub admits: Admits,
}

/// The router of the REST API and the operations it serves, built from one
/// table.
#[derive(Debug)]
pub struct Routes {
    router: Router<Api>,
    operations: Vec<Operation>,
    queries: &'static [Admits],
}

impl Routes {
    /// An empty table whose operations admit the query parameters `queries`
    /// names.
    #[must_use]
    pub fn new(queries: &'static [Admits]) -> Self {
        Self {
            router: Router::new(),
            operations: Vec::new(),
            queries,
        }
    }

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
            Method::PATCH => (patch(handler), "patch"),
            Method::OPTIONS => (options(handler), "options"),
            _ => (post(handler), "post"),
        };
        let admits = Admits::of(self.queries, id);
        self.operations.push(Operation {
            method: name,
            path,
            id,
            admits,
        });
        self.router = self.router.route(path, admits.guard(routed));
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
    Routes::new(query::REST)
        .system()
        .definitions()
        .deployments()
        .governance()
        .records()
        .evaluations()
        .decisions()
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
            admits: Admits::none("callback"),
        });
    }
    operations.sort();
    operations
}

/// Reads a path's `uid` as the UUID every record this store keeps is named
/// by.
pub(crate) fn uid(text: &str) -> Result<Uuid, ApiError> {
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
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-DEFINITION answers a definition not loaded or not in a lifecycle state the operation admits.
        ExecutorError::Create(refusal @ (CreateError::NotLoaded | CreateError::NotUsable)) => {
            ApiError::new(proc::DEFINITION, refusal.to_string())
        }
        ExecutorError::Create(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::Execution(refusal @ ExecutionError::NotDeployed(_)) => {
            ApiError::new(proc::NOT_DEPLOYABLE, refusal.to_string())
        }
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
            ReplaceError::Parameter(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
            refusal @ (ReplaceError::NotLoaded | ReplaceError::NotUsable) => {
                ApiError::new(proc::DEFINITION, refusal.to_string())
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
mod tests {
    use ferrotask_engine::execution::ReplaceError;
    use ferrotask_engine::phase::CreateError;
    use ferrotask_store::executor::ExecutorError;
    use http::StatusCode;

    use super::executor_error;

    // NOTE: PROC 2.0.0 draft, "Execution operations" and "Errors and refusal codes": a definition not loaded or not in published or release_candidate answers P-DEFINITION.
    #[test]
    fn a_creation_or_replacement_of_an_unusable_definition_answers_p_definition() {
        let cases: [fn() -> ExecutorError; 4] = [
            || ExecutorError::Create(CreateError::NotUsable),
            || ExecutorError::Create(CreateError::NotLoaded),
            || ExecutorError::Replace(Box::new(ReplaceError::NotUsable)),
            || ExecutorError::Replace(Box::new(ReplaceError::NotLoaded)),
        ];
        for error in cases {
            let text = error().to_string();
            let refused = executor_error(error());
            assert_eq!(
                ("P-DEFINITION", StatusCode::CONFLICT),
                (refused.codes()[0].code(), refused.status()),
                "{text}"
            );
        }
    }
}
