// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A lane's wake-up from the store.
//!
//! A task listens on one PostgreSQL channel and wakes the lane on each
//! notification, and on each connect and reconnect of its listener, since
//! a change may have committed while none listened. A wake that comes
//! while the lane is busy is kept until it waits, so none is lost. A lane
//! at rest sleeps until its next work falls due, at most [`REST`], or
//! until it is woken. No specification governs this: our own design.

use std::sync::Arc;
use std::time::Duration;

use ferrotask_store::store::Store;
use jiff::Timestamp;
use sqlx::postgres::PgListener;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use crate::scheduler::TICK;
use crate::settings::snapshot::first_read;

/// The longest a lane at rest sleeps when nothing falls due sooner: its
/// safety pass, a bound on a wake-up no notification brings.
pub const REST: Duration = Duration::from_secs(60);

/// How long a lane sleeps when its next work falls due `at`, read at
/// `now`: [`TICK`] once it is due, [`REST`] when nothing waits, and the
/// time left otherwise, at most [`REST`].
pub(crate) fn until(at: Option<Timestamp>, now: Timestamp) -> Duration {
    match at.map(|at| at.duration_since(now)) {
        None => REST,
        Some(left) => Duration::try_from(left)
            .ok()
            .filter(|left| !left.is_zero())
            .map_or(TICK, |left| left.min(REST)),
    }
}

/// The wake-up of one lane; dropping it stops its listener.
#[derive(Debug)]
pub(crate) struct Wake {
    notify: Arc<Notify>,
    listener: JoinHandle<()>,
}

impl Wake {
    /// Waits for `read`, the replica's first read of its settings, then
    /// listens on `channel` of `store`, connecting again every [`TICK`]
    /// while the listener cannot connect; `None` when `stop` is set first,
    /// so the lane ends having run no round ([`first_read`]).
    pub(crate) async fn after_first_read(
        read: impl Future<Output = ()>,
        stop: &mut watch::Receiver<bool>,
        store: &Store,
        channel: &'static str,
    ) -> Option<Self> {
        if !first_read(read, stop).await {
            return None;
        }
        let notify = Arc::new(Notify::new());
        let listener = tokio::spawn(listen(store.clone(), channel, TICK, Arc::clone(&notify)));
        Some(Self { notify, listener })
    }

    /// Waits for the next wake-up, or returns at once when one came since
    /// the last wait.
    pub(crate) async fn woken(&self) {
        self.notify.notified().await;
    }

    /// Sleeps `rest`, or until woken or `stop` is set, and returns whether
    /// the lane runs again.
    pub(crate) async fn rest(&self, rest: Duration, stop: &mut watch::Receiver<bool>) -> bool {
        tokio::select! {
            () = tokio::time::sleep(rest) => {}
            () = self.woken() => {}
            changed = stop.changed() => {
                if changed.is_err() {
                    return false;
                }
            }
        }
        !*stop.borrow()
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

/// Listens on `channel` and wakes `notify` until the task is aborted.
#[expect(
    clippy::infinite_loop,
    reason = "the listener runs until the Drop of its Wake aborts it"
)]
async fn listen(store: Store, channel: &'static str, retry: Duration, notify: Arc<Notify>) {
    loop {
        let mut listener = match connect(&store, channel).await {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(error = %error, channel, "a lane's listener did not connect; it is tried again");
                tokio::time::sleep(retry).await;
                continue;
            }
        };
        notify.notify_one();
        loop {
            match listener.try_recv().await {
                Ok(_notification_or_reconnect) => notify.notify_one(),
                Err(error) => {
                    tracing::warn!(error = %error, channel, "a lane's listener dropped; it connects again");
                    notify.notify_one();
                    break;
                }
            }
        }
    }
}

/// A listener on `channel` of `store`.
async fn connect(store: &Store, channel: &str) -> Result<PgListener, sqlx::Error> {
    let mut listener = PgListener::connect_with(store.pool()).await?;
    listener.listen(channel).await?;
    Ok(listener)
}
