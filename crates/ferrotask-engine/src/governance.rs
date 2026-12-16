// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The records of the FerroHEALTH governance profile.
//!
//! The profile (`docs/governance/ferrohealth_governance_profile.adoc`) is
//! FerroTASK's own policy over the drafts' hooks: the automation grant that fills the CDS
//! hook "an authorisation of the implementation covers the output", its
//! refusal codes, the trigger bindings and service descriptors of a
//! deployment, and a data subject's contest of an unattended act.
//!
//! Each class is a plain typed struct whose JSON form is the profile's
//! class table with its `_type`; no part is generated.

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_cds::draft::cds_3_0::result::trigger_kind::TriggerKind;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};

use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;

use crate::automation::unattended::{self, Act, Authorisation, CoreRefusal, Module, bound};
use crate::condition::context::{PlanContext, PlanContextError};
use crate::condition::values::ContextValues;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

/// The grounds of GDPR Art 22(2) (profile, `ART22_GROUND`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Art22Ground {
    /// Art 22(2)(a), necessary for a contract.
    Contract,
    /// Art 22(2)(b), authorised by Union or Member State law.
    Law,
    /// Art 22(2)(c), the data subject's explicit consent.
    ExplicitConsent,
}

impl Art22Ground {
    /// Returns the ground as the profile spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Contract => "contract",
            Self::Law => "law",
            Self::ExplicitConsent => "explicit_consent",
        }
    }
}

/// The GDPR Art 9(2) grounds Art 22(4) admits (profile, `ART9_GROUND`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Art9Ground {
    /// Art 9(2)(a).
    ExplicitConsent,
    /// Art 9(2)(g).
    SubstantialPublicInterest,
}

impl Art9Ground {
    /// Returns the ground as the profile spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExplicitConsent => "explicit_consent",
            Self::SubstantialPublicInterest => "substantial_public_interest",
        }
    }
}

/// A deployment's recorded permission for named `score` outputs of one
/// module version to act without a person (profile, `AUTOMATION_GRANT`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_type", rename = "AUTOMATION_GRANT")]
pub struct AutomationGrant {
    /// The grant's identifier.
    pub uid: HierObjectId,
    /// The complete identifier of the module version.
    pub module: ModuleId,
    /// The module's content digest.
    pub module_digest: ContentDigest,
    /// The digest of every operational template pin of the module.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_digests: Vec<ContentDigest>,
    /// The names of the outputs covered, each of class `score`.
    pub outputs: Vec<String>,
    /// The identity of the approving person.
    pub approver: String,
    /// When the grant was approved.
    pub approved: Iso8601DateTime,
    /// The approver's reason.
    pub reason: String,
    /// The GDPR Art 22(2) ground.
    pub art22_ground: Art22Ground,
    /// The GDPR Art 9(2) ground that Art 22(4) requires.
    pub art9_ground: Art9Ground,
    /// A reference to the controller's suitable measures.
    pub measures_reference: String,
    /// A reference to the controller's Art 35 assessment.
    pub impact_assessment_reference: String,
    /// When the grant was withdrawn; absent while it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<Iso8601DateTime>,
}

impl AutomationGrant {
    /// Returns the grant as the CDS core's authorisation of the
    /// implementation.
    #[must_use]
    pub fn authorisation(&self) -> Authorisation<'_> {
        Authorisation {
            outputs: &self.outputs,
            module: &self.module,
            module_digest: &self.module_digest,
            template_digests: &self.template_digests,
        }
    }

    /// Whether the grant records its basis and an approver who is none of
    /// `authors` and not `deployer`.
    fn based(&self, authors: &[String], deployer: Option<&str>) -> bool {
        let approver = self.approver.trim();
        !approver.is_empty()
            && !self.measures_reference.trim().is_empty()
            && !self.impact_assessment_reference.trim().is_empty()
            && !authors.iter().any(|author| author.trim() == approver)
            && deployer.is_none_or(|deployer| deployer.trim() != approver)
    }
}

