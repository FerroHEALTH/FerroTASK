// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The guard in front of the REST API: the `ferrohealth-smart` layer
//! reading [`crate::smart::table`], the roles of the `roles` runtime
//! setting, and the binding's problem details every refusal answers with.
//!
//! Each request reads the roles once at entry ([`Roster`]): the layer builds
//! the route's requirement from them, and the handler's [`Acting`] maps the
//! caller's token roles to the [`Person`] the services take, so a role
//! claim set at run time admits its holder on the next request (section
//! 25.11). A request without a valid token answers `401` with the bearer
//! challenge, a token that grants no permission for the route `403`
//! (RFC 6750 §3.1), and a token whose issuer's key set cannot be read
//! `503`. No refusal names a claim, a scope or the token, and the audit
//! line the layer writes carries no token. No specification governs the
//! guard's shape: our own design.

use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use std::sync::Arc;

use axum::extract::{FromRequestParts, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use ferrohealth_smart::guard::{AuthLayer, Classify, Render, Requirement, Target};
use ferrohealth_smart::openehr::smart_scopes::ResourceFamily;
use ferrohealth_smart::refusal::{Denied, Refusal};
use ferrohealth_smart::resource::Access;
use http::header::WWW_AUTHENTICATE;
use http::request::Parts;
use http::{Extensions, HeaderValue, Method, Uri};

use crate::api::error::{ApiError, Code, Terminology, cds, proc};
use crate::settings::rights::{Person, Role};
use crate::settings::schema::Roles as RoleClaims;
use crate::settings::snapshot::SettingsCache;
use crate::smart::Smart;
use crate::smart::table::{self, Place, Resource, Roles, Rule};

/// The detail of a request that carries no valid access token.
pub const UNAUTHENTICATED: &str = "the request carries no valid access token for this server";

/// The detail of a token that does not permit the request.
pub const NOT_PERMITTED: &str = "the access token does not permit this request";

/// The detail of a token the authorization server could not check.
pub const UNAVAILABLE: &str =
    "the access token could not be checked: the authorization server could not be read";

/// Where the role claims of the `roles` runtime setting are read from.
pub trait Roster: Send + Sync + 'static {
    /// Returns the current role claims; none set while the settings cannot
    /// be served.
    fn roles(&self) -> RoleClaims;
}

impl Roster for SettingsCache {
    fn roles(&self) -> RoleClaims {
        // NOTE: docs/architecture.md section 25.11: settings that cannot be served grant no runtime role.
        self.current()
            .map(|snapshot| snapshot.groups().roles.clone())
            .unwrap_or_default()
    }
}

/// The roles one request is judged under: the bootstrap administrator
/// claim and the `roles` runtime setting as the request read it at entry.
#[derive(Debug, Clone, Default)]
pub struct RoleMap {
    /// The role that names an administrator.
    administrator: Option<String>,
    /// The runtime role claims.
    claims: RoleClaims,
}

impl RoleMap {
    /// Returns the role map of `administrator` and `claims`.
    #[must_use]
    pub const fn new(administrator: Option<String>, claims: RoleClaims) -> Self {
        Self {
            administrator,
            claims,
        }
    }

    /// Returns the claim that names `role`, when one is set.
    #[must_use]
    pub fn claim(&self, role: Role) -> Option<&str> {
        let claim = match role {
            Role::Administrator => self.administrator.as_deref(),
            Role::ClinicalApprover => self.claims.clinical_approver.as_deref(),
            Role::PrivacyOfficer => self.claims.privacy_officer.as_deref(),
            Role::Operator => self.claims.operator.as_deref(),
            Role::Reviewer => self.claims.reviewer.as_deref(),
            Role::Assigner => self.claims.assigner.as_deref(),
            Role::RecordCorrector => self.claims.record_corrector.as_deref(),
        };
        claim.filter(|claim| !claim.is_empty())
    }

    /// Returns the person `access` names, with each role whose claim the
    /// token carries, or `None` for a request with no caller.
    #[must_use]
    pub fn person(&self, access: &Access) -> Option<Person> {
        let caller = access.caller()?;
        let roles = Role::ALL.into_iter().filter(|role| {
            self.claim(*role)
                .is_some_and(|claim| caller.has_role(claim))
        });
        Some(Person::new(caller.subject(), roles))
    }

    /// Returns the `PERFORMER_SPEC` roles the caller `access` names holds,
    /// through the `performers` list of the `roles` setting (section 7.7).
    #[must_use]
    pub fn performer_roles(&self, access: &Access) -> Vec<DvCodedText> {
        access.caller().map_or_else(Vec::new, |caller| {
            crate::worklist::roles(&self.claims.performers, |claim| caller.has_role(claim))
        })
    }

