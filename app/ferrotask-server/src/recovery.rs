// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery lane of `serve` after a restore (`docs/architecture.md`
//! section 25.1, steps 2, 4 and 6), and the restore report's lines.
//!
//! In a safe mode whose restore epoch is written, the lane first replays
//! the journal window from the sink, as the application role, each entry
//! verified against the three roles' journal certificates and each
//! artefact upload against the templates the CDR serves, so the window is
//! replayed before the lift. It then asks the CDR
//! once, under the service identity, for every commit key committed since
//! the epoch's restore point, and records each execution the store does
//! not hold as lost, for `restore-anchor --lost-instances` to sign. It then
//! records as completed, once per safe mode, each open task of a held
//! execution that a key names, so no performer is offered work done in the
//! lost window. Once those are recorded, it recomputes the timers of every
//! execution not ended from its state, once per safe mode (step 5), so no
//! timer of a scope left in the lost window is armed again; they fire only
//! after the lift. Its token asks for the lost-execution query and for read on
//! each template a commit point of the store names and each template a
//! deployment watches, since a query returns only the compositions a read
//! scope covers. The engine commit points themselves
//! are reconciled by the commit lane, which in safe mode only asks the CDR
//! for each key and holds what it does not find (section 9.4). No
//! specification governs this: our own design.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::scope::{ScopeError, ScopeSet};
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::lost::{self, LostError};
use ferrotask_engine::cdr::read_scopes;
use ferrotask_store::done::Done;
use ferrotask_store::feed::FeedError;
use ferrotask_store::journal::JournalError;
use ferrotask_store::journal::replay::{self, Keyring, ReplayError};
use ferrotask_store::journal::safe_mode::replayed;
use ferrotask_store::recovery::{self, AcceptedGap, Rearmed, RecoveryError, Report, SinkRead};
use ferrotask_store::seal::Kek;
use ferrotask_store::sink::Sink;
use ferrotask_store::store::Store;
use tokio::sync::watch;
use uuid::Uuid;

use crate::audit::AccessLog;
use crate::audit::cdr::{Recorded, Recorder};
use crate::cdr::Served;
use crate::config::credentials::{CredentialsSettings, PrivacyCdr};
use crate::done::{RecordDoneError, record_done};
use crate::journal::Lane;
use crate::scheduler::TICK;
use crate::settings::snapshot::SettingsCache;
use crate::wake::{REST, Wake};

