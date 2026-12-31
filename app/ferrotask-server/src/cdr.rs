// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Where the CDR is: the `cdr` runtime setting's base URL
//! (`docs/architecture.md` sections 9.1 and 25.11).
//!
//! The CDR adapter reads the base URL on every call through [`location`],
//! so an approved change applies to the next call with no restart, and a
//! deployment with none set reaches no CDR. The token exchange of a
//! person's calls reads the scope ceiling the same way, at each exchange
//! ([`onward`]). No specification governs this: our own design.

use std::collections::BTreeSet;
use std::sync::Arc;

use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::credentials::ServiceClientError;
use ferrotask_cdr::error::{CdrError, Refusal};
use ferrotask_cdr::onward::{CdrOnward, CeilingUnread};
use ferrotask_cdr::scoped::ReadTemplates;
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_store::store::Store;
use ferrotask_store::upload::{ServedTemplates, TemplateFormat};
use url::Url;

use crate::config::credentials::{OnwardCdr, PrivacyCdr};

use crate::settings::snapshot::{SettingsCache, Snapshot};

/// Returns the CDR base URL `snapshot` names, `None` while none is set.
#[must_use]
pub fn base_url(snapshot: &Snapshot) -> Option<Url> {
    // NOTE: docs/architecture.md section 25.11; the settings validation admits only an https URL with a host, so a stored value always parses.
    snapshot
        .groups()
        .cdr
        .base_url
        .as_deref()
        .and_then(|url| Url::parse(url).ok())
}

/// Returns the location the CDR adapter reads per call: the base URL of the
/// replica's current settings, `None` while they cannot be served or name
/// none.
pub fn location(cache: Arc<SettingsCache>) -> impl Fn() -> Option<Url> + Send + Sync + 'static {
    // NOTE: docs/architecture.md section 25.11; settings that cannot be served name no CDR, and the settings indicator reports why.
    move || {
        cache
            .current()
            .ok()
            .and_then(|snapshot| base_url(&snapshot))
    }
}

/// Returns the scope ceiling of the token exchange `snapshot` names, `None`
/// while it names none.
#[must_use]
pub fn scope_ceiling(snapshot: &Snapshot) -> Option<ScopeSet> {
    // NOTE: docs/architecture.md section 25.11; the settings validation admits only RFC 6749 §3.3 scope tokens, so a stored ceiling always parses.
    ScopeSet::parse(&snapshot.groups().cdr.scope_ceiling.join(" "))
        .ok()
        .filter(|scope| !scope.is_empty())
}

/// Returns the onward lane of a person's CDR calls over `table`, asking at
/// each exchange for the ceiling of the replica's current settings, and
/// answering [`CeilingUnread`] while they cannot be served.
#[must_use]
pub fn onward(table: &OnwardCdr, cache: Arc<SettingsCache>) -> CdrOnward {
    CdrOnward::new(table.lane.clone(), table.issuer.clone(), move || {
        ceiling(&cache)
    })
}

/// Returns the scope ceiling `cache` serves, `None` while the settings name
/// none.
///
/// # Errors
///
/// Returns [`CeilingUnread`] while the settings cannot be served, so the
/// exchange never reads an unknown ceiling as no ceiling.
fn ceiling(cache: &SettingsCache) -> Result<Option<ScopeSet>, CeilingUnread> {
    cache
        .current()
        .map(|snapshot| scope_ceiling(&snapshot))
        .map_err(|_unserved| CeilingUnread)
}

/// The operational templates a CDR serves, which a restore's replay checks
/// each replayed artefact upload against (`docs/architecture.md` section
/// 25.1, step 2): a `404` is a template the CDR serves no more.
#[derive(Debug)]
pub struct Served<'a, P>(pub &'a P);