    /// Returns the requirement `rule` sets beside a route's scope: any one
    /// of the roles it names whose claim is set, and none at all when no
    /// such claim is set.
    fn requirement(&self, rule: Roles) -> Option<Requirement> {
        let roles: &[Role] = match rule {
            Roles::Scoped => return None,
            Roles::Administrator => &[Role::Administrator],
            Roles::ClinicalApproverOrAdministrator => {
                &[Role::Administrator, Role::ClinicalApprover]
            }
            Roles::SettingsStaff => &[
                Role::Administrator,
                Role::ClinicalApprover,
                Role::PrivacyOfficer,
            ],
        };
        let either = roles
            .iter()
            .filter_map(|role| self.claim(*role))
            .map(|claim| Requirement::Role(claim.to_owned()))
            .reduce(|left, right| Requirement::Either(Box::new(left), Box::new(right)));
        // NOTE: docs/architecture.md section 25.11: a role no claim names is held by nobody; an empty client list admits no caller.
        Some(either.unwrap_or(Requirement::Client {
            client_ids: Vec::new(),
            basic_users: Vec::new(),
        }))
    }
}

/// `path` below `base`, the path every route is mounted under.
fn relative<'a>(base: &str, path: &'a str) -> &'a str {
    // NOTE: axum 0.8 `Router::nest` hands a nested router its path without the base, and the router serves both shapes.
    path.strip_prefix(base)
        .filter(|rest| !base.is_empty() && rest.starts_with('/'))
        .unwrap_or(path)
}

/// The route template axum matched for a request, below `base`.
fn template<'a>(base: &str, extensions: &'a Extensions) -> Option<&'a str> {
    extensions
        .get::<axum::extract::MatchedPath>()
        .map(|matched| relative(base, matched.as_str()))
}

/// The requirement `rule` sets at the guard for a request on `path`: the
/// rule's family and permission on the resource the path names, on every
/// resource, or, for a route whose resource is a record, only a valid token
/// here and the grant at the handler once the record is read.
fn granting(rule: &Rule, path: &str) -> Requirement {
    let resource = match rule.resource {
        Resource::Record => return Requirement::Caller,
        Resource::Every => None,
        Resource::Area(area) => Some(area.to_owned()),
        Resource::Path(name) => {
            match table::parameter(rule.route, table::below_api(path).unwrap_or(path), name) {
                Some(value) => Some(value.to_owned()),
                // NOTE: no specification governs this: our own design; a path that names no resource fails closed.
                None => return Requirement::Refused,
            }
        }
    };
    Requirement::OpenEhr {
        family: ResourceFamily::Extension(rule.family.extension()),
        permission: rule.permission,
        resource,
    }
}

/// How the layer reads a request: the rule of the access table its route
/// template and method name, with the roles the request read at entry.
#[derive(Debug, Clone)]
pub struct Classifier {
    /// The base path every route is mounted under.
    base: String,
}

impl Classify for Classifier {
    fn classify(&self, method: &Method, uri: &Uri, extensions: &Extensions) -> Option<Target> {
        let relative = relative(&self.base, uri.path());
        let route = template(&self.base, extensions);
        let rule = match table::place(method, route, relative) {
            Place::Outside => return None,
            // NOTE: no specification governs this: our own design; a route no rule names fails closed.
            Place::Unknown => return Some(Target::new("unscoped", Requirement::Refused)),
            Place::Rule(rule) => rule,
        };
        let scope = granting(rule, relative);
        let roles = extensions
            .get::<Arc<RoleMap>>()
            .map_or_else(RoleMap::default, |map| RoleMap::clone(map));
        let requirement = match roles.requirement(rule.roles) {
            None => scope,
            Some(roles) => Requirement::All(vec![scope, roles]),
        };
        let target = Target::new(rule.family.name(), requirement);
        Some(match route {
            Some(route) => target.route(route),
            None => target,
        })
    }
}

/// The problem details every refusal answers with, carrying the challenge.
#[derive(Debug, Clone)]
pub struct Refused {
    /// The realm every challenge names.
    realm: Option<String>,
    /// The base path every route is mounted under.
    base: String,
}

/// The code of `refusal` in `terminology`.
fn code(refusal: &Refusal, terminology: Terminology) -> Code {
    match (refusal, terminology) {
        (Refusal::Unavailable, Terminology::Proc) => proc::UNAVAILABLE,
        (Refusal::Unavailable, Terminology::Cds) => cds::UNAVAILABLE,
        (Refusal::Forbidden | Refusal::Unclassified, Terminology::Proc) => proc::FORBIDDEN,
        (Refusal::Forbidden | Refusal::Unclassified, Terminology::Cds) => cds::FORBIDDEN,
        (_, Terminology::Proc) => proc::UNAUTHENTICATED,
        (_, Terminology::Cds) => cds::UNAUTHENTICATED,
    }
}

