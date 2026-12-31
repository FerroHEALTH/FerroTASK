// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit lane: its passes over the points in `intent`, under the
//! service identity.

use super::{Attempted, CommitLane, Committer, IN_FLIGHT, LaneError};
use crate::audit::AccessLog;
use crate::audit::cdr::Recorder;
use crate::config::credentials::PrivacyCdr;
use crate::declaration::CdrDeclaration;
use crate::scheduler::TICK;
use crate::settings::snapshot::SettingsCache;
use crate::wake::Wake;
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::commit::point::{self, Reads};
use ferrotask_engine::backoff::Backoff;
use ferrotask_store::commit;
use ferrotask_store::seal::Kek;
use ferrotask_store::store::Store;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

impl CommitLane {
    /// The lane over `store` under the service identity `identity`, the
    /// points' keys unwrapped under `kek`, each commit and key query
    /// recorded in `access` (`docs/architecture.md` section 11.5), a commit
    /// in flight at its subject's erasure stated in `journal` (section 8.5), an
    /// unattended score's authorisation re-checked with the CDR's
    /// `declaration` before its write (section 10.3).
    #[must_use]
    pub fn new(
        store: Store,
        settings: Arc<SettingsCache>,
        (identity, declaration): (PrivacyCdr, CdrDeclaration),
        kek: Arc<Kek>,
        (access, journal): (AccessLog, Arc<crate::journal::Lane>),
    ) -> Self {
        let recorder = Recorder::new(
            access,
            crate::audit::system(&identity.grant.client_id),
            crate::cdr::location(Arc::clone(&settings)),
        );
        let authority = crate::authority::Authority::new(declaration);
        Self {
            store,
            settings,
            identity,
            kek,
            recorder,
            authority,
            journal,
            cached: tokio::sync::Mutex::new(None),
        }
    }

    /// Returns the scopes a commit of `templates` asks for: the key query,
    /// read on each template for its answer, and create on `composition-*`.
    ///
    /// The engine commits a contribution, and the reference CDR admits one
    /// only under create on every template (FerroEHR book,
    /// `smart-app-launch.md`, "What each route requires").
    #[must_use]
    pub fn scopes(templates: &BTreeSet<String>) -> String {
        let mut scopes = vec![
            point::key_query(Reads::Every).system_scope(),
            "system/composition-*.c".to_owned(),
        ];
        scopes.extend(
            templates
                .iter()
                .map(|template| format!("system/composition-{template}.r")),
        );
        scopes.join(" ")
    }

    /// The backoff the `cdr` settings in force name.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError::Backoff`] when they form none: a zero initial
    /// delay, a cap below it or no attempt.
    fn backoff(&self) -> Result<Backoff, LaneError> {
        self.settings.in_force(|groups| {
            let cdr = &groups.cdr;
            Backoff::new(
                Duration::from_secs(u64::from(cdr.commit_retry_initial_seconds)),
                Duration::from_secs(u64::from(cdr.commit_retry_cap_seconds)),
                cdr.commit_attempts,
            )
            .map_err(LaneError::Backoff)
        })
    }

    /// The points one replica attempts side by side, as the `cdr` settings
    /// in force name them.
    fn in_flight(&self) -> usize {
        let in_flight = self.settings.in_force(|groups| groups.cdr.commit_in_flight);
        // NOTE: no specification governs this: our own design; a u32 fits a usize on every target FerroTASK builds for.
        usize::try_from(in_flight).unwrap_or(IN_FLIGHT)
    }

    /// Attempts the due points once.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError`] when the waiting templates do not read, the
    /// `cdr` settings in force form no backoff, the token or client does
    /// not build, or the pass fails.
    pub async fn tick(&self) -> Result<Vec<Attempted>, LaneError> {
        let templates = commit::waiting_templates(self.store.pool()).await?;
        if templates.is_empty() {
            return Ok(Vec::new());
        }
        let scopes = ScopeSet::parse(&Self::scopes(&templates)).map_err(LaneError::Scope)?;
        let backoff = self.backoff()?;
        let in_flight = self.in_flight();
        let committer = {
            let mut cached = self.cached.lock().await;
            match cached.as_ref() {
                Some((held, committer))
                    if *held == scopes
                        && committer.backoff == backoff
                        && committer.in_flight == in_flight =>
                {
                    Arc::clone(committer)
                }
                _ => {
                    let cdr = crate::cdr::service_cdr(
                        &self.identity,
                        &self.settings,
                        Some(scopes.clone()),
                    )?
                    .into_cdr();
                    let committer = Arc::new(
                        Committer::new(
                            self.store.clone(),
                            self.recorder.wrap(cdr),
                            &self.identity.grant.client_id,
                            Arc::clone(&self.kek),
                            backoff,
                        )
                        .with_authority(self.authority.clone())
                        .with_journal(Arc::clone(&self.journal))
                        .with_in_flight(in_flight),
                    );
                    *cached = Some((scopes, Arc::clone(&committer)));
                    committer
                }
            }
        };
        Ok(committer.pass().await?)
    }

