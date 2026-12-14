// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation service of the CDS 3.0.0 draft, master10 "The evaluation
//! service": `evaluate` and `get_result` over the modules a deployment
//! serves.
//!
//! [`Service::prepare`] refuses a request by master13's request refusals
//! before it reads the module's data: `R-MODULE`, the module's own checks,
//! and `R-DRAFT` for a composition of `context.draft_compositions` whose
//! `uid` names no composition of the subject's EHR or that is not valid
//! against its template (master06, "The composition being edited"). The
//! [`Prepared`] request then reads the subject's EHR through the caller's
//! CDR port with each draft in place of the version it edits, and
//! evaluates. [`Service::evaluate`] keeps the result in the [`Results`]
//! store under a `uid` it makes when the request sets `record` or the
//! result [`emits`] a card or an action; a transport that answers otherwise, such
//! as the CDS Hooks adapter, composes the same steps. `get_result` answers
//! a result only to a caller whose CDR port reads the subject's EHR, and
//! refuses an unknown `uid` and one the caller may not read with the one
//! code `R-RESULT-UNKNOWN`. [`Decisions`] is the same service as the
//! engine's `DecisionService` port a plan's decision calls go through.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use ferrotask_engine::cdr::{CdrPort, EhrId, Template, TemplateId, VersionUid};
use ferrotask_engine::dispatch::decision::{DecisionService, Evaluated};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use openehr_rm::v1_2::composition::composition::Composition;
use openehr_sdt::flat::convert::submitted_rm_from_flat;
use openehr_sdt::flat::webtemplate::builder::build_web_template;
use openehr_sdt::flat::webtemplate::model::WebTemplate;
use openehr_sdt::rm_instance::validate_composition_typed;
use uuid::Uuid;

use crate::evaluate::request::{Admitted, RequestRefusal, admit};
use crate::evaluate::retrieve::{Ehr, ReadError};
use crate::evaluate::terminology::TerminologyServer;
use crate::evaluate::{Engine, Evaluation, Failure, evaluate_rendering, failed};
use crate::set::LoadedModule;

/// The EHR id an evaluation is made under when its patient has no EHR the
/// reader may see.
///
/// Every input is then absent, so the result names no patient
/// (`docs/architecture.md` section 9.1; FerroTASK's own design).
pub const NO_EHR: &str = "00000000-0000-0000-0000-000000000000";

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
    /// `R-DRAFT`: the composition at this position of
    /// `context.draft_compositions`, from 1, names a composition of another
    /// EHR or is not valid against its template.
    #[error(
        "R-DRAFT: the draft composition {0} is of another EHR or not valid against its template"
    )]
    Draft(usize),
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
            Self::Draft(_) => "R-DRAFT",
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
    /// The CDR failed the access check of `get_result` or a draft check.
    #[error("the CDR did not answer the service's check")]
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

/// Where the service keeps the results it keeps (master10, "Kept results
/// and decision records": as long as the deployment keeps decision records).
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
    /// The data category the module's results are retained under
    /// (`docs/architecture.md` section 8.1, Retention).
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

/// A request the service admitted, its drafts checked, before any data of
/// the module is read.
#[derive(Debug)]
pub struct Prepared<'s> {
    module: &'s Arc<LoadedModule>,
    deployed: &'s Deployed,
    admitted: Admitted,
    engine: Engine,
}

impl<R> Service<R> {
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

    /// Admits `request` by master13's request refusals, the drafts of its
    /// context checked through `cdr`, the caller's port.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Refused`] with the refusal code of master13,
    /// and [`ServiceError::Cdr`] when the CDR does not answer a draft's
    /// check.
    pub async fn prepare<C, E>(
        &self,
        request: EvaluationRequest,
        cdr: &C,
    ) -> Result<Prepared<'_>, ServiceError<C::Error, E>>
    where
        C: CdrPort + Sync,
        E: std::error::Error + 'static,
    {
        let (module, deployed) = self
            .modules
            .get(
                request
                    .module
                    .as_ref()
                    .map(|module| module.value.as_str())
                    .ok_or(Refusal::Module)?,
            )
            .ok_or(Refusal::Module)?;
        let subject = EhrId::new(request.subject.value());
        let admitted = admit(module, request, &deployed.parameters).map_err(Refusal::from)?;
        check_drafts(&subject, drafts(&admitted), cdr).await?;
        Ok(Prepared {
            module,
            deployed,
            admitted,
            engine: Engine {
                // NOTE: docs/architecture.md section 8.4: a decision record's uid is a UUIDv7, which a restore's lost window is read by.
                uid: Uuid::now_v7(),
                name: self.engine.clone(),
                tzdb_version: self.tzdb_version.clone(),
            },
        })
    }
}

