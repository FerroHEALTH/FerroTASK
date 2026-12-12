// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's CDS Service (CDS Hooks 2.0.1; `docs/architecture.md` section
//! 11.2), the CDS Hooks engine of the CDS 3.0.0 draft (master13).
//!
//! `GET {base}/cds-services` lists one service per hook a deployment binds
//! ([`catalog`]). `POST {base}/cds-services/{id}` answers a hook call: the
//! client's JWT checked by [`CdsTrust`] first, the call's user acted for by
//! [`CdsUsers::acting`] under the exchanged token, never under the service
//! identity (section 11.3), the hook's `context.patientId` resolved to an
//! EHR in the `cdr` setting's subject namespace, the deployed module
//! evaluated over that EHR, the result kept as the sealed decision record
//! of its `uid` with every card and suggestion UUID it issued (section
//! 8.4), and the emitted cards rendered by the draft's table in the
//! client's language (master09, section 25.5). Every CDR call records its
//! access naming the CDS client and the hook instance (section 11.5). A
//! failure answers the status of [`mod@answer`], never an empty card list.
//! `POST {base}/cds-services/{id}/feedback` records what users did with the
//! cards a service issued ([`mod@feedback`]).

pub mod answer;
pub mod catalog;
mod feedback;
mod terminology;

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ehds_logging::record::{Acting, Correlation, CorrelationSource};
use ferrohealth_smart::resource::cds_hooks::{CdsClient, CdsRefusal, Endpoint};
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::evaluate::request::admit;
use ferrotask_cds::evaluate::retrieve::{Ehr, ReadError};
use ferrotask_cds::evaluate::{Engine, Evaluation, evaluate_rendering};
use ferrotask_cds::render;
use ferrotask_cds_hooks::discovery::{Service as Listed, Services as Listing};
use ferrotask_cds_hooks::request::HookRequest;
use ferrotask_cds_hooks::response::{Card, Response as Cards};
use ferrotask_engine::cdr::{CdrPort, EhrId, Subject};
use ferrotask_store::decision::{self, NewRecord};
use ferrotask_store::halt::in_force;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::hook::{self, Issued, IssuedCard};
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject::key_for;
use http::HeaderMap;
use http::header::AUTHORIZATION;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use uuid::Uuid;

use crate::audit::AccessLog;
use crate::audit::cdr::Recorder;
use crate::hooks::answer::Failure;
use crate::hooks::catalog::{Catalog, Service};
use crate::hooks::terminology::{Terminologies, Watched};
use crate::settings::snapshot::{SettingsCache, Snapshot};
use crate::smart::cds::CdsTrust;
use crate::smart::user::{Acted, CdsUsers};

/// The EHR id a hook's evaluation is made under when its patient has no
/// EHR the user may see: every input is then absent, so the result names
/// no patient (section 9.1; FerroTASK's own design).
const NO_EHR: &str = "00000000-0000-0000-0000-000000000000";

/// What the CDS Service answers with.
pub struct Hooks {
    trust: Arc<CdsTrust>,
    users: CdsUsers,
    catalog: Arc<dyn Catalog>,
    cdr: ItsRestCdr,
    log: AccessLog,
    settings: Arc<SettingsCache>,
    store: Store,
    lookup: Arc<LookupKeys>,
    kek: Arc<Kek>,
    terminologies: Terminologies,
    limiter: crate::limits::Limiter,
    engine: (String, String),
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks").finish_non_exhaustive()
    }
}

/// What [`Hooks`] is built from.
pub struct Parts {
    /// The client JWT check.
    pub trust: Arc<CdsTrust>,
    /// The user mapping and the exchange.
    pub users: CdsUsers,
    /// The services.
    pub catalog: Arc<dyn Catalog>,
    /// The CDR adapter whose pool and location each user's calls share.
    pub cdr: ItsRestCdr,
    /// Where each CDR call's access is recorded.
    pub log: AccessLog,
    /// The runtime settings.
    pub settings: Arc<SettingsCache>,
    /// The store, as the application role.
    pub store: Store,
    /// The lookup keys a decision record's subject key is found by.
    pub lookup: Arc<LookupKeys>,
    /// The key-encryption key a decision record's subject key is wrapped
    /// with.
    pub kek: Arc<Kek>,
    /// The IANA time zone database version every result names.
    pub tzdb_version: String,
    /// The evaluation concurrency of each CDS client (section 25.6).
    pub limiter: crate::limits::Limiter,
}

impl std::fmt::Debug for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parts").finish_non_exhaustive()
    }
}