/// A refinement of the CDS core code `A-NOT-AUTHORISED` (profile,
/// "Automation refusal codes").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
pub enum GrantRefusal {
    /// `A-NO-GRANT`: no grant held by the deployment names the output.
    #[error("A-NO-GRANT: no grant names the output")]
    NoGrant,
    /// `A-GRANT-BINDING`: the grant is bound to another module or template.
    #[error("A-GRANT-BINDING: the grant is bound to another module or template")]
    GrantBinding,
    /// `A-GRANT-WITHDRAWN`: the grant is withdrawn.
    #[error("A-GRANT-WITHDRAWN: the grant is withdrawn")]
    GrantWithdrawn,
    /// `A-GRANT-BASIS`: the grant lacks its basis, or its approver is an
    /// author or the deployer.
    #[error("A-GRANT-BASIS: the grant lacks its basis or its approver is not independent")]
    GrantBasis,
}

impl GrantRefusal {
    /// Returns the profile's refusal code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoGrant => "A-NO-GRANT",
            Self::GrantBinding => "A-GRANT-BINDING",
            Self::GrantWithdrawn => "A-GRANT-WITHDRAWN",
            Self::GrantBasis => "A-GRANT-BASIS",
        }
    }
}

/// Returns the grants of `grants` that authorise `output` of `module`: in
/// force, bound to the module as loaded and with their basis, approved by
/// none of `authors` and not `deployer`.
///
/// # Errors
///
/// Returns the most specific [`GrantRefusal`] any grant naming the output
/// reached when none authorises it.
pub fn in_force<'g>(
    grants: &'g [AutomationGrant],
    module: &Module<'_>,
    (authors, deployer): (&[String], Option<&str>),
    output: &str,
) -> Result<Vec<&'g AutomationGrant>, GrantRefusal> {
    let mut furthest = GrantRefusal::NoGrant;
    let mut held = Vec::new();
    for grant in grants
        .iter()
        .filter(|grant| grant.outputs.iter().any(|name| name == output))
    {
        let reached = if !bound(&grant.authorisation(), module) {
            GrantRefusal::GrantBinding
        } else if grant.withdrawn.is_some() {
            GrantRefusal::GrantWithdrawn
        } else if !grant.based(authors, deployer) {
            GrantRefusal::GrantBasis
        } else {
            held.push(grant);
            continue;
        };
        furthest = furthest.max(reached);
    }
    if held.is_empty() {
        Err(furthest)
    } else {
        Ok(held)
    }
}

/// An automation refusal as FerroTASK records it: a CDS core code, or the
/// profile's refinement of `A-NOT-AUTHORISED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// A core code other than `A-NOT-AUTHORISED`.
    #[error(transparent)]
    Core(CoreRefusal),
    /// The grant refinement of `A-NOT-AUTHORISED`.
    #[error(transparent)]
    Grant(GrantRefusal),
}

impl Refusal {
    /// Returns the most specific code that applies.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Core(core) => core.code(),
            Self::Grant(grant) => grant.code(),
        }
    }

    /// Returns the CDS core code the refusal is or refines.
    #[must_use]
    pub const fn core(self) -> CoreRefusal {
        match self {
            Self::Core(core) => core,
            Self::Grant(_) => CoreRefusal::NotAuthorised,
        }
    }
}

