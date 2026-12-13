// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The step after each group member an erasure ended, which the
//! scheduler runs under the service identity so the group's aggregate
//! state follows (`docs/architecture.md` section 8.5). No specification
//! governs this: our own design.

use ferrotask_store::erasure::settle;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::Recording;
use sqlx::PgConnection;
use tokio::sync::watch;

use super::{Applied, AppliedError, BATCH, DATA_CATEGORY, Scheduler, answers, claim_now};

impl Applied {
    pub(super) async fn step_after(
        &self,
        tx: &mut PgConnection,
        erased: settle::Erased,
        at: ClaimInstant,
    ) -> Result<(), AppliedError> {
        let (service, answers) = self.acting()?;
        let key = self.key(tx, erased.execution_id, &[]).await?;
        let now = claim_now(tx, at).await?;
        let recording = Recording {
            data_category: DATA_CATEGORY,
            subject: key.as_deref(),
            service: Some(&service.client_id),
            keyring: self.keyring.as_ref(),
        };
        settle::member(tx, answers, erased, &now, recording).await?;
        Ok(())
    }
}

impl Scheduler {
    /// Runs the step after each group member an erasure ended, one
    /// transaction each, until none is queued, [`BATCH`] have run, one
    /// fails or `stop` is set; a member whose step fails stays queued. A
    /// step that misses a CDR answer is rolled back, the answers are
    /// fetched with no transaction open, and it runs again.
    pub(super) async fn settle_erased(
        &self,
        at: ClaimInstant,
        stop: &watch::Receiver<bool>,
        fetches: &mut usize,
    ) {
        let mut settled = 0;
        while settled < BATCH && !*stop.borrow() {
            match answers::counting(self.settle_one(at)).await {
                Ok(Some(true)) => settled += 1,
                Ok(Some(false)) if self.fetched(fetches).await => {}
                Ok(_) => return,
                Err(error) => {
                    tracing::warn!(error = %error, "an erased member's step failed; it stays for the next tick");
                    return;
                }
            }
        }
    }

    /// One transaction of [`Self::settle_erased`]: `None` when none is
    /// queued, `Some(false)` when the step missed a CDR answer and was
    /// rolled back.
    async fn settle_one(
        &self,
        at: ClaimInstant,
    ) -> Result<Option<bool>, Box<dyn std::error::Error + Send + Sync>> {
        let mut tx = self.store.pool().begin().await?;
        let Some(erased) = settle::due(&mut tx, 1).await?.pop() else {
            return Ok(None);
        };
        let missed = answers::missed();
        let settled = self.effect.settle(&mut tx, erased, at).await;
        if answers::missed() > missed {
            tx.rollback().await?;
            return Ok(Some(false));
        }
        settled?;
        tx.commit().await?;
        Ok(Some(true))
    }
}