impl Hooks {
    /// Returns the CDS Service over `parts`.
    #[must_use]
    pub fn new(parts: Parts) -> Self {
        Self {
            trust: parts.trust,
            users: parts.users,
            catalog: parts.catalog,
            cdr: parts.cdr,
            log: parts.log,
            settings: parts.settings,
            store: parts.store,
            lookup: parts.lookup,
            kek: parts.kek,
            terminologies: Terminologies::default(),
            limiter: parts.limiter,
            engine: (
                format!("ferrotask {}", env!("CARGO_PKG_VERSION")),
                parts.tzdb_version,
            ),
        }
    }
}

/// What `serve` builds the CDS Service from.
#[derive(Clone, Copy)]
pub struct Wiring<'a> {
    /// FerroTASK's public base URL, the base of every endpoint URL a
    /// client's JWT names.
    pub public_url: Option<&'a str>,
    /// The store, as the application role.
    pub store: &'a Store,
    /// The runtime settings.
    pub settings: &'a Arc<SettingsCache>,
    /// The control-plane journal lane the user mapping writes through.
    pub lane: &'a Arc<crate::journal::Lane>,
    /// The CDR identities.
    pub credentials: &'a crate::config::credentials::CredentialsSettings,
    /// The access record lane.
    pub access: Option<&'a AccessLog>,
    /// The key-encryption key.
    pub kek: Option<&'a Arc<Kek>>,
    /// The lookup keys.
    pub lookup: &'a Arc<LookupKeys>,
    /// The keys a `published` decision module's signature verifies under.
    pub module_trust: &'a ferrotask_cds::trust::Keyring,
}

impl std::fmt::Debug for Wiring<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wiring").finish_non_exhaustive()
    }
}

/// Returns the CDS Service's routes as `wiring` allows.
///
/// None, logged, without the token exchange of a person's CDR calls, the
/// service identity whose CDR client they share, the access record lane or
/// the key-encryption key, since no hook call could then be answered for
/// its user (sections 11.3 and 11.5).
pub fn routes(wiring: Wiring<'_>) -> Router {
    let credentials = wiring.credentials;
    let (Some(identity), Some(onward), Some(access), Some(kek)) = (
        credentials.service_cdr.as_ref(),
        credentials.onward.as_ref(),
        wiring.access,
        wiring.kek,
    ) else {
        tracing::warn!(
            "the CDS Service is not served: it needs [credentials.service_cdr], [credentials.onward], [audit] and [keys] kek"
        );
        return Router::new();
    };
    let built = ferrotask_cdr::credentials::ServiceToken::new(identity.grant.clone())
        .ok()
        .and_then(|token| {
            ferrotask_cdr::credentials::ServiceCdr::new(
                &ferrotask_cdr::adapter::Config::new((*identity.tls).clone()),
                crate::cdr::location(Arc::clone(wiring.settings)),
                token,
            )
            .ok()
        });
    let Some(cdr) = built else {
        tracing::error!(
            "the CDS Service's CDR client does not build; the CDS Service is not served"
        );
        return Router::new();
    };
    let onward = crate::cdr::onward(onward, Arc::clone(wiring.settings));
    let mappings = crate::user_mapping::UserMappings::new(
        wiring.store.clone(),
        Arc::clone(wiring.lane),
        Some(onward.clone()),
    );
    let clients: Arc<dyn crate::smart::cds::Clients> = wiring.settings.clone();
    let hooks = Hooks::new(Parts {
        trust: Arc::new(CdsTrust::new(
            wiring.public_url.map(str::to_owned),
            clients,
            Arc::new(crate::smart::cds::StoreReplay::new(wiring.store.clone())),
        )),
        users: CdsUsers::new(mappings, Some(onward)),
        catalog: Arc::new(catalog::StoreCatalog::new(
            wiring.store.clone(),
            wiring.module_trust.clone(),
        )),
        cdr: cdr.into_cdr(),
        log: access.clone(),
        settings: Arc::clone(wiring.settings),
        store: wiring.store.clone(),
        lookup: Arc::clone(wiring.lookup),
        kek: Arc::clone(kek),
        tzdb_version: jiff_tzdb::VERSION.to_owned(),
        limiter: crate::limits::Limiter::new(wiring.settings.clone()),
    });
    router(Arc::new(hooks))
}

/// Returns the CDS Service's routes.
pub fn router(hooks: Arc<Hooks>) -> Router {
    Router::new()
        .route("/cds-services", get(discovery))
        .route("/cds-services/{id}", post(call))
        .route("/cds-services/{id}/feedback", post(feedback))
        .with_state(hooks)
}