/// Judges whether `act` may run without a person under the deployment's
/// ceiling `ceiling` and `grants`, the approver independent of `authors`
/// and `deployer`, returning the grant it runs under.
///
/// # Errors
///
/// Returns the first refusal in master13's order, with `A-NOT-AUTHORISED`
/// refined by the profile.
pub fn judge<'g>(
    grants: &'g [AutomationGrant],
    module: &Module<'_>,
    independence: (&[String], Option<&str>),
    ceiling: Option<&AutomationCeiling>,
    act: &Act<'_>,
) -> Result<&'g AutomationGrant, Refusal> {
    let held = in_force(grants, module, independence, act.output);
    let candidates = held.as_deref().unwrap_or_default();
    let authorisations: Vec<Authorisation<'_>> = candidates
        .iter()
        .map(|grant| grant.authorisation())
        .collect();
    match unattended::judge(module, ceiling, &authorisations, act) {
        Ok(found) => authorisations
            .iter()
            .position(|candidate| std::ptr::eq(candidate, found))
            .and_then(|index| candidates.get(index).copied())
            .ok_or(Refusal::Core(CoreRefusal::NotAuthorised)),
        Err(CoreRefusal::NotAuthorised) => Err(match held {
            Err(refined) => Refusal::Grant(refined),
            // NOTE: no specification governs this: our own design; a grant in force that the core rejects is reported as bound elsewhere.
            Ok(_) => Refusal::Grant(GrantRefusal::GrantBinding),
        }),
        Err(core) => Err(Refusal::Core(core)),
    }
}

/// The `_type` of a [`Deployment`], the one value its class name allows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeploymentType {
    /// `DEPLOYMENT`.
    #[default]
    #[serde(rename = "DEPLOYMENT")]
    Deployment,
}

/// A decision module or a work plan definition bound for use, versioned by
/// the engine (profile, `DEPLOYMENT`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deployment {
    /// The class name, `DEPLOYMENT`.
    #[serde(rename = "_type")]
    pub r#type: DeploymentType,
    /// The complete identifier of the definition deployed.
    pub definition: String,
    /// Parameter values for every evaluation or execution, each in the
    /// canonical JSON of its type.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<NamedValue>,
    /// For a module: the deployment's ceiling; absent, `proposal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_ceiling: Option<AutomationCeiling>,
    /// For a module: the triggers the deployment serves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<TriggerBinding>,
    /// For a module: the default language of card text, ISO 639-1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The category of electronic health data its results are retained as.
    pub data_category: TerminologyCode,
    /// Who deployed; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployed_by: Option<String>,
    /// When the version was written; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployed_time: Option<Iso8601DateTime>,
}

impl Deployment {
    /// Returns a deployment of `definition` whose results are retained as
    /// `data_category`, with no other member set.
    #[must_use]
    pub fn new(definition: impl Into<String>, data_category: TerminologyCode) -> Self {
        Self {
            r#type: DeploymentType::Deployment,
            definition: definition.into(),
            parameters: Vec::new(),
            automation_ceiling: None,
            triggers: Vec::new(),
            language: None,
            data_category,
            deployed_by: None,
            deployed_time: None,
        }
    }

    /// Returns the JSON pointer of every member set that applies only to a
    /// decision module, each refused on a work plan's deployment (profile,
    /// `L-DEPLOYMENT-MEMBER`).
    #[must_use]
    pub fn module_members(&self) -> Vec<&'static str> {
        [
            ("/automation_ceiling", self.automation_ceiling.is_some()),
            ("/triggers", !self.triggers.is_empty()),
            ("/language", self.language.is_some()),
        ]
        .into_iter()
        .filter(|(_, present)| *present)
        .map(|(pointer, _)| pointer)
        .collect()
    }

    /// Checks each parameter value of a work plan's deployment against the
    /// parameters `plan` declares, as `create_execution` checks a supplied
    /// value (PROC 2.0.0 draft, `P-PARAMETER`: missing, unknown or
    /// ill-typed).
    ///
    /// # Errors
    ///
    /// Returns the [`ParameterRefusal`] of the first value `plan` refuses.
    pub fn check_parameters(&self, plan: &WorkPlan) -> Result<(), ParameterRefusal> {
        let context = PlanContext::of(plan).map_err(ParameterRefusal::Context)?;
        let mut bound = ContextValues::new(&context);
        for (index, stated) in self.parameters.iter().enumerate() {
            let name = || stated.name.clone();
            if self
                .parameters
                .iter()
                .take(index)
                .any(|earlier| earlier.name == stated.name)
            {
                return Err(ParameterRefusal::Twice(name()));
            }
            let declared = plan.context.iter().flatten().any(|variable| {
                matches!(
                    variable,
                    ContextVariable::ParameterVariable(parameter) if parameter.name == stated.name
                )
            });
            if !declared {
                return Err(ParameterRefusal::Undeclared(name()));
            }
            if stated.value.is_null() {
                return Err(ParameterRefusal::Missing(name()));
            }
            bound
                .set_json(&stated.name, &stated.value)
                .map_err(|_not_its_type| ParameterRefusal::IllTyped(name()))?;
        }
        Ok(())
    }

    /// Returns the key its results are retained under: the whole data
    /// category, `terminology_id|code_string` as a FHIR token writes a
    /// system and code (FHIR R4, search, token), so the same code in two
    /// terminologies keys two categories (profile, Records and retention).
    #[must_use]
    pub fn category(&self) -> String {
        format!(
            "{}|{}",
            self.data_category.terminology_id, self.data_category.code_string
        )
    }

    /// Returns the deployment's ceiling: `proposal` when absent.
    #[must_use]
    pub fn ceiling(&self) -> AutomationCeiling {
        self.automation_ceiling
            .clone()
            .unwrap_or(AutomationCeiling::Proposal)
    }
}