impl<P> ServedTemplates for Served<'_, P>
where
    P: CdrPort<Error = CdrError> + Sync,
{
    async fn served(
        &self,
        template_id: &str,
        format: TemplateFormat,
    ) -> Result<Option<Vec<u8>>, Box<dyn std::error::Error + Send + Sync>> {
        let id = match format {
            TemplateFormat::Adl14 => TemplateId::Adl14(template_id.to_owned()),
            TemplateFormat::Adl2 => TemplateId::Adl2(template_id.to_owned()),
        };
        match self.0.template(&id).await {
            Ok(Template::Adl14(text) | Template::Adl2(text)) => Ok(Some(text.into_bytes())),
            Err(error) if error.class() == Some(Refusal::NotFound) => Ok(None),
            Err(error) => Err(Box::new(error)),
        }
    }
}

/// The CDR client acting for the client credentials identity `identity`.
///
/// It calls the CDR the `cdr` setting names, and its token asks for
/// `scopes` when given and for the grant's own scope otherwise
/// (`docs/architecture.md` section 9.5).
///
/// # Errors
///
/// Returns [`ServiceClientError`] when the token source or the client does
/// not build.
pub fn service_cdr(
    identity: &PrivacyCdr,
    settings: &Arc<SettingsCache>,
    scopes: Option<ScopeSet>,
) -> Result<ferrotask_cdr::credentials::ServiceCdr, ServiceClientError> {
    let mut grant = identity.grant.clone();
    if scopes.is_some() {
        grant.scope = scopes;
    }
    let token =
        ferrotask_cdr::credentials::ServiceToken::new(grant).map_err(ServiceClientError::Token)?;
    ferrotask_cdr::credentials::ServiceCdr::new(
        &ferrotask_cdr::adapter::Config::new((*identity.tls).clone()),
        location(Arc::clone(settings)),
        token,
    )
    .map_err(ServiceClientError::Client)
}

/// The templates of what a store still runs, which its service identity
/// reads compositions of.
struct Running(Store);

#[async_trait::async_trait]
impl ReadTemplates for Running {
    async fn templates(
        &self,
    ) -> Result<BTreeSet<String>, Box<dyn std::error::Error + Send + Sync>> {
        Ok(ferrotask_store::poll::read_templates(self.0.pool()).await?)
    }
}

/// The CDR client of the background work of `store` under the client
/// credentials identity `identity`.
///
/// It calls the CDR the `cdr` setting names, and each port call asks for
/// the scope of that call alone (`docs/architecture.md` section 9.5): its
/// stored query or its template, and read on the compositions of the
/// templates `store` still runs.
///
/// # Errors
///
/// Returns [`ServiceClientError`] when the token source or the client does
/// not build.
pub fn background_cdr(
    identity: &PrivacyCdr,
    settings: &Arc<SettingsCache>,
    store: &Store,
) -> Result<ferrotask_cdr::credentials::ServiceCdr, ServiceClientError> {
    ferrotask_cdr::credentials::ServiceCdr::scoped(
        &ferrotask_cdr::adapter::Config::new((*identity.tls).clone()),
        location(Arc::clone(settings)),
        identity.grant.clone(),
        Running(store.clone()),
    )
}

#[cfg(test)]
mod tests {
    use ferrotask_cdr::onward::CeilingUnread;
    use ferrotask_operator_api::settings::schema::Groups;

    use super::ceiling;
    use crate::settings::snapshot::SettingsCache;

    #[tokio::test]
    async fn settings_the_replica_cannot_serve_leave_the_ceiling_unread() {
        let cache = SettingsCache::unread().await;
        assert_eq!(Err(CeilingUnread), ceiling(&cache));
    }

    #[tokio::test]
    async fn served_settings_with_no_ceiling_name_none() {
        let cache = SettingsCache::unread().await;
        cache.serve(Groups::default());
        assert_eq!(Ok(None), ceiling(&cache));
    }

    #[tokio::test]
    async fn served_settings_name_their_ceiling() {
        let cache = SettingsCache::unread().await;
        let mut groups = Groups::default();
        groups.cdr.scope_ceiling = vec!["user/composition-*.r".to_owned()];
        cache.serve(groups);
        let named = ceiling(&cache).unwrap().map(|scope| scope.to_string());
        assert_eq!(Some("user/composition-*.r".to_owned()), named);
    }
}
