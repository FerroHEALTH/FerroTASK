// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the operator API answers about the deployments, the work queues,
//! the acceptance and override rates and the operator actions
//! (`docs/architecture.md` sections 10.5, 12, 25.8 and 25.10).
//!
//! None of these documents shows an instance: a queue is a count, a rate is
//! a count per artefact, and an operator action names the person who took
//! a governance step and the artefact, deployment, settings group or halt
//! it touched. No document carries an EHR id, a subject key, a clinical
//! value, a CDR error body or the free-text reason of a step.

use serde::{Deserialize, Serialize};

use crate::settings::schema::ArtefactKind;

/// One page of the deployments, each at its latest version.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentPage {
    /// The deployments of the page, by deployment id.
    pub deployments: Vec<DeploymentSummary>,
}

/// One deployment at its latest version, with the ceiling in force.
///
/// Its parameters and trigger bindings stay at its REST address, `GET
/// /deployment/{deployment_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentSummary {
    /// The deployment id.
    pub uid: String,
    /// Its latest version.
    pub version: i32,
    /// The complete identifier of the definition it deploys.
    pub definition: String,
    /// A work plan definition or a decision module.
    pub kind: ArtefactKind,
    /// The deployed artefact's content hash.
    pub content_hash: String,
    /// For a module, the deployment's `AUTOMATION_CEILING` in force:
    /// `proposal` when the deployment names none (section 10.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_ceiling: Option<String>,
    /// The data category its results are retained as,
    /// `terminology_id|code_string`.
    pub data_category: String,
    /// The subject of the person who wrote the version.
    pub deployed_by: String,
    /// When the version was written, RFC 3339.
    pub deployed_time: String,
}

/// The depths of the store's work queues and the scheduler's state, read
/// in one transaction by the database clock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QueueReport {
    /// The database clock's instant of the reading, RFC 3339.
    pub measured_at: String,
    /// The commit points still to reach the CDR.
    pub commit_points: CommitQueue,
    /// The dispatch lane's work.
    pub dispatch: DispatchQueue,
    /// The event subscriptions' deliveries.
    pub deliveries: DeliveryQueue,
    /// The control-plane journal's outbox.
    pub journal: JournalQueue,
    /// The timers the scheduler fires.
    pub scheduler: SchedulerState,
}

/// The commit points by state (sections 9.4, 25.8 and 25.10).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommitQueue {
    /// Points in `intent`, not yet committed.
    pub intent: i64,
    /// Points in `commit pending`, whose retry budget ran out.
    pub commit_pending: i64,
    /// Points `held` by a halt.
    pub held: i64,
    /// The earliest next attempt of a point in `intent` or `commit
    /// pending`, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attempt: Option<String>,
}

/// A state in which a commit point waits for the CDR or an operator
/// (sections 25.8 and 25.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingState {
    /// Its attempts ran out; the commit lane retries it on schedule, or an
    /// operator at once.
    CommitPending,
    /// A halt holds it until an operator releases or discards it.
    Held,
}

impl WaitingState {
    /// Every waiting state, in the order a listing names them.
    pub const ALL: [Self; 2] = [Self::CommitPending, Self::Held];

    /// Returns the name the operator API gives the state.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CommitPending => "commit_pending",
            Self::Held => "held",
        }
    }
}

/// One page of the commit points in `commit pending` or `held`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommitPointPage {
    /// The points of the page, by state and then by id.
    pub commit_points: Vec<WaitingCommit>,
}

/// One commit point that waits, with what its last attempt brought back.
///
/// It names no EHR, no composition and no CDR error body (section 9.1):
/// the operator follows the request id in the CDR's own logs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WaitingCommit {
    /// The commit point's own id, a UUID.
    pub commit_id: String,
    /// The execution it came from, a UUID, when a plan made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<String>,
    /// The decision record it came from, a UUID, when an evaluation made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// The state it waits in.
    pub state: WaitingState,
    /// The content hash of the artefact that generated it, in hexadecimal.
    pub artefact: String,
    /// The template of the composition it commits.
    pub template_id: String,
    /// The attempts that reached an outcome.
    pub attempts: i32,
    /// The CDR's status on its last attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdr_status: Option<i16>,
    /// The typed refusal class of its last attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_class: Option<String>,
    /// The request id its last attempt sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// For a point in `commit pending`, when the commit lane attempts it
    /// next, RFC 3339; a held point waits for an operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attempt: Option<String>,
}