/// One trigger a deployment serves (profile, `TRIGGER_BINDING`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_type", rename = "TRIGGER_BINDING")]
pub struct TriggerBinding {
    /// The kind of trigger.
    pub kind: TriggerKind,
    /// For a composition trigger, the templates it serves; empty, any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_ids: Vec<String>,
    /// For `cds_hook`, the CDS Hooks hook name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    /// For `cds_hook`, the id CDS Hooks discovery lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_id: Option<String>,
}

/// One deployment as `GET /decision_service` lists it (profile,
/// `DECISION_SERVICE_DESCRIPTOR`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_type", rename = "DECISION_SERVICE_DESCRIPTOR")]
pub struct DecisionServiceDescriptor {
    /// The deployment's `versioned_object_uid`.
    pub id: String,
    /// The module deployed.
    pub module: ModuleId,
    /// The module's title in the rendering language.
    pub title: String,
    /// The module's purpose in the rendering language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The triggers it serves, at least one.
    pub triggers: Vec<TriggerBinding>,
    /// The names of the module's data requirements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_requirements: Vec<String>,
}

/// A data subject's point of view on an unattended act, GDPR Art 22(3)
/// (profile, `CONTEST`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_type", rename = "CONTEST")]
pub struct Contest {
    /// The contest; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<HierObjectId>,
    /// The data subject's point of view, as recorded.
    pub point_of_view: String,
    /// Who recorded it; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    /// When it was recorded; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_time: Option<Iso8601DateTime>,
    /// The reviewer's outcome, once given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ContestReview>,
}

/// The outcome of a contest's review by a person who did not approve the
/// act's grant (profile, `CONTEST_REVIEW`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_type", rename = "CONTEST_REVIEW")]
pub struct ContestReview {
    /// The outcome, such as upheld or superseded.
    pub outcome: DvCodedText,
    /// The reviewer's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// The reviewer's identity; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    /// When it was given; assigned by the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_time: Option<Iso8601DateTime>,
}

/// A parameter value of a work plan's deployment that the plan refuses
/// (PROC 2.0.0 draft, `P-PARAMETER`). It names the parameter, never its
/// value.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ParameterRefusal {
    /// The plan declares no parameter of the name.
    #[error("the definition declares no parameter {0:?}")]
    Undeclared(String),
    /// The parameter is stated with no value.
    #[error("parameter {0:?} is stated with no value")]
    Missing(String),
    /// The value is no value of the parameter's type.
    #[error("the value of parameter {0:?} is no value of its type")]
    IllTyped(String),
    /// The parameter is stated twice.
    #[error("parameter {0:?} is stated twice")]
    Twice(String),
    /// The plan's context cannot be built to read the values by.
    #[error("the definition's context cannot be built")]
    Context(#[source] PlanContextError),
}
