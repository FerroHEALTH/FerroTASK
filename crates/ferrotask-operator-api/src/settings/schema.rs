// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The typed schema of every runtime settings group at
//! [`SCHEMA_VERSION`](super::SCHEMA_VERSION), with the safe defaults of a
//! fresh deployment (`docs/architecture.md` section 25.11).
//!
//! Every field is typed and every unknown field refused. A group's
//! `Default` is its safe default. No specification governs this: our own
//! design.

use ferrohealth_smart::jws::algorithm::Algorithm;
use serde::{Deserialize, Serialize};

/// `terminology`: the FHIR terminology server every CDS terminology
/// function asks (CDS 3.0.0 draft master07); its credentials are bootstrap.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terminology {
    /// The FHIR terminology server; none by default.
    pub server: Option<TerminologyServer>,
}

/// The terminology server a deployment calls.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminologyServer {
    /// The FHIR R4 service base URL, `https`.
    pub url: String,
}

/// `decision_record`: the controller's privacy choice (section 8.4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DecisionRecord {
    /// Whether each input's canonical JSON is kept; off by default.
    pub value_snapshots: bool,
}

/// `automation`: the A2b deployment switch (section 10.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Automation {
    /// Whether unattended clinical actions under a grant may run; off by
    /// default.
    pub unattended_clinical: bool,
}

/// `retention`: the periods, the floor and the backup horizon (sections
/// 8.1, 8.5 and 25.1).
///
/// A history row's period is the longest of every `periods` entry whose set
/// fields all match it, or `default_days` when none matches; the store's
/// `history_expired` reads this value at each purge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Retention {
    /// The period of every record no `periods` entry matches, in days.
    pub default_days: u32,
    /// The periods per table group, artefact kind and data category.
    pub periods: Vec<RetentionPeriod>,
    /// The floor no period goes under, in days.
    pub floor_days: u32,
    /// The controller's Art 5(1)(e) assessment, needed for a floor under
    /// the default.
    pub floor_assessment: Option<String>,
    /// How long the operator keeps backups, in days, which decides when a
    /// retired key may be destroyed; no period goes under it.
    pub backup_horizon_days: u32,
}

/// Three years, the default period and floor (section 8.1).
pub const THREE_YEARS_DAYS: u32 = 1095;

impl Default for Retention {
    fn default() -> Self {
        Self {
            default_days: THREE_YEARS_DAYS,
            periods: Vec::new(),
            floor_days: THREE_YEARS_DAYS,
            floor_assessment: None,
            backup_horizon_days: 35,
        }
    }
}

/// One retention period: the rows it covers, by every field it sets, and
/// its length. At least one field is set.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionPeriod {
    /// The table group it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_group: Option<TableGroup>,
    /// The artefact kind it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artefact_kind: Option<ArtefactKind>,
    /// The data category it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_category: Option<String>,
    /// The period, in days.
    pub days: u32,
}

/// The table group a retention period may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TableGroup {
    /// The history's events other than decision records.
    History,
    /// The decision records of section 8.4, value snapshots included, and
    /// the contests and outcomes that join them.
    DecisionRecord,
}

/// The kind of artefact an event belongs to (section 8.1), as the history
/// and the `retention` setting name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtefactKind {
    /// A CDS 3.0.0 decision module.
    Cds,
    /// A Task Planning plan.
    Tp,
}

impl ArtefactKind {
    /// Returns the kind as the history names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cds => "cds",
            Self::Tp => "tp",
        }
    }

    /// Returns the kind the history names `text`, `None` for any other text.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        [Self::Cds, Self::Tp]
            .into_iter()
            .find(|kind| kind.name() == text)
    }
}

/// `journal`: how often the publisher runs and a new sink segment opens
/// (section 8.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Journal {
    /// Seconds before a failed publisher pass is tried again; a pass also
    /// runs on each journal entry written and once a minute at rest.
    pub publish_interval_seconds: u32,
    /// Calendar months between sink segments.
    pub segment_interval_months: u32,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            publish_interval_seconds: 2,
            segment_interval_months: 1,
        }
    }
}

/// One trusted CDS client (sections 11.2, 25.5); none by default.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CdsClient {
    /// The client's `iss`, an `https` URL.
    pub iss: String,
    /// The `jku` allow-list, each an `https` URL.
    #[serde(default)]
    pub jku: Vec<String>,
    /// The key set the client handed over out of band, an `https` URL,
    /// which verifies a JWT that names no `jku`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_uri: Option<String>,
    /// The clock tolerance on `exp` and `iat`, in seconds.
    #[serde(default)]
    pub clock_tolerance_seconds: u32,
    /// The card language, a BCP 47 tag.
    #[serde(default)]
    pub language: Option<String>,
    /// The JWS algorithms the client's JWT may be signed with, each by its
    /// registered `alg` name, a narrowing of the server's default list, which
    /// the server checks; that whole list when absent (owner decision 17,
    /// sections 11.2 and 26.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithms: Option<Vec<Algorithm>>,
}

