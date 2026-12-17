// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the change lane reports to the health document: its last
//! `cdr_assurance_refused` answer, the feed gaps the CDR's pruning opened
//! and the templates its grant narrowed away.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError};

use ferrotask_engine::change::FeedDomain;

use crate::change::scope::NarrowedScope;

/// The last `cdr_assurance_refused` answer to a background read, which the
/// health document reads; cheap to clone, clones share one record.
#[derive(Debug, Clone, Default)]
pub struct AssuranceRefusal {
    last: Arc<std::sync::Mutex<Option<Refused>>>,
}

/// A CDR refusal as the health document names it: the status and the
/// request id, never a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The status the CDR answered.
    pub status: http::StatusCode,
    /// The request id FerroTASK sent.
    pub request_id: String,
}

impl AssuranceRefusal {
    /// Returns the last refusal, `None` once a round passed without one.
    #[must_use]
    pub fn last(&self) -> Option<Refused> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records `refused` as the last refusal, or clears it with `None`.
    pub fn set(&self, refused: Option<Refused>) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = refused;
    }
}

/// One feed gap: the domain and the oldest `seq` the CDR still held.
pub type FeedGap = (String, Option<u64>);

/// The feed gaps the CDR's pruning opened, which the health document reads.
///
/// Each stays reported until the process restarts, since it shows a
/// change-feed retention shorter than the deployment needs
/// (`docs/architecture.md` section 9.3); cheap to clone, clones share one
/// record.
#[derive(Debug, Clone, Default)]
pub struct FeedGaps {
    gaps: Arc<std::sync::Mutex<BTreeSet<FeedGap>>>,
}

impl FeedGaps {
    /// Returns every gap reported, by domain and the oldest `seq` held.
    #[must_use]
    pub fn gaps(&self) -> BTreeSet<FeedGap> {
        self.gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records that the CDR pruned `domain` after FerroTASK's position,
    /// holding `oldest_seq` as its oldest event.
    pub fn report(&self, domain: FeedDomain, oldest_seq: Option<u64>) {
        self.gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((domain.as_str().to_owned(), oldest_seq));
    }
}

/// What the change lane reports to the health document: the templates its
/// grant narrowed away and its last `cdr_assurance_refused` answer.
#[derive(Debug, Clone, Default)]
pub struct LaneHealth {
    /// The watched templates the poller's grant narrowed away.
    pub narrowed: NarrowedScope,
    /// The last `cdr_assurance_refused` answer.
    pub refusal: AssuranceRefusal,
    /// The feed gaps a `410` reported.
    pub gaps: FeedGaps,
}