/// Returns the bearer JWT of `headers`.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// Checks the JWT of `headers` for `endpoint`.
async fn admitted(
    hooks: &Hooks,
    headers: &HeaderMap,
    endpoint: &Endpoint,
) -> Result<CdsClient, Failure> {
    let token =
        bearer(headers).ok_or_else(|| Failure::Trust(Box::new(CdsRefusal::Malformed.into())))?;
    hooks
        .trust
        .verify(token, endpoint)
        .await
        .map_err(|check| Failure::Trust(Box::new(check)))
}

/// `GET {base}/cds-services`: the services, an empty list when none is
/// deployed (CDS Hooks 2.0.1, Discovery).
async fn discovery(State(hooks): State<Arc<Hooks>>, headers: HeaderMap) -> Response {
    match listing(&hooks, &headers).await {
        Ok(listing) => Json(listing).into_response(),
        Err(failure) => failure.into_response(),
    }
}

async fn listing(hooks: &Hooks, headers: &HeaderMap) -> Result<Listing, Failure> {
    admitted(hooks, headers, &Endpoint::Discovery).await?;
    let services = hooks
        .catalog
        .services()
        .await
        .map_err(|error| Failure::Store(Box::new(error)))?;
    Ok(Listing {
        services: services
            .iter()
            .map(|service| Listed {
                hook: service.binding.hook.clone(),
                title: service.binding.title.clone(),
                description: service.binding.description.clone(),
                id: service.binding.id.clone(),
                usage_requirements: None,
            })
            .collect(),
    })
}

