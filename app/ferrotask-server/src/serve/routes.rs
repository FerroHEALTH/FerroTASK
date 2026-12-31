// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The routers `serve` mounts: the product routes, the REST API, the
//! operator API and the CDS Hooks service.

use super::{Acting, RestApi, ServeError, honours, service};
use crate::audit::AccessLog;
use crate::audit::cdr::Recorded;
use crate::callback::Callbacks;
use crate::config::auth::AuthSettings;
use crate::journal::Lane;
use crate::settings::snapshot::SettingsCache;
use axum::Router;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::store::Store;
use std::sync::Arc;

/// Returns the product's routes, `api` and the callback endpoint over
/// `callbacks`, behind the guard of the resource server `auth` describes,
/// its roles read from `cache` and its grants honoured as `acting` says,
/// under `base`, with the open SMART discovery document beside them.
pub(super) fn product(
    api: Router,
    auth: &AuthSettings,
    acting: Acting<'_>,
    cache: &Arc<SettingsCache>,
    base: &ferrohealth_server::section::BasePath,
    callbacks: Arc<Callbacks<Recorded<ItsRestCdr>>>,
) -> Result<Router, ServeError> {
    let smart = crate::smart::Smart::new(auth)
        .map_err(ServeError::Smart)?
        .with_honours(honours(acting, cache));
    let roles: Arc<dyn crate::smart::guard::Roster> = Arc::<SettingsCache>::clone(cache);
    let limiter = crate::limits::Limiter::new(Arc::<SettingsCache>::clone(cache));
    // NOTE: docs/architecture.md section 25.6: every evaluation route is held to its client's bound inside the guard.
    let routes =
        api.merge(crate::callback::routes(callbacks))
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                crate::limits::evaluations,
            ));
    // NOTE: docs/architecture.md section 11.5: every REST API route is held by the guard.
    let guarded = crate::smart::guard::guard(routes, &smart, roles, base.as_str());
    // NOTE: SMART App Launch 2.2.0, Conformance, §Using Well-Known: an app reads the document before it holds a token.
    let Some(discovery) = smart.discovery() else {
        tracing::warn!(
            "/.well-known/smart-configuration is not served: no issuer of [auth] has metadata to describe"
        );
        return Ok(guarded);
    };
    Ok(guarded.merge(discovery.clone().routes()))
}

/// The REST API's routes under `/ferrotask/rest/openehr/v1`, when the service identity, the
/// token exchange of a person's CDR calls, the access record lane and the
/// key-encryption key are configured; none otherwise, logged, since no
/// operation can then read a patient's record for its caller (sections
/// 9.5, 11.1 and 11.5).
pub(super) fn rest_api(parts: &RestApi<'_>) -> Router {
    let credentials = parts.acting.credentials;
    let (Some(identity), Some(onward), Some(access), Some(kek)) = (
        credentials.service_cdr.as_ref(),
        credentials.onward.as_ref(),
        parts.acting.access,
        parts.kek.clone(),
    ) else {
        tracing::warn!(
            "the REST API is not served: it needs [credentials.service_cdr], [credentials.onward], [audit] and [keys] kek"
        );
        return Router::new();
    };
    let Some(service) = service(identity, (parts.store, parts.cache), access) else {
        return Router::new();
    };
    let built = crate::cdr::service_cdr(identity, parts.cache, None).ok();
    let Some(base) = built else {
        tracing::error!("the REST API's CDR client does not build; the REST API is not served");
        return Router::new();
    };
    let onward = crate::cdr::onward(onward, Arc::clone(parts.cache));
    let admit = crate::api::onward::Onward::new(
        onward.clone(),
        base.into_cdr(),
        access.clone(),
        crate::cdr::location(Arc::clone(parts.cache)),
        honours(parts.acting, parts.cache),
    );
    let held_cdr = service.cdr().clone();
    let api = crate::api::Api::new(
        Arc::new(admit),
        parts.store.clone(),
        Arc::clone(parts.cache),
        Arc::clone(parts.lane),
        service,
        crate::api::Keys {
            kek: Arc::clone(&kek),
            lookup: Arc::clone(&parts.lookup),
        },
    )
    .with_operations(operations(parts, &kek, (access, onward), held_cdr))
    .with_artefact_trust(parts.acting.artefact_trust.clone());
    let api = match crate::dispatch::channel(
        (parts.store, parts.cache),
        &parts.acting.credentials.systems,
        parts.acting.public_url,
    ) {
        Some(channel) => api.with_external(crate::api::external::ExternalRequests::new(
            channel,
            Arc::clone(parts.cache),
        )),
        None => api,
    };
    // NOTE: docs/architecture.md section 11.1: a subscription is taken only where the delivery lane runs.
    let api = if parts.acting.credentials.outbound.is_some() {
        api.with_subscriptions()
    } else {
        api
    };
    Router::new()
        .nest(crate::api::BASE, crate::api::routes().router(api.clone()))
        .nest(
            crate::api::operator::BASE,
            crate::api::operator::routes().router(api),
        )
}

/// The services the settings and halt routes take their steps through,
/// each step audited in `access`; a held point is decided through `cdr`
/// acting for it.
pub(super) fn operations(
    parts: &RestApi<'_>,
    kek: &Arc<Kek>,
    (access, onward): (&AccessLog, ferrotask_cdr::onward::CdrOnward),
    cdr: Recorded<ItsRestCdr>,
) -> crate::api::Operations {
    crate::api::Operations {
        settings: crate::settings::service::SettingsService::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            parts.administrator_claim.clone().unwrap_or_default(),
            parts.acting.declaration.clone(),
            access.clone(),
        ),
        halts: crate::halt::HaltService::new(
            parts.store.clone(),
            (Arc::clone(parts.lane), Arc::clone(parts.certificates)),
            access.clone(),
        ),
        held: crate::commit::HeldPoints::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            cdr,
            Arc::clone(kek),
        ),
        mappings: crate::user_mapping::UserMappings::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            Some(onward),
        ),
        contests: crate::contest::Contests::new(
            parts.store.clone(),
            Arc::clone(kek),
            Arc::clone(parts.lane),
            access.clone(),
        ),
        viewing: crate::api::operator::Viewing {
            log: access.clone(),
            origin: parts.acting.public_url.map(str::to_owned),
        },
    }
}

/// The CDS Service's routes over the store, the settings and the journal
/// lane, the CDR identities of `acting`, the key-encryption key and the
/// keys a published module's signature verifies under
/// (`docs/architecture.md` section 11.2).
pub(super) fn cds_service(
    auth: &AuthSettings,
    (store, cache, lane): (&Store, &Arc<SettingsCache>, &Arc<Lane>),
    acting: Acting<'_>,
    kek: Option<&Arc<Kek>>,
    lookup: &Arc<LookupKeys>,
) -> Router {
    crate::hooks::routes(crate::hooks::Wiring {
        public_url: auth.public_url.as_deref(),
        store,
        settings: cache,
        lane,
        credentials: acting.credentials,
        access: acting.access,
        kek,
        lookup,
        artefact_trust: acting.artefact_trust,
    })
}