/// A recovery step that failed; the next tick tries again.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecoveryLaneError {
    /// The store refused a read or a write.
    #[error(transparent)]
    Store(#[from] RecoveryError),
    /// The templates of the commit points could not be read.
    #[error("the commit point templates could not be read")]
    Templates(#[source] sqlx::Error),
    /// The templates the deployments watch could not be read.
    #[error("the watched templates could not be read")]
    Watched(#[source] FeedError),
    /// A template id is no scope token.
    #[error("a commit template id is no scope token")]
    Scope(#[source] ScopeError),
    /// The service identity's CDR client does not build.
    #[error(transparent)]
    Client(#[from] ferrotask_cdr::credentials::ServiceClientError),
    /// The query could not be registered.
    #[error("the lost-execution query could not be registered")]
    Register(#[source] ferrotask_cdr::error::CdrError),
    /// The CDR's answer did not read.
    #[error(transparent)]
    Lost(#[from] LostError),
    /// The tasks done in the lost window were not recorded.
    #[error(transparent)]
    Done(#[from] RecordDoneError),
    /// The journal window was not replayed; the entries replayed before
    /// the failure stay committed.
    #[error(transparent)]
    Replay(#[from] ReplayError),
    /// Whether the window is replayed could not be read.
    #[error(transparent)]
    Journal(#[from] JournalError),
}

/// Returns the scopes the lost-execution read asks for: its query and read
/// on each of `templates`, the commit point templates and the watched ones.
#[must_use]
pub fn scopes(templates: &BTreeSet<String>) -> String {
    read_scopes(Some(lost::query().system_scope()), templates)
}

/// Replays the journal window of the safe mode in effect from `sink`,
/// each entry verified against `keyring` and each artefact upload against
/// the templates `cdr` serves, and returns what each entry became.
///
/// `None` outside safe mode, before the epoch, once `done` names this safe
/// mode, or once every window entry is held or refused.
///
/// # Errors
///
/// Returns [`RecoveryLaneError`] when the store, the sink or the CDR
/// refuses or an entry's change cannot be applied; `done` is left as it
/// was, so the next call goes on from the first entry not held.
pub async fn replay_window<P>(
    store: &Store,
    sink: &Sink,
    keyring: &Keyring,
    cdr: &P,
    done: &mut Option<i64>,
) -> Result<Option<replay::Report>, RecoveryLaneError>
where
    P: ferrotask_engine::cdr::CdrPort<Error = ferrotask_cdr::error::CdrError> + Sync,
{
    let Some((mode, _)) = recovery::since(store.pool()).await? else {
        return Ok(None);
    };
    if *done == Some(mode.id) {
        return Ok(None);
    }
    let mut connection = store.pool().acquire().await.map_err(JournalError::from)?;
    let complete = replayed(&mut connection, mode).await?;
    drop(connection);
    let report = if complete {
        None
    } else {
        Some(replay::replay(store.pool(), sink, keyring, &Served(cdr)).await?)
    };
    *done = Some(mode.id);
    Ok(report)
}

/// Records and returns the executions the restore lost.
///
/// They are the executions the CDR shows committed since the restore point
/// of the safe mode in effect that `store` does not hold; `None` outside
/// safe mode, before the epoch, or once `read` names this safe mode. The
/// token of `cdr` reads the compositions of `templates` alone, so with none
/// no row could come back and the CDR is asked nothing.
///
/// # Errors
///
/// Returns [`RecoveryLaneError`] when the store, the client or the CDR
/// refuses; nothing is recorded as read, so the next call tries again.
pub async fn find_lost<P>(
    store: &Store,
    cdr: &P,
    templates: &BTreeSet<String>,
    read: &mut Option<i64>,
) -> Result<Option<Vec<Uuid>>, RecoveryLaneError>
where
    P: ferrotask_engine::cdr::CdrPort<Error = ferrotask_cdr::error::CdrError> + Sync,
{
    let Some((mode, since)) = recovery::since(store.pool()).await? else {
        return Ok(None);
    };
    if *read == Some(mode.id) {
        return Ok(None);
    }
    let executions = if templates.is_empty() {
        Vec::new()
    } else {
        cdr.register_query(&lost::query())
            .await
            .map_err(RecoveryLaneError::Register)?;
        lost::executions(cdr, since).await?
    };
    let recorded = recovery::record_lost(store.pool(), mode, &executions).await?;
    *read = Some(mode.id);
    Ok(Some(recorded))
}

/// Records as completed and returns each open task of a held execution
/// that the CDR shows done since the restore point of the safe mode in
/// effect, its keys' subjects opened under `kek`.
///
/// `None` outside safe mode, before the epoch, or once `done` names this
/// safe mode. The query is the one [`find_lost`] registers, and with no
/// `templates` it is not asked either.
///
/// # Errors
///
/// Returns [`RecoveryLaneError`] when the store or the CDR refuses; `done`
/// is left as it was, so the next call tries again, and a task recorded
/// before the failure is no longer open.
pub async fn find_done<P>(
    store: &Store,
    cdr: &P,
    templates: &BTreeSet<String>,
    kek: &Kek,
    done: &mut Option<i64>,
) -> Result<Option<Vec<Done>>, RecoveryLaneError>
where
    P: ferrotask_engine::cdr::CdrPort<Error = ferrotask_cdr::error::CdrError> + Sync,
{
    let Some((mode, since)) = recovery::since(store.pool()).await? else {
        return Ok(None);
    };
    if *done == Some(mode.id) {
        return Ok(None);
    }
    let recorded = if templates.is_empty() {
        Vec::new()
    } else {
        record_done(store, cdr, kek, since).await?
    };
    *done = Some(mode.id);
    Ok(Some(recorded))
}

/// Recomputes the timers of every execution not ended from its state,
/// once per safe mode, and returns what it did.
///
/// `None` outside safe mode, before the epoch, or once `rearmed` names
/// this safe mode or the store records that it ran.
///
/// # Errors
///
/// Returns [`RecoveryLaneError::Store`] when the store refuses; `rearmed`
/// is left as it was, so the next call tries again.
pub async fn rearm_timers(
    store: &Store,
    kek: &Arc<Kek>,
    rearmed: &mut Option<i64>,
) -> Result<Option<Rearmed>, RecoveryLaneError> {
    let Some((mode, _)) = recovery::since(store.pool()).await? else {
        return Ok(None);
    };
    if *rearmed == Some(mode.id) {
        return Ok(None);
    }
    let done = recovery::rearm(store.pool(), kek).await?;
    *rearmed = Some(mode.id);
    Ok(done)
}

/// The safe mode each step of the lane last ran for.
#[derive(Debug, Default)]
struct Marks {
    replayed: Option<i64>,
    read: Option<i64>,
    done: Option<i64>,
    rearmed: Option<i64>,
}

impl Marks {
    /// Whether every step ran for the safe mode `id`.
    fn all(&self, id: i64) -> bool {
        [self.replayed, self.read, self.done, self.rearmed]
            .iter()
            .all(|mark| *mark == Some(id))
    }
}

/// The recovery lane under the service identity.
pub struct RecoveryLane {
    store: Store,
    lane: Arc<Lane>,
    keyring: Arc<Keyring>,
    settings: Arc<SettingsCache>,
    identity: PrivacyCdr,
    kek: Arc<Kek>,
    recorder: Recorder,
}

impl std::fmt::Debug for RecoveryLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryLane").finish_non_exhaustive()
    }
}

impl RecoveryLane {
    /// The templates of the store's commit points and of its deployments.
    async fn templates(&self) -> Result<BTreeSet<String>, RecoveryLaneError> {
        let committed: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT template_id FROM commit_point ORDER BY 1")
                .fetch_all(self.store.pool())
                .await
                .map_err(RecoveryLaneError::Templates)?;
        let mut templates = ferrotask_store::poll::watched_templates(self.store.pool())
            .await
            .map_err(RecoveryLaneError::Watched)?;
        templates.extend(committed);
        Ok(templates)
    }

    /// The client under a token for the lost-execution read over
    /// `templates`, each call that reaches patient data recorded (section
    /// 11.5).
    fn client(
        &self,
        templates: &BTreeSet<String>,
    ) -> Result<Recorded<ItsRestCdr>, RecoveryLaneError> {
        let scopes = ScopeSet::parse(&scopes(templates)).map_err(RecoveryLaneError::Scope)?;
        let cdr = crate::cdr::service_cdr(&self.identity, &self.settings, Some(scopes))?;
        Ok(self.recorder.wrap(cdr.into_cdr()))
    }

    /// Replays the journal window, reads the lost executions, then the
    /// tasks done in the lost window, then recomputes the timers, each once
    /// per safe mode.
    async fn step(&self, marks: &mut Marks) -> Result<(), RecoveryLaneError> {
        let serving = crate::cdr::background_cdr(&self.identity, &self.settings, &self.store)?;
        if let Some(report) = replay_window(
            &self.store,
            self.lane.sink(),
            &self.keyring,
            serving.cdr(),
            &mut marks.replayed,
        )
        .await?
        {
            tracing::info!(
                entries = report.entries.len(),
                "the journal window is replayed from the sink"
            );
        }
        // The replay can bring back a deployment, and with it a template.
        let templates = self.templates().await?;
        let cdr = self.client(&templates)?;
        if let Some(lost) = find_lost(&self.store, &cdr, &templates, &mut marks.read).await? {
            tracing::warn!(
                lost = lost.len(),
                "the restore lost executions; restore-anchor --lost-instances signs them"
            );
        }
        if let Some(recorded) =
            find_done(&self.store, &cdr, &templates, &self.kek, &mut marks.done).await?
        {
            tracing::info!(
                done = recorded.len(),
                "tasks the CDR shows done in the lost window are recorded as completed"
            );
        }
        if let Some(rearmed) = rearm_timers(&self.store, &self.kek, &mut marks.rearmed).await? {
            tracing::info!(
                executions = rearmed.executions,
                timers = rearmed.timers,
                "the timers are recomputed from state; they fire after the lift"
            );
        }
        Ok(())
    }

    /// Runs the steps a safe mode still owes once the settings are read,
    /// then sleeps until safe mode or a restore epoch changes, at most a
    /// minute, until `stop` is set; a failed read or step is tried again
    /// after [`crate::scheduler::TICK`].
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let Some(wake) = Wake::after_first_read(
            ferrotask_store::wake::RECOVERY,
            self.settings.read(),
            &mut stop,
            &self.store,
        )
        .await
        else {
            return;
        };
        let mut marks = Marks::default();
        let mut rest = Duration::ZERO;
        while wake.rest(rest, &mut stop).await {
            let due = recovery::since(self.store.pool())
                .await
                .map(|since| since.is_some_and(|(mode, _)| !marks.all(mode.id)));
            let outcome = match due {
                Ok(false) => Ok(()),
                Ok(true) => self.step(&mut marks).await,
                Err(error) => Err(error.into()),
            };
            rest = match outcome {
                Ok(()) => REST,
                Err(error) => {
                    tracing::warn!(error = %error, "the recovery read failed");
                    TICK
                }
            };
        }
    }
}

/// Starts the recovery lane under the service identity and the
/// key-encryption key, when `serve` has both.
///
/// The lane opens the subjects of the tasks it records with the key, and
/// replays the journal window from the sink of the journal lane against
/// the keyring `journal` pairs it with, recording in `access`.
#[must_use]
pub fn start(
    store: &Store,
    settings: &Arc<SettingsCache>,
    credentials: &CredentialsSettings,
    kek: Option<Arc<Kek>>,
    journal: (Arc<Lane>, Arc<Keyring>),
    access: Option<AccessLog>,
    stop: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let (identity, kek, access) = (credentials.service_cdr.clone()?, kek?, access?);
    let (lane, keyring) = journal;
    let recorder = Recorder::new(
        access,
        crate::audit::system(&identity.grant.client_id),
        crate::cdr::location(Arc::clone(settings)),
    );
    let recovery = RecoveryLane {
        store: store.clone(),
        lane,
        keyring,
        settings: Arc::clone(settings),
        identity,
        kek,
        recorder,
    };
    Some(tokio::spawn(recovery.run(stop)))
}

/// Returns the lines `ferrotask restore-report` prints for `report`; they
/// name no EHR id and no clinical value.
#[must_use]
pub fn lines(report: &Report) -> Vec<String> {
    let mode = report.safe_mode;
    let mut lines = vec![format!(
        "ferrotask: safe mode {} entered at {} by {}, replay window {} to {}",
        mode.id,
        report.entered_at,
        mode.entered_by.name(),
        mode.window_store_seq,
        mode.window_sink_seq
    )];
    lines.push(match &report.epoch {
        Some(epoch) => format!(
            "ferrotask: restore epoch {} at restore point {}, lost window to {}, {} published heads superseded",
            epoch.id,
            epoch.restore_point,
            epoch.window_end,
            epoch.superseded.len()
        ),
        None => "ferrotask: no restore epoch yet; run restore-anchor before the lift".to_owned(),
    });
    lines.push(format!(
        "ferrotask: changes committed after sink entry {} and not published before the store was lost are lost; safe mode's global halt covers them",
        report.last_published_seq
    ));
    lines.push(format!(
        "ferrotask: journal replay {}",
        if report.replayed {
            "complete"
        } else {
            "pending"
        }
    ));
    for refused in &report.refused {
        lines.push(format!(
            "ferrotask:   refused entry {} ({})",
            refused.seq, refused.reason
        ));
    }
    lines.push(format!(
        "ferrotask: erasure replay {}, {} feed erase events pending",
        if report.erasure_replay_complete {
            "complete"
        } else {
            "pending"
        },
        report.erase_events_pending
    ));
    for (seq, key_id) in &report.erasure_missing {
        lines.push(format!(
            "ferrotask:   erasure entry {seq} names subject key {key_id}, which the restored store does not hold; make the request again by EHR id"
        ));
    }
    lines.push(format!(
        "ferrotask: {} engine commit points held",
        report.held_commit_points.len()
    ));
    for point in &report.held_commit_points {
        lines.push(format!("ferrotask:   held commit point {point}"));
    }
    lines.push(match report.rearmed {
        Some(rearmed) => format!(
            "ferrotask: timers recomputed from state: {} timers armed over {} executions not ended; they fire after the lift",
            rearmed.timers, rearmed.executions
        ),
        None => "ferrotask: timers not yet recomputed from state".to_owned(),
    });
    lines.push(format!(
        "ferrotask: {} artefact uploads refused for a changed OPT",
        report.changed_opt_artefacts.len()
    ));
    for artefact in &report.changed_opt_artefacts {
        lines.push(format!(
            "ferrotask:   artefact {} refused: the CDR serves one of its templates with another hash, so a deployment that names it serves nothing",
            hex::encode(artefact)
        ));
    }
    lines.push(format!(
        "ferrotask: {} lost executions, the record {}",
        report.lost_executions.len(),
        if report.lost_record_signed {
            "signed"
        } else {
            "not signed: run restore-anchor --lost-instances"
        }
    ));
    for execution in &report.lost_executions {
        lines.push(format!("ferrotask:   lost execution {execution}"));
    }
    for superseded in &report.superseded {
        lines.push(format!(
            "ferrotask:   entry {} ({}) superseded by fork record {}; make it again if still wanted",
            superseded.seq, superseded.role, superseded.fork_record
        ));
    }
    lines.extend(report.accepted_gaps.iter().map(gap_line));
    lines.push(sink_line(report.sink_read.as_ref()));
    lines
}

/// The restore report's line on the last reading of the whole sink.
fn sink_line(read: Option<&SinkRead>) -> String {
    match read {
        None => "ferrotask: journal sink not yet read to its end".to_owned(),
        Some(SinkRead {
            refusal: Some(refusal),
            ..
        }) => format!("ferrotask: the lift is refused: {refusal}"),
        Some(SinkRead { highest, .. }) => format!(
            "ferrotask: journal sink read to its end at entry {}; what is newer is read within a minute",
            highest.unwrap_or(0)
        ),
    }
}

/// The restore report's line on a gap of the journal a person accepted.
fn gap_line(gap: &AcceptedGap) -> String {
    let since = gap.silent_from.as_deref().map_or_else(
        || "which erasures its unverified entries ask for".to_owned(),
        |from| format!("what was erased from {from} until then"),
    );
    format!(
        "ferrotask: entry {}: {} (as typed) accepted that nothing says {since}, because: {}; make each request of that time again from your own register",
        gap.seq, gap.accepted_by, gap.reason
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ferrotask_cdr::commit::lost;
    use ferrotask_store::journal::safe_mode::{EnteredBy, SafeMode};
    use ferrotask_store::recovery::{Rearmed, Report};

    use super::{lines, scopes};

    #[test]
    fn the_report_names_each_artefact_refused_for_a_changed_opt() {
        let report = Report {
            safe_mode: SafeMode {
                id: 1,
                journal_seq: 9,
                window_store_seq: 5,
                window_sink_seq: 8,
                entered_by: EnteredBy::RestoreEpoch,
            },
            entered_at: jiff::Timestamp::UNIX_EPOCH,
            epoch: None,
            lost_record_signed: false,
            replayed: true,
            refused: Vec::new(),
            last_published_seq: 8,
            erasure_replay_complete: false,
            erasure_missing: Vec::new(),
            erase_events_pending: 0,
            held_commit_points: Vec::new(),
            rearmed: None,
            changed_opt_artefacts: vec![[0xab; 32]],
            lost_executions: Vec::new(),
            superseded: Vec::new(),
            accepted_gaps: Vec::new(),
            sink_read: None,
        };
        let printed = lines(&report).join("\n");
        assert!(
            printed.contains("1 artefact uploads refused for a changed OPT"),
            "{printed}"
        );
        assert!(printed.contains(&format!("artefact {} refused", "ab".repeat(32))));
    }

    #[test]
    fn the_report_states_whether_the_timers_were_recomputed() {
        let mut report = Report {
            safe_mode: SafeMode {
                id: 1,
                journal_seq: 9,
                window_store_seq: 5,
                window_sink_seq: 8,
                entered_by: EnteredBy::RestoreEpoch,
            },
            entered_at: jiff::Timestamp::UNIX_EPOCH,
            epoch: None,
            lost_record_signed: false,
            replayed: true,
            refused: Vec::new(),
            last_published_seq: 8,
            erasure_replay_complete: false,
            erasure_missing: Vec::new(),
            erase_events_pending: 0,
            held_commit_points: Vec::new(),
            rearmed: None,
            changed_opt_artefacts: Vec::new(),
            lost_executions: Vec::new(),
            superseded: Vec::new(),
            accepted_gaps: Vec::new(),
            sink_read: None,
        };
        assert!(
            lines(&report).contains(&"ferrotask: timers not yet recomputed from state".to_owned())
        );
        report.rearmed = Some(Rearmed {
            executions: 3,
            timers: 7,
        });
        let printed = lines(&report).join("\n");
        assert!(
            printed.contains(
                "timers recomputed from state: 7 timers armed over 3 executions not ended"
            ),
            "{printed}"
        );
    }

    #[test]
    fn the_lost_read_asks_for_its_query_and_read_on_each_commit_template() {
        let templates: BTreeSet<String> = ["b.v1", "a.v1"].map(str::to_owned).into();
        assert_eq!(
            format!(
                "system/aql-{}.crs system/composition-a.v1.r system/composition-b.v1.r",
                lost::query().query().name()
            ),
            scopes(&templates)
        );
    }

    #[tokio::test]
    async fn the_recovery_lane_runs_no_round_before_the_first_read() {
        let cache = crate::settings::snapshot::SettingsCache::unread().await;
        let store = cache.store().clone();
        let lane = super::RecoveryLane {
            lane: crate::journal::Lane::invented(&store),
            store,
            keyring: crate::journal::invented_keyring(),
            settings: std::sync::Arc::clone(&cache),
            identity: crate::config::credentials::PrivacyCdr::invented(),
            kek: std::sync::Arc::new(
                ferrotask_store::seal::Kek::new("kek-a", &[0x4b; 32]).unwrap(),
            ),
            recorder: crate::audit::cdr::Recorder::new(
                crate::audit::AccessLog::refusing(),
                crate::audit::system("ferrotask-test"),
                crate::cdr::location(std::sync::Arc::clone(&cache)),
            ),
        };
        let (stopping, stop) = tokio::sync::watch::channel(false);
        crate::settings::snapshot::assert_waits_for_the_first_read(
            &cache,
            &stopping,
            lane.run(stop),
        );
    }
}
