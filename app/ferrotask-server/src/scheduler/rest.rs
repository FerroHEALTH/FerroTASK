// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scheduler's loop: ticks while work is due, then sleeps until the
//! next due instant, which one statement reads, and wakes early when the
//! store notifies a change (#1000). No specification governs this: our own
//! design.

use std::time::Duration;

use ferrotask_store::timer::{self, ClaimInstant};
use tokio::sync::watch;

use super::{Scheduler, TICK};
use crate::wake::Wake;

/// The longest a scheduler at rest sleeps when nothing falls due sooner: a
/// bound on a wake-up no notification brings, such as a halt a fork
/// resolution supersedes.
const REST: Duration = Duration::from_secs(60);

impl Scheduler {
    /// Ticks by the database clock until `stop` is set, then returns once
    /// the firing in hand has committed or rolled back. A tick that stops
    /// at its limit is followed by the next at once; once a tick has
    /// drained the due timers and holds, the loop sleeps until the next due
    /// instant, at most a minute, and wakes early when the store notifies
    /// a change.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let wake = Wake::follow(&self.store, timer::DUE_CHANNEL, TICK);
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
            let rest = self.rest().await;
            tokio::select! {
                () = tokio::time::sleep(rest) => {}
                () = wake.woken() => {}
                changed = stop.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// How long the loop may sleep after a drained tick: until the earliest
    /// instant something it does falls due, [`TICK`] while due work is held
    /// (a halt, safe mode, a lease), and at most [`REST`].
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
        match due.map(|due| due.duration_since(next.now)) {
            _ if marked => TICK,
            None => REST,
            Some(left) => Duration::try_from(left)
                .ok()
                .filter(|left| !left.is_zero())
                .map_or(TICK, |left| left.min(REST)),
        }
    }
}
