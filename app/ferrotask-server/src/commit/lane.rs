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
use ferrotask_cdr::commit::point::{self};
use ferrotask_engine::backoff::Backoff;
use ferrotask_store::commit::{self as store};
use ferrotask_store::seal::Kek;
use ferrotask_store::store::Store;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

impl CommitLane {
    /// The lane over `store` under the service identity `identity`, the
    /// points' keys unwrapped under `kek`, each commit and key query
    /// recorded in `access` (`docs/architecture.md` section 11.5), an
    /// unattended score's authorisation re-checked with the CDR's
    /// `declaration` before its write (section 10.3).
    #[must_use]
    pub fn new(
        store: Store,
        settings: Arc<SettingsCache>,
        (identity, declaration): (PrivacyCdr, CdrDeclaration),
        kek: Arc<Kek>,
        access: AccessLog,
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
            cached: tokio::sync::Mutex::new(None),
        }
    }

    /// Returns the scopes a commit of `templates` asks for: the key query
    /// and the create scope of each template, with read for the key's
    /// answer.
    #[must_use]
    pub fn scopes(templates: &BTreeSet<String>) -> String {
        let mut scopes = vec![format!(
            "system/aql-{}.s",
            point::key_query().query().name()
        )];
        scopes.extend(
            templates
                .iter()
                .map(|template| format!("system/composition-{template}.cr")),
        );
        scopes.join(" ")
    }

    /// The backoff the current `cdr` runtime setting names; the defaults
    /// while no snapshot is read.
    fn backoff(&self) -> Backoff {
        let Ok(snapshot) = self.settings.current() else {
            return Backoff::default();
        };
        let cdr = &snapshot.groups().cdr;
        // NOTE: settings::validate refuses a zero and a cap below the initial delay, so a stored setting always forms a backoff.
        Backoff::new(
            Duration::from_secs(u64::from(cdr.commit_retry_initial_seconds)),
            Duration::from_secs(u64::from(cdr.commit_retry_cap_seconds)),
            cdr.commit_attempts,
        )
        .unwrap_or_default()
    }

    /// The points one replica attempts side by side, as the current `cdr`
    /// runtime setting names them; the default while no snapshot is read.
    fn in_flight(&self) -> usize {
        self.settings.current().map_or(IN_FLIGHT, |snapshot| {
            usize::try_from(snapshot.groups().cdr.commit_in_flight).unwrap_or(IN_FLIGHT)
        })
    }

    /// Attempts the due points once.
    ///
    /// # Errors
    ///
    /// Returns [`LaneError`] when the waiting templates do not read, the
    /// token or client does not build, or the pass fails.
    pub async fn tick(&self) -> Result<Vec<Attempted>, LaneError> {
        let templates = store::waiting_templates(self.store.pool()).await?;
        if templates.is_empty() {
            return Ok(Vec::new());
        }
        let scopes = ScopeSet::parse(&Self::scopes(&templates)).map_err(LaneError::Scope)?;
        let backoff = self.backoff();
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
                        .with_in_flight(in_flight),
                    );
                    *cached = Some((scopes, Arc::clone(&committer)));
                    committer
                }
            }
        };
        Ok(committer.pass().await?)
    }

    /// Runs a tick, then sleeps until the next point falls due, at most a
    /// minute, woken early when a point waits or a halt is set, until
    /// `stop` is set; a failed tick is tried again after
    /// [`crate::scheduler::TICK`].
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let wake = Wake::follow(&self.store, ferrotask_store::wake::COMMIT, TICK);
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