impl Render for Refused {
    fn render(&self, denied: &Denied, parts: &Parts) -> Response {
        let refusal = denied.refusal();
        let detail = match refusal {
            Refusal::Unavailable => UNAVAILABLE,
            Refusal::Forbidden | Refusal::Unclassified => NOT_PERMITTED,
            _ => UNAUTHENTICATED,
        };
        let terminology = match table::place(
            &parts.method,
            template(&self.base, &parts.extensions),
            relative(&self.base, parts.uri.path()),
        ) {
            Place::Rule(rule) => rule.family.terminology(),
            Place::Outside | Place::Unknown => Terminology::Proc,
        };
        let code = code(refusal, terminology);
        let mut response = if code.status() == refusal.status() {
            ApiError::new(code, detail).into_response()
        } else {
            let mut refused = ApiError::new(code, detail).into_response();
            *refused.status_mut() = refusal.status();
            refused
        };
        if let Some(challenge) = denied
            .challenge(self.realm.as_deref())
            .and_then(|challenge| HeaderValue::from_str(&challenge).ok())
        {
            response.headers_mut().insert(WWW_AUTHENTICATE, challenge);
        }
        response
    }
}

/// What the entry step reads once per request.
#[derive(Clone)]
pub struct Entry {
    /// The role that names an administrator.
    administrator: Option<String>,
    /// Where the runtime role claims come from.
    roster: Arc<dyn Roster>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry").finish_non_exhaustive()
    }
}

/// Reads the roles once at entry and leaves them on the request, for the
/// layer's requirement and the handler's [`Acting`].
async fn enter(State(entry): State<Entry>, mut request: Request, next: Next) -> Response {
    let map = RoleMap::new(entry.administrator.clone(), entry.roster.roles());
    request.extensions_mut().insert(Arc::new(map));
    next.run(request).await
}

/// Returns `router` behind the guard of `smart`: the roles read once at
/// entry from `roles`, then the scope table under `base`, the base path
/// every route is mounted under.
///
/// Every route of `router` under the binding's base is held; any other
/// route passes untouched.
pub fn guard<S: Clone + Send + Sync + 'static>(
    router: axum::Router<S>,
    smart: &Smart,
    roles: Arc<dyn Roster>,
    base: &str,
) -> axum::Router<S> {
    let gate = smart.gate().clone();
    let base = base.trim_end_matches('/').to_owned();
    let render = Refused {
        realm: gate.realm().map(str::to_owned),
        base: base.clone(),
    };
    let classifier = Classifier { base };
    let entry = Entry {
        administrator: smart.administrator_claim().map(str::to_owned),
        roster: roles,
    };
    router
        .layer(AuthLayer::new(gate, classifier).with_render(render))
        .layer(axum::middleware::from_fn_with_state(entry, enter))
}

/// The caller of a guarded handler: the access the layer admitted and the
/// person it names, with the roles the request read at entry.
#[derive(Debug, Clone)]
pub struct Acting {
    /// What the gate established.
    access: Access,
    /// The person, by token subject and roles.
    person: Person,
    /// The `PERFORMER_SPEC` roles the person holds.
    performer_roles: Vec<DvCodedText>,
}

impl Acting {
    /// Returns what the gate established, the caller's token among it.
    #[must_use]
    pub const fn access(&self) -> &Access {
        &self.access
    }

    /// Returns the person acting.
    #[must_use]
    pub const fn person(&self) -> &Person {
        &self.person
    }

    /// Returns the `PERFORMER_SPEC` roles the person holds.
    #[must_use]
    pub fn performer_roles(&self) -> &[DvCodedText] {
        &self.performer_roles
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Acting {
    type Rejection = Response;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Response>> + Send {
        std::future::ready(acting(parts))
    }
}

/// Returns the caller the guard admitted on `parts`, or the `401` of a
/// handler outside the guard, which admits nobody.
fn acting(parts: &Parts) -> Result<Acting, Response> {
    let refused = || ApiError::new(proc::UNAUTHENTICATED, UNAUTHENTICATED).into_response();
    let access = parts
        .extensions
        .get::<Access>()
        .cloned()
        .ok_or_else(refused)?;
    let map = parts
        .extensions
        .get::<Arc<RoleMap>>()
        .cloned()
        .unwrap_or_default();
    let person = map.person(&access).ok_or_else(refused)?;
    let performer_roles = map.performer_roles(&access);
    Ok(Acting {
        access,
        person,
        performer_roles,
    })
}