impl<R: Results + Sync> Service<R> {
    /// `evaluate(request)`: admits `request`, reads the subject's EHR
    /// through `cdr`, the caller's port, evaluates asking `terminology`,
    /// keeps the result when the request sets `record` or the result
    /// [`emits`] a card or an action, and returns it.
    ///
    /// A CDR that fails a compiled query gives a kept result with status
    /// `failed` and `cdr_failure` (master10, "Status").
    ///
    /// # Errors
    ///
    /// Returns what [`Service::prepare`] returns before any data is read,
    /// and [`ServiceError::Results`] when the result cannot be kept; none
    /// leaves a result.
    pub async fn evaluate<C, T>(
        &self,
        request: EvaluationRequest,
        cdr: &C,
        terminology: &T,
    ) -> Result<Answered, ServiceError<C::Error, R::Error>>
    where
        C: CdrPort + Sync,
        T: TerminologyServer + Sync,
    {
        let record = request.record == Some(true);
        let prepared = self.prepare(request, cdr).await?;
        let result = match prepared.read(cdr).await {
            Ok(ehr) => prepared.evaluate(&ehr, terminology).await.result,
            Err(error) => prepared.failed(&error),
        };
        let kept = record || emits(&result);
        if kept {
            self.results
                .put(&result, &prepared.deployed.data_category)
                .await
                .map_err(ServiceError::Results)?;
        }
        Ok(Answered { result, kept })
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

impl Prepared<'_> {
    /// Returns the module evaluated.
    #[must_use]
    pub fn module(&self) -> &Arc<LoadedModule> {
        self.module
    }

    /// Returns what the deployment serves the module with.
    #[must_use]
    pub fn deployed(&self) -> &Deployed {
        self.deployed
    }

    /// Reads the subject's EHR through `cdr`, nothing for [`NO_EHR`], with
    /// each composition being edited in place of the version it edits
    /// (master06, "The composition being edited").
    ///
    /// # Errors
    ///
    /// Returns the [`ReadError`] of the read.
    pub async fn read<C: CdrPort + Sync>(&self, cdr: &C) -> Result<Ehr, ReadError<C::Error>> {
        let subject = self.admitted.request.subject.value();
        let mut ehr = if subject == NO_EHR {
            Ehr::default()
        } else {
            Ehr::read(self.module, (&EhrId::new(subject), &self.admitted.now), cdr).await?
        };
        for (index, draft) in (1_i32..).zip(drafts(&self.admitted)) {
            ehr.edit(index, draft)?;
        }
        Ok(ehr)
    }

    /// Evaluates the module over `ehr`, asking `terminology`.
    pub async fn evaluate<T: TerminologyServer + Sync>(
        &self,
        ehr: &Ehr,
        terminology: &T,
    ) -> Evaluation {
        evaluate_rendering(self.module, &self.admitted, ehr, terminology, &self.engine).await
    }

    /// The result with status `failed` of a read that failed with `error`.
    #[must_use]
    pub fn failed<E: std::error::Error + 'static>(&self, error: &ReadError<E>) -> EvaluationResult {
        let failure = if error.is_cdr() {
            Failure::Cdr
        } else {
            Failure::Engine
        };
        failed(
            self.module,
            &self.admitted,
            &self.engine,
            failure,
            error.to_string(),
        )
    }
}

/// The compositions being edited that `admitted` carries, in order.
fn drafts(admitted: &Admitted) -> &[Composition] {
    admitted
        .request
        .context
        .as_ref()
        .and_then(|context| context.draft_compositions.as_deref())
        .unwrap_or_default()
}