/// `POST {base}/cds-services/{id}`: a hook call (CDS Hooks 2.0.1, Calling a
/// CDS Service).
async fn call(
    State(hooks): State<Arc<Hooks>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match answer(&hooks, &id, &headers, &body).await {
        Ok(cards) => Json(Cards { cards }).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// `POST {base}/cds-services/{id}/feedback`: the outcomes of the cards the
/// service issued (CDS Hooks 2.0.1, Feedback). Every item recorded answers
/// `200`; a refused item answers `400` naming how many were refused, the
/// others recorded (FerroTASK's own design).
async fn feedback(
    State(hooks): State<Arc<Hooks>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let recorded = async {
        let client = admitted(&hooks, &headers, &Endpoint::Feedback(id.clone())).await?;
        let (refused, sent) = feedback::record(&hooks, &id, client.issuer(), &body).await?;
        if refused == 0 {
            Ok(())
        } else {
            Err(Failure::Malformed(format!(
                "{refused} of {sent} feedback items are refused"
            )))
        }
    };
    match recorded.await {
        Ok(()) => http::StatusCode::OK.into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// The cards of one hook call.
async fn answer(
    hooks: &Hooks,
    id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Vec<Card>, Failure> {
    let client = admitted(hooks, headers, &Endpoint::Service(id.to_owned())).await?;
    let request: HookRequest =
        serde_json::from_slice(body).map_err(|error| Failure::Malformed(error.to_string()))?;
    let service = service(hooks, id, &request.hook).await?;
    halted(hooks, &service).await?;
    // NOTE: docs/architecture.md section 25.6: the client's permit is held until its cards are answered.
    let _permit = hooks
        .limiter
        .admit(crate::limits::Client::Cds(client.issuer().to_owned()))
        .map_err(|_busy| Failure::Busy)?;
    let snapshot = hooks
        .settings
        .current()
        .map_err(|error| Failure::Store(Box::new(error)))?;
    let lifetime =
        std::time::Duration::from_secs(u64::from(snapshot.groups().cdr.assertion_lifetime_seconds));
    let user = hooks
        .users
        .acting(
            client.issuer(),
            request.context.user_id.as_deref(),
            lifetime,
        )
        .await
        .map_err(|refusal| Failure::User(Box::new(refusal)))?;
    let call = Call {
        hooks,
        client: &client,
        request: &request,
        service: &service,
        snapshot: &snapshot,
        user: &user,
    };
    call.answer().await
}

/// Returns the service `id` names, bound to `hook`.
async fn service(hooks: &Hooks, id: &str, hook: &str) -> Result<Service, Failure> {
    let services = hooks
        .catalog
        .services()
        .await
        .map_err(|error| Failure::Store(Box::new(error)))?;
    let mut named = services
        .iter()
        .filter(|service| service.binding.id == id)
        .peekable();
    if named.peek().is_none() {
        return Err(Failure::UnknownService);
    }
    named
        .find(|service| service.binding.hook == hook)
        .cloned()
        .ok_or_else(|| Failure::Malformed(format!("the service is not bound to the hook `{hook}`")))
}

/// Refuses a call to a halted artefact, or under the global halt (section
/// 25.10).
async fn halted(hooks: &Hooks, service: &Service) -> Result<(), Failure> {
    let mut conn = hooks
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| Failure::Store(Box::new(error)))?;
    let halts = in_force(&mut conn)
        .await
        .map_err(|error| Failure::Store(Box::new(error)))?;
    if halts.all() || halts.halts(&service.artefact_hash()) {
        return Err(Failure::Halted);
    }
    Ok(())
}

/// One admitted hook call, its user acted for.
struct Call<'a> {
    hooks: &'a Hooks,
    client: &'a CdsClient,
    request: &'a HookRequest,
    service: &'a Service,
    snapshot: &'a Snapshot,
    user: &'a Acted,
}

impl Call<'_> {
    async fn answer(&self) -> Result<Vec<Card>, Failure> {
        let cdr = self.cdr();
        let patient =
            self.request.context.patient_id.as_deref().ok_or_else(|| {
                Failure::Malformed("the hook names no context.patientId".to_owned())
            })?;
        let namespace = self
            .snapshot
            .groups()
            .cdr
            .subject_namespace
            .as_deref()
            .ok_or(Failure::Unconfigured("cdr.subject_namespace"))?;
        // NOTE: docs/architecture.md section 9.1: a CDR 404 for the patient is absence, so a patient with no EHR and one the user may not see evaluate alike.
        let ehr = cdr
            .ehr_of(&Subject::new(patient, namespace))
            .await
            .map_err(|error| Failure::Cdr(Box::new(error)))?;
        let evaluation = self.evaluate(&cdr, ehr.as_ref()).await?;
        let language = render::language(
            &self.service.module,
            self.languages().iter().map(String::as_str),
        );
        let cards = render::cards(
            &self.service.module,
            &evaluation.result,
            &evaluation.placeholders,
            &language,
        )
        .map_err(|error| Failure::Engine(error.to_string()))?;
        self.keep(&evaluation.result, &cards).await?;
        Ok(cards)
    }

    /// The CDR port of the call: the user's exchanged token, each call
    /// recorded naming the CDS client and the hook instance.
    fn cdr(&self) -> crate::audit::cdr::Recorded<ItsRestCdr> {
        let mut accessor = crate::audit::person(&self.user.subject, Vec::new(), None);
        accessor.client_id = Some(self.client.issuer().to_owned());
        accessor.acting = Some(Acting::Delegated);
        // NOTE: docs/architecture.md section 11.5: the hook instance is read from the body the client's JWT does not sign, so nobody attests it.
        let correlation = Correlation {
            value: self.request.hook_instance.clone(),
            source: CorrelationSource::Header,
        };
        Recorder::new(
            self.hooks.log.clone(),
            accessor,
            crate::cdr::location(Arc::clone(&self.hooks.settings)),
        )
        .with_correlation(correlation)
        .wrap(self.hooks.cdr.acting_for(self.user.identity.clone()))
    }

    /// The rendering languages in order: the client's, then the
    /// deployment's default (section 25.5).
    fn languages(&self) -> Vec<String> {
        let groups = self.snapshot.groups();
        groups
            .cds_clients
            .iter()
            .find(|trusted| trusted.iss == self.client.issuer())
            .and_then(|trusted| trusted.language.clone())
            .into_iter()
            .chain(groups.locale.default_language.clone())
            .collect()
    }

    /// Evaluates the service's module over `ehr`, or over no data when the
    /// patient has none the user may see.
    async fn evaluate<C>(&self, cdr: &C, ehr: Option<&EhrId>) -> Result<Evaluation, Failure>
    where
        C: CdrPort<Error = ferrotask_cdr::error::CdrError> + Sync,
    {
        let module = &self.service.module;
        let zone_name = self
            .snapshot
            .groups()
            .locale
            .time_zone
            .clone()
            .ok_or(Failure::Unconfigured("locale.time_zone"))?;
        let zone = jiff::tz::TimeZone::get(&zone_name)
            .map_err(|_unread| Failure::Unconfigured("locale.time_zone"))?;
        let now = jiff::Timestamp::now().to_zoned_datetime(zone);
        let instant = Iso8601DateTime {
            value: now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        };
        let subject = ehr.map_or(NO_EHR, EhrId::as_str);
        let request = EvaluationRequest {
            module: module.module().id.clone(),
            subject: HierObjectId::new(subject)
                .map_err(|_unread| Failure::Engine("the EHR id is no object id".to_owned()))?,
            requested_time: instant.clone(),
            instant,
            time_zone: zone_name,
            inputs: None,
            parameters: None,
            clinical_use: true,
            requested_by: self.user.subject.clone(),
            request_id: Some(self.request.hook_instance.clone()),
        };
        let admitted = admit(module, request, &self.service.parameters)
            .map_err(|refusal| Failure::Engine(refusal.code().to_owned()))?;
        let read = match ehr {
            None => Ehr::new(),
            Some(ehr) => match Ehr::read(module, ehr, cdr).await {
                Ok(read) => read,
                Err(ReadError::Cdr { source, .. })
                    if source.status() == Some(http::StatusCode::NOT_FOUND) =>
                {
                    Ehr::new()
                }
                Err(ReadError::Cdr { source, .. }) => return Err(Failure::Cdr(Box::new(source))),
                Err(other) => return Err(Failure::Engine(other.to_string())),
            },
        };
        let terminology = self.hooks.terminologies.current(self.snapshot);
        let watched = Watched::new(terminology.as_ref());
        // NOTE: docs/architecture.md section 8.4: a decision record's uid is a UUIDv7, which a restore's lost window is read by.
        let engine = Engine {
            uid: Uuid::now_v7(),
            name: self.hooks.engine.0.clone(),
            tzdb_version: self.hooks.engine.1.clone(),
        };
        let evaluation = evaluate_rendering(module, &admitted, &read, &watched, &engine).await;
        if evaluation.result.status == EvaluationStatus::Failed {
            return Err(match watched.failed() {
                Some(outage) => Failure::Terminology { outage },
                None => Failure::Engine("the evaluation failed".to_owned()),
            });
        }
        Ok(evaluation)
    }

    /// Keeps `result` as the sealed decision record of its `uid`, with
    /// every card and suggestion UUID the call issued, in one transaction
    /// (section 8.4).
    async fn keep(&self, result: &EvaluationResult, cards: &[Card]) -> Result<(), Failure> {
        let store = |error: Box<dyn std::error::Error + Send + Sync>| Failure::Store(error);
        let uid = Uuid::parse_str(result.uid.value())
            .map_err(|_unread| Failure::Engine("the result uid is no UUID".to_owned()))?;
        let body = crate::evaluation::canonical(result).map_err(|error| store(Box::new(error)))?;
        let pool = self.hooks.store.pool();
        let subject = key_for(
            pool,
            result.subject.value(),
            &self.hooks.lookup,
            &self.hooks.kek,
        )
        .await
        .map_err(|error| store(Box::new(error)))?;
        let issued: Vec<IssuedCard> = cards
            .iter()
            .zip(result.cards.iter().flatten())
            .map(|(card, emitted)| IssuedCard {
                uuid: card.uuid,
                name: emitted.name.clone(),
                suggestions: suggestions(&self.service.module, &emitted.name, card),
            })
            .collect();
        let mut tx = pool.begin().await.map_err(|error| store(Box::new(error)))?;
        decision::write(
            &mut tx,
            &subject,
            &NewRecord {
                uid,
                artefact_kind: ArtefactKind::Cds,
                data_category: &self.service.data_category,
                body: &body,
            },
        )
        .await
        .map_err(|error| store(Box::new(error)))?;
        hook::record(
            &mut tx,
            &Issued {
                decision_uid: uid,
                artefact_hash: &self.service.artefact_hash(),
                service_id: &self.service.binding.id,
                client_iss: self.client.issuer(),
                hook_instance: &self.request.hook_instance,
                cdr_subject: &self.user.subject,
                cards: &issued,
            },
        )
        .await
        .map_err(|error| store(Box::new(error)))?;
        tx.commit().await.map_err(|error| store(Box::new(error)))?;
        Ok(())
    }
}

/// The UUID and name of each suggestion of the card `name` rendered as
/// `card`, in the module's order.
fn suggestions(
    module: &ferrotask_cds::set::LoadedModule,
    name: &str,
    card: &Card,
) -> Vec<(Uuid, String)> {
    module
        .module()
        .cards
        .iter()
        .flatten()
        .find(|definition| definition.name == name)
        .and_then(|definition| definition.suggestions.as_ref())
        .into_iter()
        .flatten()
        .zip(&card.suggestions)
        .map(|(definition, rendered)| (rendered.uuid, definition.name.clone()))
        .collect()
}
