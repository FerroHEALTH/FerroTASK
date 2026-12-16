// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A caller's SMART on openEHR grant, checked against the record a route
//! touches (`docs/architecture.md` section 11.5; the drafts' chapters
//! "REST binding (ITS)", Authorisation).
//!
//! The guard checks a route whose resource is in its path. A route whose
//! resource is a record's, such as a task's work plan definition, is
//! checked here once the handler has read the record: the grant must cover
//! the rule's family and permission on that resource, and a grant that
//! counts only through `patient/` scopes admits only a record of the
//! launch context's `ehrId`, never one without an EHR.

use ferrohealth_smart::openehr::smart_scopes::{Permission, ResourceFamily, SmartScope};
use ferrohealth_smart::openehr::{confined, covering};
use ferrohealth_smart::resource::{Caller, Honoured};
use http::request::Parts;

use crate::api::BASE;
use crate::api::error::{ApiError, Terminology, proc};
use crate::smart::honours::Honours;
use crate::smart::table::{self, FAMILIES, Family, Place, Resource, Rule};

/// `path` from the binding's base on: a nested router sees its path without
/// the base it is nested under, a router above it with the base.
fn from_base(path: &str) -> String {
    // NOTE: axum 0.8 `Router::nest` hands a nested router its path and matched template without the base.
    match path.find(BASE) {
        Some(at) => path.get(at..).unwrap_or(path).to_owned(),
        None => format!("{BASE}{path}"),
    }
}

/// What a search reaches under a caller's grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach<'a> {
    /// Every record the search selects.
    Every,
    /// Only the records of one EHR, the token's launch context, or none
    /// when the token names no EHR.
    Ehr(Option<&'a str>),
}

/// What a caller's token grants, and the rule of the route it called.
#[derive(Debug, Clone, Default)]
pub struct Grant {
    scopes: Vec<SmartScope>,
    honoured: Honoured,
    ehr_id: Option<String>,
    rule: Option<&'static Rule>,
}

impl Grant {
    /// The grant of `caller`, honoured by `honours`.
    #[must_use]
    pub fn of(caller: &Caller, honours: &Honours) -> Self {
        Self {
            scopes: caller.openehr_scopes_known(&FAMILIES),
            honoured: honours.of(caller),
            ehr_id: caller.ehr_id().map(str::to_owned),
            rule: None,
        }
    }

    /// The grant of the space-delimited `scope` claim, honoured as
    /// `honoured`, with `ehr_id` as its launch context.
    #[must_use]
    pub fn from_claim(scope: &str, honoured: Honoured, ehr_id: Option<&str>) -> Self {
        Self {
            scopes: SmartScope::parse_all_known(scope, &FAMILIES),
            honoured,
            ehr_id: ehr_id.map(str::to_owned),
            rule: None,
        }
    }

    /// The grant for the request whose head is `parts`, under the rule its
    /// matched route and method name.
    #[must_use]
    pub fn at(self, parts: &Parts) -> Self {
        let template = parts
            .extensions
            .get::<axum::extract::MatchedPath>()
            .map(|matched| from_base(matched.as_str()));
        let relative = from_base(parts.uri.path());
        self.under(&parts.method, template.as_deref(), &relative)
    }

    /// The grant under the rule `method` on the route `template` names, for
    /// a request on `relative`, both from the binding's base on.
    #[must_use]
    pub fn under(mut self, method: &http::Method, template: Option<&str>, relative: &str) -> Self {
        self.rule = match table::place(method, template, relative) {
            Place::Rule(rule) => Some(rule),
            Place::Outside | Place::Unknown => None,
        };
        self
    }

    /// Whether the grant covers the route's family and permission on
    /// `resource`, a record of the EHR `ehr`, or of none.
    ///
    /// # Errors
    ///
    /// The forbidden code of the route's terminology when no scope covers
    /// the resource or the route has no rule, and the not-found code when
    /// only `patient/` scopes cover it and the record is not of the launch
    /// context's EHR.
    pub fn authorise(&self, resource: &str, ehr: Option<&str>) -> Result<(), ApiError> {
        let forbidden = || {
            ApiError::new(
                proc::FORBIDDEN,
                "the access token does not permit this request",
            )
        };
        let Some(rule) = self.rule else {
            return Err(forbidden());
        };
        let refused = |error: ApiError| match rule.family.terminology() {
            Terminology::Proc => error,
            Terminology::Cds => error.in_cds(),
        };
        if rule.resource != Resource::Record {
            return Err(refused(forbidden()));
        }
        self.covers(rule.family, rule.permission, resource, ehr)
            .map_err(refused)
    }