/// Checks each draft against `R-DRAFT`: a `uid` naming a composition of
/// the EHR `ehr` the CDR answers, and a template it is valid against.
async fn check_drafts<C, R>(
    ehr: &EhrId,
    drafts: &[Composition],
    cdr: &C,
) -> Result<(), ServiceError<C::Error, R>>
where
    C: CdrPort + Sync,
    R: std::error::Error + 'static,
{
    let mut templates: BTreeMap<String, Option<DraftTemplate>> = BTreeMap::new();
    for (position, draft) in drafts.iter().enumerate() {
        let refused = || Refusal::Draft(position.saturating_add(1));
        if let Some(uid) = &draft.uid {
            let read = cdr
                .composition(ehr, &VersionUid::new(uid.value()))
                .await
                .map_err(ServiceError::Cdr)?;
            if read.is_none() {
                return Err(refused().into());
            }
        }
        let id = draft
            .archetype_details
            .as_ref()
            .and_then(|details| details.template_id.as_ref())
            .map(|id| id.value.clone())
            .ok_or_else(refused)?;
        if !templates.contains_key(&id) {
            let served = cdr
                .template(&TemplateId::Adl14(id.clone()))
                .await
                .map_err(ServiceError::Cdr)?;
            templates.insert(id.clone(), DraftTemplate::of(&served));
        }
        let valid = templates
            .get(&id)
            .and_then(Option::as_ref)
            .is_some_and(|template| template.admits(draft));
        if !valid {
            return Err(refused().into());
        }
    }
    Ok(())
}

/// The template a composition being edited is checked against and, in a
/// Simplified Format, built through (ITS-REST 1.1.0 Simplified Formats).
#[derive(Debug)]
pub struct DraftTemplate(Box<WebTemplate>);

/// A FLAT document that builds no composition of its template.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the FLAT document builds no composition of its template")]
pub struct NotFlat;

impl DraftTemplate {
    /// Returns the template of the ADL 1.4 OPT `served`; `None` for an ADL2
    /// OPT or one that builds no Web Template.
    #[must_use]
    pub fn of(served: &Template) -> Option<Self> {
        let Template::Adl14(xml) = served else {
            return None;
        };
        let opt = openehr_its::opt14::from_xml(xml).ok()?;
        build_web_template(&opt).ok().map(|web| Self(Box::new(web)))
    }

    /// Returns the template id.
    #[must_use]
    pub fn template_id(&self) -> &str {
        &self.0.template_id
    }

    /// Whether `composition` is of this template and valid against it.
    #[must_use]
    pub fn admits(&self, composition: &Composition) -> bool {
        let named = composition
            .archetype_details
            .as_ref()
            .and_then(|details| details.template_id.as_ref())
            .is_some_and(|id| id.value == self.0.template_id);
        named && validate_composition_typed(composition, &self.0).is_empty()
    }

    /// Builds the composition of the FLAT document `flat`, `now` the
    /// default of `ctx/time`.
    ///
    /// # Errors
    ///
    /// Returns [`NotFlat`] when the document builds no composition.
    #[expect(
        clippy::disallowed_types,
        reason = "a FLAT document is a JSON object of path to value, the Simplified Formats seam"
    )]
    pub fn build(
        &self,
        flat: &serde_json::Map<String, serde_json::Value>,
        now: &str,
    ) -> Result<Composition, NotFlat> {
        submitted_rm_from_flat(flat, &self.0, now).map_err(|_refused| NotFlat)
    }
}

/// A result `evaluate` answered, and whether it kept it.
#[derive(Debug, Clone)]
pub struct Answered {
    /// The result.
    pub result: EvaluationResult,
    /// Whether the result is kept, `get_result` then answering it by its
    /// `uid`.
    pub kept: bool,
}

/// Whether `result` emits a card or an action, either of which keeps it.
///
/// master10, "Kept results and decision records": the request's `record`
/// keeps it too, and an output acted on without a person is the acting
/// caller's reason to apply.
#[must_use]
pub fn emits(result: &EvaluationResult) -> bool {
    result.cards.as_ref().is_some_and(|cards| !cards.is_empty())
        || result
            .actions
            .as_ref()
            .is_some_and(|actions| !actions.is_empty())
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
            Ok(answered) => Ok(Evaluated::Answered(Box::new(answered.result))),
            Err(ServiceError::Refused(refusal)) => {
                Ok(Evaluated::Refused(refusal.code().to_owned()))
            }
            Err(failure) => Err(failure),
        }
    }
}
