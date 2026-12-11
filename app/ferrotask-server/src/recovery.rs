// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery lane of `serve` after a restore (`docs/architecture.md`
//! section 25.1, step 6), and the restore report's lines.
//!
//! In a safe mode whose restore epoch is written, the lane asks the CDR
//! once, under the service identity, for every commit key committed since
//! the epoch's restore point, and records each execution the store does
//! not hold as lost, for `restore-anchor --lost-instances` to sign. Its
//! token asks for the lost-execution query and for read on each template a
//! commit point of the store names, since a query returns only the
//! compositions a read scope covers. The engine commit points themselves
//! are reconciled by the commit lane, which in safe mode only asks the CDR
//! for each key and holds what it does not find (section 9.4). No
//! specification governs this: our own design.

use std::collections::BTreeSet;
use std::sync::Arc;

use ferrohealth_smart::client::ClientCredentials;
use ferrohealth_smart::scope::{ScopeError, ScopeSet};
use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr};
use ferrotask_cdr::commit::lost::{self, LostError};
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_store::recovery::{self, RecoveryError, Report};
use ferrotask_store::store::Store;
use tokio::sync::watch;
use uuid::Uuid;

use crate::config::credentials::CredentialsSettings;
use crate::settings::snapshot::SettingsCache;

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
    /// A template id is no scope token.
    #[error("a commit template id is no scope token")]
    Scope(#[source] ScopeError),
    /// The service identity's token source does not build.
    #[error("the service identity's token source does not build")]
    Token(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The CDR client does not build.
    #[error("the CDR client does not build")]
    Client(#[source] ferrotask_cdr::adapter::BuildError),
    /// The query could not be registered.
    #[error("the lost-execution query could not be registered")]
    Register(#[source] ferrotask_cdr::error::CdrError),
    /// The CDR's answer did not read.
    #[error(transparent)]
    Lost(#[from] LostError),
}

/// Returns the scopes the lost-execution read asks for: its query and read
/// on each of `templates`.
#[must_use]
pub fn scopes(templates: &BTreeSet<String>) -> String {
    let mut scopes = vec![format!("system/aql-{}.s", lost::query().query().name())];
    scopes.extend(
        templates
            .iter()
            .map(|template| format!("system/composition-{template}.r")),
    );
    scopes.join(" ")
}

/// Records and returns the executions the restore lost.
///
/// They are the executions the CDR shows committed since the restore point
/// of the safe mode in effect that `store` does not hold; `None` outside
/// safe mode, before the epoch, or once `read` names this safe mode.
///
/// # Errors
///
/// Returns [`RecoveryLaneError`] when the store, the client or the CDR
/// refuses; nothing is recorded as read, so the next call tries again.
pub async fn find_lost<P>(
    store: &Store,
    cdr: &P,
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
    cdr.register_query(&lost::query())
        .await
        .map_err(RecoveryLaneError::Register)?;
    let executions = lost::executions(cdr, since).await?;
    let recorded = recovery::record_lost(store.pool(), mode, &executions).await?;
    *read = Some(mode.id);
    Ok(Some(recorded))
}

/// The recovery lane under the service identity.
pub struct RecoveryLane {
    store: Store,
    settings: Arc<SettingsCache>,
    grant: ClientCredentials,
    config: CdrConfig,
}

impl std::fmt::Debug for RecoveryLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryLane").finish_non_exhaustive()
    }
}

impl RecoveryLane {
    /// The client under a token for the lost-execution read over the
    /// templates of the store's commit points.
    async fn client(&self) -> Result<ItsRestCdr, RecoveryLaneError> {
        let templates: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT template_id FROM commit_point ORDER BY 1")
                .fetch_all(self.store.pool())
                .await
                .map_err(RecoveryLaneError::Templates)?;
        let scopes = ScopeSet::parse(&scopes(&templates.into_iter().collect()))
            .map_err(RecoveryLaneError::Scope)?;
        let mut grant = self.grant.clone();
        grant.scope = Some(scopes);
        let token =
            ServiceToken::new(grant).map_err(|error| RecoveryLaneError::Token(Box::new(error)))?;
        ItsRestCdr::new(
            &self.config,
            crate::cdr::location(Arc::clone(&self.settings)),
            token,
        )
        .map_err(RecoveryLaneError::Client)
    }

    /// Runs a step every [`crate::scheduler::TICK`] until `stop` is set.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let mut read = None;
        loop {
            tokio::select! {
                () = tokio::time::sleep(crate::scheduler::TICK) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
            if *stop.borrow() {
                return;
            }
            let due = recovery::since(self.store.pool())
                .await
                .map(|since| since.is_some_and(|(mode, _)| read != Some(mode.id)));
            let outcome = match due {
                Ok(false) => continue,
                Ok(true) => match self.client().await {
                    Ok(cdr) => find_lost(&self.store, &cdr, &mut read).await,
                    Err(error) => Err(error),
                },
                Err(error) => Err(error.into()),
            };
            match outcome {
                Ok(Some(lost)) => tracing::warn!(
                    lost = lost.len(),
                    "the restore lost executions; restore-anchor --lost-instances signs them"
                ),
                Ok(None) => {}
                Err(error) => tracing::warn!(error = %error, "the lost-execution read failed"),
            }
        }
    }
}

/// Starts the recovery lane under the service identity, when `serve` has
/// one.
#[must_use]
pub fn start(
    store: &Store,
    settings: &Arc<SettingsCache>,
    credentials: &CredentialsSettings,
    stop: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let identity = credentials.service_cdr.clone()?;
    let lane = RecoveryLane {
        store: store.clone(),
        settings: Arc::clone(settings),
        grant: identity.grant,
        config: CdrConfig::new(*identity.tls),
    };
    Some(tokio::spawn(lane.run(stop)))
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
    lines
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ferrotask_cdr::commit::lost;
    use ferrotask_store::journal::{EnteredBy, SafeMode};
    use ferrotask_store::recovery::Report;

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
            changed_opt_artefacts: vec![[0xab; 32]],
            lost_executions: Vec::new(),
            superseded: Vec::new(),
        };
        let printed = lines(&report).join("\n");
        assert!(
            printed.contains("1 artefact uploads refused for a changed OPT"),
            "{printed}"
        );
        assert!(printed.contains(&format!("artefact {} refused", "ab".repeat(32))));
    }

    #[test]
    fn the_lost_read_asks_for_its_query_and_read_on_each_commit_template() {
        let templates: BTreeSet<String> = ["b.v1", "a.v1"].map(str::to_owned).into();
        assert_eq!(
            format!(
                "system/aql-{}.s system/composition-a.v1.r system/composition-b.v1.r",
                lost::query().query().name()
            ),
            scopes(&templates)
        );
    }
}
