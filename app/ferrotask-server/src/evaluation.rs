// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS evaluation service of the CDS 3.0.0 draft, master10 "The
//! evaluation service": `evaluate` and `get_result` over the modules a
//! deployment serves.
//!
//! `evaluate` refuses a request by master13's request refusals before it
//! reads any data, reads the subject's EHR through the caller's CDR port,
//! evaluates with `ferrotask_cds::evaluate`, and keeps the result in the
//! [`Results`] store under a `uid` it makes. `get_result` answers a result
//! only to a caller whose CDR port reads the subject's EHR, and refuses an
//! unknown `uid` and one the caller may not read with the one code
//! `R-RESULT-UNKNOWN`. The transport is the engine's (master10), so this is
//! the service the REST API calls, and [`Decisions`] is the same service as
//! the engine's `DecisionService` port a plan's decision calls go through.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use ferrotask_cds::canonical::{NotCanonicalisable, jcs_data};
use ferrotask_cds::evaluate::request::{RequestRefusal, admit};
use ferrotask_cds::evaluate::retrieve::Ehr;
use ferrotask_cds::evaluate::terminology::TerminologyServer;
use ferrotask_cds::evaluate::{Engine, Failure, evaluate, failed};
use ferrotask_cds::set::LoadedModule;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::dispatch::decision::{DecisionService, Evaluated};
use ferrotask_store::decision::{self, DecisionError, NewRecord};
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::subject::{SubjectError, key_for};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use sqlx::PgPool;
use uuid::Uuid;

/// A refusal of master13's request refusals, which creates no result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// `R-MODULE`: the request names no module the deployment serves by
    /// its complete identifier.
    #[error("R-MODULE: no loaded module has that complete identifier")]
    Module,
    /// A refusal the module's checks of the request decide.
    #[error(transparent)]
    Request(#[from] RequestRefusal),
    /// `R-RESULT-UNKNOWN`: `get_result` names a `uid` the engine does not
    /// hold or the caller may not read, the same code for both.
    #[error("R-RESULT-UNKNOWN: no result the caller may read has that uid")]
    ResultUnknown,
}

impl Refusal {
    /// Returns the refusal code of master13.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Module => "R-MODULE",
            Self::Request(refusal) => refusal.code(),
            Self::ResultUnknown => "R-RESULT-UNKNOWN",
        }
    }
}

/// Why a call of the service gave no answer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceError<C: std::error::Error + 'static, R: std::error::Error + 'static> {
    /// The request was refused.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The CDR failed the access check of `get_result`.
    #[error("the CDR did not answer whether the caller reads the subject's EHR")]
    Cdr(#[source] C),
    /// The result store failed.
    #[error("the evaluation result store failed")]
    Results(#[source] R),
}

impl<C: std::error::Error + 'static, R: std::error::Error + 'static> ServiceError<C, R> {
    /// Returns the refusal, when the request was refused.
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Self::Refused(refusal) => Some(refusal),
            Self::Cdr(_) | Self::Results(_) => None,
        }
    }
}

/// Where the service keeps every result it created (master10: "for as long
/// as the deployment keeps decision records").
pub trait Results {
    /// A store call that failed.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Keeps `result` under its `uid`, with the data category its retention
    /// follows.
    fn put(
        &self,
        result: &EvaluationResult,
        data_category: &str,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Returns the result kept under `uid`, `None` when none is kept.
    fn get(
        &self,
        uid: Uuid,
    ) -> impl Future<Output = Result<Option<EvaluationResult>, Self::Error>> + Send;
}

/// What a deployment serves a module with.
#[derive(Debug, Clone)]
pub struct Deployed {
    /// The deployed parameter values, which a request's own override.
    pub parameters: BTreeMap<String, String>,
    /// The data category the module's results are retained under (section
    /// 8.1, Retention).
    pub data_category: String,
}

/// The evaluation service over the modules a deployment serves.
#[derive(Debug)]
pub struct Service<R> {
    modules: BTreeMap<String, (Arc<LoadedModule>, Deployed)>,
    results: R,
    engine: String,
    tzdb_version: String,
}

impl<R: Results + Sync> Service<R> {
    /// Returns a service serving no module, keeping its results in
    /// `results`, that names itself `engine` with the tz database version
    /// `tzdb_version` in every result.
    #[must_use]
    pub fn new(results: R, engine: impl Into<String>, tzdb_version: impl Into<String>) -> Self {
        Self {
            modules: BTreeMap::new(),
            results,
            engine: engine.into(),
            tzdb_version: tzdb_version.into(),
        }
    }

