// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scheduler's loop: ticks while work is due, then sleeps until the
//! next due instant, which one statement reads, and wakes early when the
//! store notifies a change (#1000). No specification governs this: our own
//! design.

use std::sync::Arc;
use std::time::Duration;

use ferrotask_store::timer::{self, ClaimInstant};
use tokio::sync::watch;

use super::{Scheduler, TICK};
use crate::settings::snapshot::SettingsCache;
use crate::wake::{self, Wake};

impl Scheduler {
    /// Ticks by the database clock, once `settings` are read, until `stop`
    /// is set, then returns once the firing in hand has committed or rolled
    /// back. A tick that stops at its limit is followed by the next at
    /// once; once a tick has drained the due timers and holds, the loop
    /// sleeps until the next due instant, at most a minute, and wakes early
    /// when the store notifies a change.
    pub async fn run(self, settings: Arc<SettingsCache>, mut stop: watch::Receiver<bool>) {
        let Some(wake) =
            Wake::after_first_read(timer::DUE_CHANNEL, settings.read(), &mut stop, &self.store)
                .await
        else {
            return;
        };
        loop {
            loop {
                if *stop.borrow() {
                    return;
                }
                let tick = self.tick(ClaimInstant::Database, &stop).await;
                if tick.drained || tick.stopped.is_some() || tick.expiry_stopped.is_some() {
                    break;
                }
            }
            if !wake.rest(self.rest().await, &mut stop).await {
                return;
            }
        }
    }

    /// How long the loop may sleep after a drained tick: until the earliest
    /// instant something it does falls due, [`TICK`] while due work is held
    /// (a halt, safe mode, a lease), and at most [`wake::REST`].
    async fn rest(&self) -> Duration {
        let next = match timer::next(self.store.pool()).await {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(error = %error, "the scheduler's next due instant could not be read");
                return TICK;
            }
        };
        let mut due = next.due;
        let mut marked = next.erased;
        if self.rereader.is_some() {
            due = due.into_iter().chain(next.stale).min();
            marked |= next.reread;
        }
        if self.reevaluator.is_some() {
            marked |= next.reevaluation;
        }
        if marked {
            TICK
        } else {
            wake::until(due, next.now)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::journal::Lane;
    use crate::scheduler::Scheduler;
    use crate::settings::snapshot::{SettingsCache, assert_waits_for_the_first_read};

    #[tokio::test]
    async fn the_scheduler_runs_no_tick_before_the_first_read() {
        let cache = SettingsCache::unread().await;
        let store = cache.store().clone();
        let scheduler = Scheduler::applying(store.clone(), Lane::invented(&store), None, None);
        let (stopping, stop) = tokio::sync::watch::channel(false);
        assert_waits_for_the_first_read(&cache, &stopping, scheduler.run(Arc::clone(&cache), stop));
    }
}