    /// What a search under the route's rule reaches: only the launch
    /// context's EHR when only `patient/` scopes cover the rule, else every
    /// record the search selects. A route with no rule, which the guard has
    /// refused already, reaches nothing.
    #[must_use]
    pub fn reach(&self) -> Reach<'_> {
        let Some(rule) = self.rule else {
            return Reach::Ehr(None);
        };
        let grants = covering(
            &self.scopes,
            ResourceFamily::Extension(rule.family.extension()),
            rule.permission,
            None,
            self.honoured,
        );
        // NOTE: PROC 2.0.0 draft, "REST binding (ITS)", Authorisation: a patient/ scope admits only a record of the launch context's ehrId.
        if confined(&grants) {
            Reach::Ehr(self.ehr_id.as_deref())
        } else {
            Reach::Every
        }
    }

    /// Whether the grant covers the route's permission in `family`, one of
    /// the families its rule names, on `resource`: a definition route over
    /// a work plan definition or a decision module, by the artefact's kind.
    ///
    /// # Errors
    ///
    /// As [`Grant::authorise`], in the terminology of `family`.
    pub fn authorise_as(&self, family: Family, resource: &str) -> Result<(), ApiError> {
        let refused = |error: ApiError| match family.terminology() {
            Terminology::Proc => error,
            Terminology::Cds => error.in_cds(),
        };
        let forbidden = || {
            refused(ApiError::new(
                proc::FORBIDDEN,
                "the access token does not permit this request",
            ))
        };
        let Some(rule) = self.rule else {
            return Err(forbidden());
        };
        if rule.resource != Resource::Record || !rule.families().contains(&family) {
            return Err(forbidden());
        }
        self.covers(family, rule.permission, resource, None)
            .map_err(refused)
    }

    /// Whether the grant covers `permission` in `family` on `resource`, a
    /// record of the EHR `ehr`, or of none: one member of a route that
    /// changes records of several families, such as a change set.
    ///
    /// # Errors
    ///
    /// [`proc::FORBIDDEN`] when no scope covers the resource, and
    /// [`proc::NOT_FOUND`] when only `patient/` scopes cover it and the
    /// record is not of the launch context's EHR.
    pub fn covers(
        &self,
        family: Family,
        permission: Permission,
        resource: &str,
        ehr: Option<&str>,
    ) -> Result<(), ApiError> {
        let forbidden = || {
            ApiError::new(
                proc::FORBIDDEN,
                "the access token does not permit this request",
            )
        };
        let grants = covering(
            &self.scopes,
            ResourceFamily::Extension(family.extension()),
            permission,
            Some(resource),
            self.honoured,
        );
        if grants.is_empty() {
            return Err(forbidden());
        }
        // NOTE: PROC 2.0.0 draft, "REST binding (ITS)", Authorisation: a patient/ scope admits only a record of the launch context's ehrId.
        if confined(&grants) && (ehr.is_none() || ehr != self.ehr_id.as_deref()) {
            return Err(ApiError::new(proc::NOT_FOUND, "no such record is readable"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ferrohealth_smart::resource::Honoured;
    use http::Method;

    use super::Grant;
    use crate::api::BASE;
    use crate::smart::table::Family;

    /// The grant of `scope` for a `method` request on `route`.
    fn grant(scope: &str, honoured: Honoured, method: &Method, route: &str) -> Grant {
        let full = format!("{BASE}{route}");
        Grant::from_claim(scope, honoured, Some("ehr-1")).under(method, Some(&full), &full)
    }

    #[test]
    fn a_user_grant_covers_the_records_its_pattern_matches() {
        let task = grant(
            "user/task-org.example::*.u",
            Honoured::default(),
            &Method::POST,
            "/task_execution/{uid}/transition",
        );
        assert!(
            task.authorise("org.example::plan.v1.0.0", Some("ehr-2"))
                .is_ok()
        );
        let refused = task.authorise("org.other::plan.v1.0.0", None).unwrap_err();
        assert_eq!(http::StatusCode::FORBIDDEN, refused.status());
        assert_eq!("P-FORBIDDEN", refused.codes()[0].code());
    }

    #[test]
    fn a_patient_grant_reaches_only_records_of_the_launch_ehr() {
        let bound = Honoured {
            backend: false,
            patient: true,
        };
        let patient = grant(
            "patient/task-*.r",
            bound,
            &Method::GET,
            "/task_execution/{uid}",
        );
        assert!(
            patient
                .authorise("org.example::plan.v1.0.0", Some("ehr-1"))
                .is_ok()
        );
        for ehr in [Some("ehr-2"), None] {
            let refused = patient
                .authorise("org.example::plan.v1.0.0", ehr)
                .unwrap_err();
            assert_eq!(http::StatusCode::NOT_FOUND, refused.status(), "{ehr:?}");
        }
        let unbound = grant(
            "patient/task-*.r",
            Honoured::default(),
            &Method::GET,
            "/task_execution/{uid}",
        );
        assert_eq!(
            http::StatusCode::FORBIDDEN,
            unbound
                .authorise("org.example::plan.v1.0.0", Some("ehr-1"))
                .unwrap_err()
                .status(),
            "a patient grant of an issuer not bound to the CDR counts for nothing"
        );
    }

    #[test]
    fn a_cds_route_refuses_with_the_cds_code_and_another_family_grants_nothing() {
        let evaluation = grant(
            "user/task-*.cruds",
            Honoured::default(),
            &Method::GET,
            "/decision_record/{uid}",
        );
        let refused = evaluation
            .authorise("org.example::sepsis.v1.0.0", Some("ehr-1"))
            .unwrap_err();
        assert_eq!("B-FORBIDDEN", refused.codes()[0].code());
    }

    // NOTE: FerroHEALTH governance profile, "Routes and codes": the d permission of the module- scope covers withdrawing a deployment.
    #[test]
    fn a_deployment_withdrawal_needs_the_d_permission_of_its_family() {
        let route = "/deployment/{deployment_id}";
        let module = "org.example::sepsis.v1.0.0";
        let granted = grant(
            "user/module-*.d",
            Honoured::default(),
            &Method::DELETE,
            route,
        );
        assert!(granted.authorise_as(Family::Module, module).is_ok());
        let refused = grant(
            "user/module-*.crus",
            Honoured::default(),
            &Method::DELETE,
            route,
        )
        .authorise_as(Family::Module, module)
        .unwrap_err();
        assert_eq!(http::StatusCode::FORBIDDEN, refused.status());
        assert_eq!("B-FORBIDDEN", refused.codes()[0].code());
        let plan = grant(
            "user/plan-*.crus",
            Honoured::default(),
            &Method::DELETE,
            route,
        )
        .authorise_as(Family::Plan, "org.example::plan.v1.0.0")
        .unwrap_err();
        assert_eq!("P-FORBIDDEN", plan.codes()[0].code());
    }

    // NOTE: FerroHEALTH governance profile, "Routes and codes": a module's deployment is reached under its module- scope, a work plan's under plan-.
    #[test]
    fn each_deployment_route_grants_only_the_family_of_the_deployed_definition() {
        let (module, plan) = ("org.example::sepsis.v1.0.0", "org.example::plan.v1.0.0");
        for (method, route, letter) in [
            (Method::POST, "/deployment", 'u'),
            (Method::GET, "/deployment/{deployment_id}", 'r'),
            (Method::PUT, "/deployment/{deployment_id}", 'u'),
            (Method::DELETE, "/deployment/{deployment_id}", 'd'),
            (Method::GET, "/deployment/{deployment_id}/history", 'r'),
        ] {
            let held = |family: &str| {
                grant(
                    &format!("user/{family}-*.{letter}"),
                    Honoured::default(),
                    &method,
                    route,
                )
            };
            assert!(
                held("module").authorise_as(Family::Module, module).is_ok(),
                "{method} {route}"
            );
            assert!(
                held("plan").authorise_as(Family::Plan, plan).is_ok(),
                "{method} {route}"
            );
            let refused = held("plan")
                .authorise_as(Family::Module, module)
                .unwrap_err();
            assert_eq!("B-FORBIDDEN", refused.codes()[0].code(), "{method} {route}");
            let refused = held("module").authorise_as(Family::Plan, plan).unwrap_err();
            assert_eq!("P-FORBIDDEN", refused.codes()[0].code(), "{method} {route}");
        }
    }

    #[test]
    fn a_route_with_no_rule_grants_nothing() {
        let unknown = grant(
            "user/task-*.cruds",
            Honoured::default(),
            &Method::GET,
            "/unlisted",
        );
        assert!(unknown.authorise("org.example::plan.v1.0.0", None).is_err());
    }

    #[tokio::test]
    async fn the_rule_is_found_inside_the_router_nested_under_the_base() {
        use axum::Router;
        use axum::extract::FromRequestParts;
        use axum::routing::get;
        use http::request::Parts;

        struct Seen(bool);
        impl<S: Send + Sync> FromRequestParts<S> for Seen {
            type Rejection = std::convert::Infallible;
            fn from_request_parts(
                parts: &mut Parts,
                _state: &S,
            ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
                let grant = Grant::from_claim("user/task-*.r", Honoured::default(), None).at(parts);
                std::future::ready(Ok(Self(
                    grant.authorise("org.example::plan.v1.0.0", None).is_ok(),
                )))
            }
        }
        async fn handler(Seen(seen): Seen) -> &'static str {
            if seen { "granted" } else { "refused" }
        }
        let app = Router::new().nest(
            BASE,
            Router::new().route("/task_execution/{uid}", get(handler)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let text = reqwest::get(format!("http://{address}{BASE}/task_execution/7"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!("granted", text);
    }
}