    /// Serves `module` under its complete identifier with `deployed`.
    pub fn serve(&mut self, module: Arc<LoadedModule>, deployed: Deployed) {
        self.modules
            .insert(module.module().id.value.clone(), (module, deployed));
    }

    /// Returns the result store.
    #[must_use]
    pub fn results(&self) -> &R {
        &self.results
    }

    /// `evaluate(request)`: admits `request`, reads the subject's EHR
    /// through `cdr`, the caller's port, evaluates asking `terminology`, and
    /// returns the `uid` of the result it kept.
    ///
    /// A CDR that fails a compiled query gives a kept result with status
    /// `failed` and `cdr_failure` (master10, "Status").
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Refused`] with the refusal code of master13
    /// before any data is read, and [`ServiceError::Results`] when the
    /// result cannot be kept; neither leaves a result.
    pub async fn evaluate<C, T>(
        &self,
        request: EvaluationRequest,
        cdr: &C,
        terminology: &T,
    ) -> Result<HierObjectId, ServiceError<C::Error, R::Error>>
    where
        C: CdrPort + Sync,
        T: TerminologyServer + Sync,
    {
        let (module, deployed) = self
            .modules
            .get(&request.module.value)
            .ok_or(Refusal::Module)?;
        let subject = EhrId::new(request.subject.value());
        let admitted = admit(module, request, &deployed.parameters).map_err(Refusal::from)?;
        let engine = Engine {
            // NOTE: docs/architecture.md section 8.4: a decision record's uid is a UUIDv7, which a restore's lost window is read by.
            uid: Uuid::now_v7(),
            name: self.engine.clone(),
            tzdb_version: self.tzdb_version.clone(),
        };
        let result = match Ehr::read(module, &subject, cdr).await {
            Ok(ehr) => evaluate(module, &admitted, &ehr, terminology, &engine).await,
            Err(error) => {
                let failure = if error.is_cdr() {
                    Failure::Cdr
                } else {
                    Failure::Engine
                };
                failed(module, &admitted, &engine, failure, error.to_string())
            }
        };
        self.results
            .put(&result, &deployed.data_category)
            .await
            .map_err(ServiceError::Results)?;
        Ok(result.uid)
    }

    /// `get_result(uid)`: returns the result kept under `uid` to a caller
    /// whose CDR port `cdr` reads the result's subject's EHR.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal::ResultUnknown`] for a `uid` no result is kept
    /// under and for one the caller may not read alike,
    /// [`ServiceError::Cdr`] when the CDR does not answer the access check
    /// and [`ServiceError::Results`] when the store fails.
    pub async fn get_result<C>(
        &self,
        uid: &HierObjectId,
        cdr: &C,
    ) -> Result<EvaluationResult, ServiceError<C::Error, R::Error>>
    where
        C: CdrPort + Sync,
    {
        // NOTE: a uid that is no UUID names no result the engine made (master10 EVALUATION_RESULT.uid).
        let Ok(key) = Uuid::parse_str(uid.value()) else {
            return Err(Refusal::ResultUnknown.into());
        };
        let result = self
            .results
            .get(key)
            .await
            .map_err(ServiceError::Results)?
            .ok_or(Refusal::ResultUnknown)?;
        let readable = cdr
            .reads_ehr(&EhrId::new(result.subject.value()))
            .await
            .map_err(ServiceError::Cdr)?;
        if readable {
            Ok(result)
        } else {
            Err(Refusal::ResultUnknown.into())
        }
    }
}