/// The algorithms a CDS client's JWT may use: ES384 and RS384, the two CDS
/// Hooks 2.0.1 recommends, and the three ML-DSA parameter sets (RFC 9964
/// §5, section 26).
pub const ALGORITHMS: [Algorithm; 5] = [
    Algorithm::Es384,
    Algorithm::Rs384,
    Algorithm::MlDsa44,
    Algorithm::MlDsa65,
    Algorithm::MlDsa87,
];

impl CdsClient {
    /// Returns the algorithms the client's JWT may use: those of
    /// [`ALGORITHMS`] its `algorithms` names, or all of them when it names
    /// none.
    ///
    /// A name outside [`ALGORITHMS`] admits nothing, so a client's list only
    /// ever narrows the default one (owner decision 17, section 26.4).
    #[must_use]
    pub fn algorithms(&self) -> Vec<Algorithm> {
        match &self.algorithms {
            None => ALGORITHMS.to_vec(),
            Some(names) => ALGORITHMS
                .into_iter()
                .filter(|algorithm| names.contains(algorithm))
                .collect(),
        }
    }
}

/// `cdr`: the CDR the engine reads and commits to (sections 9.3, 9.5,
/// 11.3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cdr {
    /// The ITS-REST base URL, `https`; none by default, so nothing
    /// evaluates against a CDR.
    pub base_url: Option<String>,
    /// The subject namespace of a hook's patient id.
    pub subject_namespace: Option<String>,
    /// The scope ceiling of the token exchange.
    pub scope_ceiling: Vec<String>,
    /// Seconds a user assertion of a CDS Hooks call lives, and so the
    /// longest its exchanged token lives (section 11.2); at most 300.
    pub assertion_lifetime_seconds: u32,
    /// Seconds between reads of the CDR's declared capability.
    pub capability_interval_seconds: u32,
    /// Seconds between AQL polls.
    pub poll_interval_seconds: u32,
    /// The most AQL polls in flight.
    pub poll_in_flight: u32,
    /// Seconds a failed engine commit waits before its second attempt;
    /// each further wait doubles, with jitter (section 25.8).
    pub commit_retry_initial_seconds: u32,
    /// The longest wait between two attempts of an engine commit, and the
    /// interval a commit point in `commit pending` is attempted again.
    pub commit_retry_cap_seconds: u32,
    /// The attempts of an engine commit, the first included, before it
    /// moves to `commit pending`.
    pub commit_attempts: u32,
    /// The engine commits one replica attempts side by side, each its own
    /// CDR call with no transaction open.
    pub commit_in_flight: u32,
    /// The reader FerroTASK reads the reference CDR's change feed as, the
    /// `reader` of the service identity's `read_change_feed` grant; none by
    /// default, so FerroTASK polls with AQL.
    pub change_feed_reader: Option<String>,
}

impl Default for Cdr {
    fn default() -> Self {
        Self {
            base_url: None,
            subject_namespace: None,
            scope_ceiling: Vec::new(),
            assertion_lifetime_seconds: 60,
            capability_interval_seconds: 3600,
            poll_interval_seconds: 60,
            poll_in_flight: 4,
            commit_retry_initial_seconds: 2,
            commit_retry_cap_seconds: 600,
            commit_attempts: 5,
            commit_in_flight: 8,
            change_feed_reader: None,
        }
    }
}

/// `systems`: the external systems a `SYSTEM_REQUEST_TASK`'s `SYSTEM_CALL`
/// reaches and the organisation endpoints an `EXTERNAL_REQUEST_TASK` posts
/// to (sections 7.6, 10.1, 11.1); none by default.
///
/// Every one of them may send callbacks, each authenticated as the OAuth
/// 2.0 client its `client_id` names, so a `client_id` names one system or
/// organisation only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Systems {
    /// The systems, by the name a `SYSTEM_CALL.service` gives.
    pub services: Vec<System>,
    /// The organisations, by the `PARTY_REF` an external request's
    /// `recipient.organisation` names.
    pub organisations: Vec<Organisation>,
}

impl Systems {
    /// Returns the system named `name`.
    #[must_use]
    pub fn service(&self, name: &str) -> Option<&System> {
        self.services.iter().find(|system| system.name == name)
    }

    /// Returns the organisation its `PARTY_REF` names.
    #[must_use]
    pub fn organisation(&self, namespace: &str, id: &str) -> Option<&Organisation> {
        self.organisations
            .iter()
            .find(|organisation| organisation.namespace == namespace && organisation.id == id)
    }
}

/// One external system a `SYSTEM_REQUEST_TASK`'s `SYSTEM_CALL` reaches.
///
/// A `SYSTEM_CALL` names its service and operation (PROC 2.0.0 draft,
/// `SYSTEM_CALL`) and takes its signature from the operation declared here.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct System {
    /// The name a `SYSTEM_CALL.service` refers to it by.
    pub name: String,
    /// The OAuth 2.0 client it authenticates as when it sends a callback.
    pub client_id: String,
    /// Every operation FerroTASK may call on it.
    #[serde(default)]
    pub operations: Vec<Operation>,
}