    /// Runs a tick once the settings are read, then sleeps until the next
    /// point falls due, at most a minute, woken early when a point waits or
    /// a halt is set, until `stop` is set; a failed tick is tried again
    /// after [`crate::scheduler::TICK`].
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let Some(wake) = Wake::after_first_read(
            ferrotask_store::wake::COMMIT,
            self.settings.read(),
            &mut stop,
            &self.store,
        )
        .await
        else {
            return;
        };
        while wake.rest(self.pass_and_rest().await, &mut stop).await {}
    }

    /// Runs a tick and returns how long the lane may rest after it.
    async fn pass_and_rest(&self) -> Duration {
        match self.tick().await {
            Ok(attempted) => {
                for one in &attempted {
                    if let Err(error) = &one.result {
                        tracing::warn!(commit_id = %one.commit_id, error = %error, "a commit attempt failed");
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "the commit lane's tick failed");
                return TICK;
            }
        }
        match ferrotask_store::wake::commit(self.store.pool()).await {
            Ok(next) => crate::wake::until(next.at, next.now),
            Err(error) => {
                tracing::warn!(error = %error, "the commit lane's next due instant could not be read");
                TICK
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use std::time::Duration;

    use ferrotask_engine::backoff::{Backoff, BackoffError};
    use ferrotask_operator_api::settings::schema::Groups;
    use ferrotask_store::seal::Kek;

    use crate::audit::AccessLog;
    use crate::commit::{CommitLane, LaneError};
    use crate::config::credentials::PrivacyCdr;
    use crate::declaration::CdrDeclaration;
    use crate::settings::snapshot::{SettingsCache, assert_waits_for_the_first_read};

    /// A commit lane over `cache`.
    fn lane(cache: &Arc<SettingsCache>) -> CommitLane {
        CommitLane::new(
            cache.store().clone(),
            Arc::clone(cache),
            (PrivacyCdr::invented(), CdrDeclaration::default()),
            Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap()),
            (
                AccessLog::refusing(),
                crate::journal::Lane::invented(cache.store()),
            ),
        )
    }

    #[tokio::test]
    async fn the_commit_lane_runs_no_round_before_the_first_read() {
        let cache = SettingsCache::unread().await;
        let lane = lane(&cache);
        let (stopping, stop) = tokio::sync::watch::channel(false);
        assert_waits_for_the_first_read(&cache, &stopping, lane.run(stop));
    }

    #[tokio::test]
    async fn the_commit_lane_retries_by_the_backoff_the_settings_name() {
        let cache = SettingsCache::unread().await;
        let mut groups = Groups::default();
        groups.cdr.commit_retry_initial_seconds = 3;
        groups.cdr.commit_retry_cap_seconds = 30;
        groups.cdr.commit_attempts = 4;
        groups.cdr.commit_in_flight = 2;
        cache.serve(groups);
        let lane = lane(&cache);
        assert_eq!(
            Backoff::new(Duration::from_secs(3), Duration::from_secs(30), 4).unwrap(),
            lane.backoff().unwrap()
        );
        assert_eq!(2, lane.in_flight());
    }

    #[tokio::test]
    async fn cdr_settings_that_form_no_backoff_are_refused() {
        let cache = SettingsCache::unread().await;
        let mut groups = Groups::default();
        groups.cdr.commit_retry_initial_seconds = 0;
        cache.serve(groups);
        assert!(
            matches!(
                lane(&cache).backoff(),
                Err(LaneError::Backoff(BackoffError::ZeroInitial))
            ),
            "a zero initial delay forms no backoff and is never replaced by a default"
        );
    }
}