/// A result store call that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// The subject's key could not be made or read.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The decision record could not be written or read.
    #[error(transparent)]
    Decision(#[from] DecisionError),
    /// A statement or the transaction failed.
    #[error("the evaluation result transaction failed")]
    Store(#[from] sqlx::Error),
    /// The result does not serialise, or a kept body does not read as one.
    #[error("the evaluation result does not read as its JSON form")]
    Json(#[from] serde_json::Error),
    /// The result holds a number RFC 8785 has no form for.
    #[error(transparent)]
    NotCanonical(#[from] NotCanonicalisable),
}

/// Returns the RFC 8785 bytes of `result`, the canonical JSON a decision
/// record body is (section 8.4).
#[expect(
    clippy::disallowed_types,
    reason = "a result's JSON form is the seam its canonical bytes are taken over"
)]
pub(crate) fn canonical(result: &EvaluationResult) -> Result<Vec<u8>, StoreError> {
    let value: serde_json::Value = serde_json::to_value(result)?;
    Ok(jcs_data(&value)?)
}

/// The execution store as the result store.
///
/// Each result is the decision record of its `uid`, sealed under the
/// subject's EHR key (`docs/architecture.md` sections 8.4 and 8.5), so it
/// lives as long as decision records and an erasure shreds it with the key.
pub struct StoreResults {
    pool: PgPool,
    lookup: Arc<LookupKeys>,
    kek: Arc<Kek>,
}

impl std::fmt::Debug for StoreResults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreResults").finish_non_exhaustive()
    }
}

impl StoreResults {
    /// Returns the store over the application role's `pool`, with the
    /// lookup keys and the key-encryption key that make and open subject
    /// keys.
    #[must_use]
    pub fn new(pool: PgPool, lookup: LookupKeys, kek: Kek) -> Self {
        Self::shared(pool, Arc::new(lookup), Arc::new(kek))
    }

    /// Returns the store as [`StoreResults::new`] does, over keys a caller
    /// holds shared.
    #[must_use]
    pub fn shared(pool: PgPool, lookup: Arc<LookupKeys>, kek: Arc<Kek>) -> Self {
        Self { pool, lookup, kek }
    }
}

impl Results for StoreResults {
    type Error = StoreError;

    async fn put(&self, result: &EvaluationResult, data_category: &str) -> Result<(), StoreError> {
        let uid = Uuid::parse_str(result.uid.value()).map_err(|_unread| {
            StoreError::Json(serde::de::Error::custom("the result uid is no UUID"))
        })?;
        let body = canonical(result)?;
        let subject = key_for(&self.pool, result.subject.value(), &self.lookup, &self.kek).await?;
        let mut tx = self.pool.begin().await?;
        decision::write(
            &mut tx,
            &subject,
            &NewRecord {
                uid,
                artefact_kind: ArtefactKind::Cds,
                data_category,
                body: &body,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn get(&self, uid: Uuid) -> Result<Option<EvaluationResult>, StoreError> {
        match decision::open(&self.pool, uid, &self.kek).await? {
            Some(body) => Ok(Some(serde_json::from_slice(&body)?)),
            None => Ok(None),
        }
    }
}

/// The evaluation service as the `DECISION_SERVICE` a running plan's
/// decision calls go through.
///
/// PROC 2.0.0 draft, "Decision calls", "Evaluation": each request is
/// evaluated through `cdr`, the engine's own reading identity, asking
/// `terminology`.
pub struct Decisions<'a, R, C, T> {
    service: &'a Service<R>,
    cdr: &'a C,
    terminology: &'a T,
}

impl<R, C, T> std::fmt::Debug for Decisions<'_, R, C, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decisions").finish_non_exhaustive()
    }
}

impl<'a, R, C, T> Decisions<'a, R, C, T> {
    /// Returns the port over `service`, reading through `cdr` and asking
    /// `terminology`.
    #[must_use]
    pub fn new(service: &'a Service<R>, cdr: &'a C, terminology: &'a T) -> Self {
        Self {
            service,
            cdr,
            terminology,
        }
    }
}

impl<R, C, T> DecisionService for Decisions<'_, R, C, T>
where
    R: Results + Sync,
    C: CdrPort + Sync,
    T: TerminologyServer + Sync,
{
    type Error = ServiceError<C::Error, R::Error>;

    async fn evaluate(&self, request: &EvaluationRequest) -> Result<Evaluated, Self::Error> {
        match self
            .service
            .evaluate(request.clone(), self.cdr, self.terminology)
            .await
        {
            Ok(uid) => Ok(Evaluated::Created(uid)),
            Err(ServiceError::Refused(refusal)) => {
                Ok(Evaluated::Refused(refusal.code().to_owned()))
            }
            Err(failure) => Err(failure),
        }
    }

    async fn get_result(&self, uid: &HierObjectId) -> Result<EvaluationResult, Self::Error> {
        self.service.get_result(uid, self.cdr).await
    }
}