/// One operation FerroTASK may call on a system: its endpoint, its
/// signature and its one action class (sections 7.6 and 10.1).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// The name a `SYSTEM_CALL.operation` gives.
    pub name: String,
    /// Where the call is sent, `https`.
    pub endpoint: String,
    /// The action class of section 10.1.
    pub class: String,
    /// The operation's inputs, each name once.
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    /// The operation's outputs, each name once.
    #[serde(default)]
    pub outputs: Vec<Parameter>,
}

impl Operation {
    /// Returns the signature as one line, `name(input: Type, …) ->
    /// (output: Type, …)` with `?` after an optional input's name, which an
    /// approval records and a dispatch compares (section 7.6).
    #[must_use]
    pub fn rendered_signature(&self) -> String {
        let list = |parameters: &[Parameter]| {
            parameters
                .iter()
                .map(|parameter| {
                    let optional = if parameter.optional { "?" } else { "" };
                    format!("{}{optional}: {}", parameter.name, parameter.r#type)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!(
            "{}({}) -> ({})",
            self.name,
            list(&self.parameters),
            list(&self.outputs)
        )
    }
}

/// One input or output of an operation's signature.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    /// The parameter's name in the system's API.
    pub name: String,
    /// The parameter's type, a BMM type name such as `String` or
    /// `List<DV_CODED_TEXT>`, the type vocabulary of the PROC 2.0.0 draft's
    /// expressions.
    pub r#type: String,
    /// Whether a call may leave the input out; every input is required
    /// unless the system says otherwise. An output is never required.
    #[serde(default)]
    pub optional: bool,
}

/// One organisation an `EXTERNAL_REQUEST_TASK` posts to, keyed by the
/// `PARTY_REF` its `recipient.organisation` names (PROC 2.0.0 draft,
/// `PERFORMER_SPEC`); it has no operation and no class.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Organisation {
    /// The `PARTY_REF`'s namespace.
    pub namespace: String,
    /// The `PARTY_REF`'s id.
    pub id: String,
    /// Where the request is posted, `https`.
    pub endpoint: String,
    /// The OAuth 2.0 client it authenticates as when it sends a callback.
    pub client_id: String,
}

/// `limits`: the evaluation concurrency per client (section 25.6).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Evaluations in flight per CDS client.
    pub per_cds_client: u32,
    /// Evaluations in flight per API client.
    pub per_api_client: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_cds_client: 8,
            per_api_client: 8,
        }
    }
}

/// `locale`: the default language, the time zone and the territory
/// (sections 9.4, 25.3, 25.5); none set by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Locale {
    /// The default card and worklist language, a BCP 47 tag.
    pub default_language: Option<String>,
    /// The deployment's IANA time zone.
    pub time_zone: Option<String>,
    /// The ISO 3166-1 alpha-2 code of the deployment's country, the
    /// `COMPOSITION.territory` of an unattended score (section 9.4).
    pub territory: Option<String>,
}

/// `roles`: the role claims the resource server maps (section 10.2); none
/// by default besides the bootstrap administrator's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Roles {
    /// The claim that names a clinical approver.
    pub clinical_approver: Option<String>,
    /// The claim that names the privacy officer.
    pub privacy_officer: Option<String>,
    /// The claim that names an operator.
    pub operator: Option<String>,
    /// The claim that names the reviewing role.
    pub reviewer: Option<String>,
    /// The claim that names a performer with the right to assign and
    /// reassign tasks (section 7.7).
    pub assigner: Option<String>,
    /// The claim that names a performer with the right to correct records,
    /// who may mark a task or an execution in error (section 7.3).
    pub record_corrector: Option<String>,
    /// The author identities of section 10.2, by subject.
    pub authors: Vec<String>,
    /// The `PERFORMER_SPEC` roles a role claim maps to (section 7.7); none
    /// by default, so no task is offered by role.
    pub performers: Vec<PerformerRole>,
}

/// One performer role a token's role claim maps to: a caller whose token
/// carries `claim` holds the role coded `code` in `terminology`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PerformerRole {
    /// The role claim.
    pub claim: String,
    /// The terminology of the role's code.
    pub terminology: String,
    /// The role's code.
    pub code: String,
}

/// `worklist`: how long a claim stays with its owner while the task is not
/// started (section 7.7).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Worklist {
    /// The minutes after a claim at which the engine releases a task still
    /// `available`; none keeps every claim.
    pub claim_lapse_minutes: Option<u32>,
}

impl Default for Worklist {
    fn default() -> Self {
        Self {
            claim_lapse_minutes: Some(480),
        }
    }
}

/// Every runtime group, as one document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Groups {
    /// `terminology`.
    pub terminology: Terminology,
    /// `decision_record`.
    pub decision_record: DecisionRecord,
    /// `automation`.
    pub automation: Automation,
    /// `retention`.
    pub retention: Retention,
    /// `journal`.
    pub journal: Journal,
    /// `cds_clients`.
    pub cds_clients: Vec<CdsClient>,
    /// `cdr`.
    pub cdr: Cdr,
    /// `systems`.
    pub systems: Systems,
    /// `limits`.
    pub limits: Limits,
    /// `locale`.
    pub locale: Locale,
    /// `roles`.
    pub roles: Roles,
    /// `worklist`.
    pub worklist: Worklist,
}
