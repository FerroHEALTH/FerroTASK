// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The start of a container, serialised across the host by the start lock.

use super::{HarnessError, PinnedImage, READINESS_BUDGET, container_error};
use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::Duration;
use testcontainers::core::{ExecCommand, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ContainerRequest, GenericImage, ImageExt};

/// The file every harness in every process on the host locks while the
/// container runtime creates and starts a container.
const START_LOCK: &str = "ferrotask-testkit-container-start.lock";

/// How long a start waits for [`START_LOCK`] before it gives up.
const START_LOCK_BUDGET: Duration = Duration::from_secs(120);

/// How long a start sleeps between two attempts at [`START_LOCK`].
const START_LOCK_INTERVAL: Duration = Duration::from_millis(20);

/// Starts `request` and returns the container once it meets `ready`.
///
/// The container runtime is asked to create and start the container while
/// this process holds [`START_LOCK`], and the lock is released before the
/// wait for `ready`, so starts on the host are serialised and readiness
/// waits run side by side.
///
/// # Errors
///
/// Returns [`HarnessError::StartLock`] or [`HarnessError::StartLockBusy`]
/// when the lock cannot be taken, [`HarnessError::Container`] when the
/// container runtime refuses the container or it turns unhealthy, and
/// [`HarnessError::NotReady`] when it does not meet `ready` in time.
pub(crate) async fn start(
    image: PinnedImage,
    request: ContainerRequest<GenericImage>,
    ready: Vec<WaitFor>,
) -> Result<ContainerAsync<GenericImage>, HarnessError> {
    // NOTE: no specification governs this: our own design. Podman picks a
    // published port at create and binds it at start, so two creates in
    // flight across test processes can be handed the same port.
    let lock = take_start_lock(&std::env::temp_dir().join(START_LOCK), START_LOCK_BUDGET).await?;
    let started = request.with_ready_conditions(Vec::new()).start().await;
    drop(lock);
    let container = started.map_err(|source| container_error(image, source))?;
    if !ready.is_empty() {
        let wait =
            container.exec(ExecCommand::new(["true"]).with_container_ready_conditions(ready));
        tokio::time::timeout(READINESS_BUDGET, wait)
            .await
            .map_err(|_elapsed| HarnessError::NotReady {
                url: image.reference(),
                budget: READINESS_BUDGET,
            })?
            .map_err(|source| container_error(image, source))?;
    }
    Ok(container)
}

/// Takes an exclusive lock on the file at `path`, released when the
/// returned file is dropped or the process exits.
async fn take_start_lock(path: &Path, budget: Duration) -> Result<File, HarnessError> {
    let file = File::create(path).map_err(|source| HarnessError::StartLock {
        path: path.to_owned(),
        source,
    })?;
    let deadline = std::time::Instant::now().checked_add(budget);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(source)) => {
                return Err(HarnessError::StartLock {
                    path: path.to_owned(),
                    source,
                });
            }
        }
        if deadline.is_none_or(|deadline| std::time::Instant::now() >= deadline) {
            return Err(HarnessError::StartLockBusy {
                path: path.to_owned(),
                budget,
            });
        }
        tokio::time::sleep(START_LOCK_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::take_start_lock;
    use crate::containers::HarnessError;
    use std::time::Duration;

    #[tokio::test]
    async fn a_start_lock_is_held_against_every_other_taker_until_it_is_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("start.lock");
        let held = take_start_lock(&path, Duration::ZERO).await.unwrap();
        assert!(
            matches!(
                take_start_lock(&path, Duration::from_millis(100)).await,
                Err(HarnessError::StartLockBusy { .. })
            ),
            "a second taker waits for the holder"
        );
        drop(held);
        assert!(
            take_start_lock(&path, Duration::ZERO).await.is_ok(),
            "the lock is free once its holder drops it"
        );
    }
}
