// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Change detection: what changed on the CDR, as the scheduler re-evaluates
//! it (`docs/architecture.md` section 9.3).
//!
//! ITS-REST 1.1.0 defines no subscription or change feed. FerroTASK reads
//! the reference CDR's change feed where the deployment has one, an
//! extension of that CDR, and polls with AQL over
//! `commit_audit/time_committed` where it does not. Both readers hand the
//! same [`ChangeEvent`] to the store's change sink, which moves FerroTASK's
//! own position in the transaction that applies the events. [`ChangeFeed`]
//! is the port of the feed extension: a read after a position, which moves
//! nothing on the CDR, and an acknowledgement, which moves the CDR's cursor
//! for FerroTASK's reader. Delivery is at least once on both readers, so
//! whatever consumes an event takes it again without effect. [`poll`] is
//! the AQL poller's one stored query and its reading, [`watch`] the watched
//! data requirements, and [`reread`] the conditions a variable read again
//! re-evaluates. No
//! specification governs this: our own design over the reference CDR's
//! outbox feed (FerroEHR book, `beyond-core/outbox-feed.md`).

pub mod arming;
pub mod poll;
pub mod reread;
pub mod watch;

use std::fmt;
use std::future::Future;

use crate::cdr::{ContributionUid, EhrId};

/// One of the CDR's feed domains, each with its own `seq` and cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FeedDomain {
    /// EHR, composition, folder and contribution commits, and EHR erasures.
    Clinical,
    /// Demographic commits, which FerroTASK acknowledges without action.
    Party,
}

impl FeedDomain {
    /// Both domains, clinical first.
    pub const ALL: [Self; 2] = [Self::Clinical, Self::Party];

    /// Returns the domain as the feed and `feed_position` name it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clinical => "clinical",
            Self::Party => "party",
        }
    }
}

impl fmt::Display for FeedDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What an event records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// A commit: a contribution changed the versioned objects it lists.
    Commit,
    /// An erasure tombstone: the CDR physically deleted the EHR or party
    /// (GDPR Art 19).
    Erase,
}

/// One versioned object an event changed.
#[derive(Clone, PartialEq, Eq)]
pub struct ChangedVersion {
    /// The versioned object's id; `None` for an EHR's erasure tombstone,
    /// which names the EHR and no versioned object.
    pub vo_id: Option<String>,
    /// The RM type name, such as `COMPOSITION` or `EHR_STATUS`.
    pub kind: String,
    /// The composition's operational template, if any.
    pub template_id: Option<String>,
    /// The openEHR audit change-type code, such as `249`, or `erase`.
    pub change_type: String,
}

impl fmt::Debug for ChangedVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangedVersion")
            .field("kind", &self.kind)
            .field("template_id", &self.template_id)
            .field("change_type", &self.change_type)
            .finish_non_exhaustive()
    }
}

/// One change on the CDR: a commit or an erasure, naming its EHR and the
/// versioned objects it changed and never their content.
#[derive(Clone, PartialEq, Eq)]
pub struct ChangeEvent {
    /// The domain it was read from.
    pub domain: FeedDomain,
    /// Its place in that domain's outbox; `None` for an event the AQL poller
    /// found, which has no outbox.
    pub seq: Option<u64>,
    /// Whether it is a commit or an erasure.
    pub kind: EventKind,
    /// The EHR; `None` for a demographic change.
    pub ehr_id: Option<EhrId>,
    /// The contribution; `None` for an erasure.
    pub contribution: Option<ContributionUid>,
    /// The commit instant as the CDR wrote it (RFC 3339); `None` for an
    /// erasure.
    pub committed_at: Option<String>,
    /// The versioned objects it changed.
    pub versions: Vec<ChangedVersion>,
}

impl fmt::Debug for ChangeEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangeEvent")
            .field("domain", &self.domain)
            .field("seq", &self.seq)
            .field("kind", &self.kind)
            .field("versions", &self.versions)
            .finish_non_exhaustive()
    }
}

/// What a feed read answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedRead {
    /// The events after the position, in `seq` order, at most the limit;
    /// empty when there are none.
    Page(Vec<ChangeEvent>),
    /// The CDR pruned events after the position, so the reader lost them.
    Pruned {
        /// The oldest `seq` the outbox still holds; `None` for an empty
        /// outbox.
        oldest_seq: Option<u64>,
    },
    /// The CDR has no feed, or no grant in force names the reader: the
    /// deployment polls with AQL instead.
    Unavailable,
}

/// The reference CDR's change feed under FerroTASK's reader, an extension
/// of that CDR.
pub trait ChangeFeed {
    /// A call that did not reach an answer the feed states.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Reads at most `limit` events of `domain` after `after`, or after the
    /// CDR's cursor for the reader when `after` is `None`; moves nothing.
    fn read(
        &self,
        domain: FeedDomain,
        after: Option<u64>,
        limit: u32,
    ) -> impl Future<Output = Result<FeedRead, Self::Error>> + Send;

    /// Moves the CDR's cursor for the reader in `domain` to `last_seq`.
    fn acknowledge(
        &self,
        domain: FeedDomain,
        last_seq: u64,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}