/// The dispatch lane's work (section 7.6).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchQueue {
    /// Available tasks the lane has still to decide.
    pub due: i64,
    /// Available tasks held until the settings or a context value change.
    pub held: i64,
    /// Dispatches sent and not yet closed.
    pub open: i64,
    /// Cancellations owed to a dispatch's target.
    pub cancellations_owed: i64,
}

/// The event subscriptions' deliveries.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryQueue {
    /// Deliveries whose last attempt failed and that wait for a retry.
    pub failing: i64,
}

/// The control-plane journal's outbox (section 8.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JournalQueue {
    /// Live entries the sink has not yet taken.
    pub unpublished: i64,
}

/// The timers the scheduler fires, its health (section 25.4).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulerState {
    /// Armed timers not yet due.
    pub armed: i64,
    /// Timers due and not yet claimed.
    pub overdue: i64,
    /// The due instant of the oldest overdue timer, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_overdue: Option<String>,
    /// Timers claimed and not yet fired.
    pub firing: i64,
}

/// The acceptance and override counts of every artefact whose cards drew
/// feedback or were issued (section 10.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RatePage {
    /// One entry per artefact, by complete identifier and content hash.
    pub artefacts: Vec<ArtefactRate>,
}

/// The CDS Hooks cards one artefact issued and the feedback they drew.
///
/// The acceptance rate is `accepted` over `cards`, the override rate
/// `overridden` over `cards`; a rate near 100 % is the rubber-stamping
/// signal for the customer to review.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArtefactRate {
    /// The complete identifier of the decision module.
    pub definition: String,
    /// Its content hash.
    pub content_hash: String,
    /// The cards it issued.
    pub cards: i64,
    /// The cards with an `accepted` feedback item.
    pub accepted: i64,
    /// The cards with an `overridden` feedback item.
    pub overridden: i64,
}

/// The most days one reading of the daily counts covers.
pub const MAX_DAYS: u16 = 90;

/// The counts of each of the last days, read at one instant by the database
/// clock, each day a calendar day in the deployment's time zone; it names
/// no execution, commit point or card.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DailyCounts {
    /// The instant of the reading, RFC 3339 in UTC.
    pub measured_at: String,
    /// The IANA time zone the days are counted in: `locale.time_zone`, or
    /// `UTC` while it is not set.
    pub time_zone: String,
    /// One entry per day, oldest first, today last.
    pub days: Vec<DayCount>,
}

/// What happened on one day.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DayCount {
    /// The calendar day, `YYYY-MM-DD`.
    pub day: String,
    /// The work plan executions created that day, of the subjects not
    /// erased.
    pub started: i64,
    /// The commit points committed to the CDR that day.
    pub committed: i64,
    /// The CDS Hooks cards issued that day.
    pub cards: i64,
    /// The cards issued that day with an `accepted` feedback item.
    pub accepted: i64,
}

/// One page of the operator actions, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionPage {
    /// The actions of the page.
    pub actions: Vec<OperatorAction>,
}

/// One entry of the signed control-plane journal, the operator audit
/// record (sections 8.5 and 11.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorAction {
    /// The entry's journal sequence.
    pub sequence: i64,
    /// The entry type, such as `halt` or `approval`.
    #[serde(rename = "type")]
    pub entry_type: String,
    /// The role whose key signed it: `application`, `privacy` or `signer`.
    pub signing_role: String,
    /// When its change was made, as the signed entry names it: RFC 3339 in
    /// UTC with six fractional digits.
    pub made_at: String,
    /// The subject of the person who took the step; absent for a step the
    /// server took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// The state a settings step moved its row to: `proposed`, `approved`,
    /// `refused` or `withdrawn`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// The content hash of the artefact it touched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artefact: Option<String>,
    /// The deployment it wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment: Option<String>,
    /// The settings group it changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The halt switch it set or released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}
