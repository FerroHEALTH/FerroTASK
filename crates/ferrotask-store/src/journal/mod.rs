// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The control-plane journal (`docs/architecture.md` sections 8.1, 8.5 and
//! 25.1).
//!
//! A control-plane change writes its row, one `journal_outbox` row and the
//! new `journal_head` in one transaction ([`append`]). The sequence comes
//! from one transaction-level advisory lock taken before `journal_head` is
//! read, so sequence numbers are gap-free and journal order is commit
//! order. The entry is framed with its sequence, the previous entry's hash,
//! the cluster identity and the signing role, signed with the acting role's
//! journal key, and hashed with SHA-256. Each entry type is accepted only
//! under the key of the role allowed to write it ([`EntryType::role`]).
//!
//! [`publish`] appends the committed rows to the out-of-store sink in
//! sequence order under the sink lock and stops at a fork, [`check`]
//! compares the store with its cluster identity and the sink, [`fork`]
//! resolves a fork under the signer key, [`replay`] applies a safe mode's
//! replay window from the sink, and [`segment`] writes the segment anchor
//! and the state checkpoint and verifies the remaining chain. No
//! specification governs this: our own design.

pub mod check;
pub mod fork;
pub mod publish;
pub mod replay;
pub mod segment;

use std::sync::Mutex;

use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::sink::record::HeadRecord;

/// The advisory lock that allocates journal sequence numbers.
pub const SEQUENCE_LOCK: i64 = 0x4654_4a4f_5552_4e01;

/// The signature algorithm id every outbox row and sink record names.
pub const SIGNATURE_ALGORITHM: &str = "openpgp-v6-id30";

/// The hash algorithm of every entry hash and previous hash.
pub const HASH_ALGORITHM: &str = "sha-256";

/// The role whose journal key signs an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SigningRole {
    /// The application role: `serve` and `migrate`.
    Application,
    /// The privacy role.
    Privacy,
    /// The signer role.
    Signer,
}

impl SigningRole {
    /// Returns the role as the outbox names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Application => "application",
            Self::Privacy => "privacy",
            Self::Signer => "signer",
        }
    }

    /// Returns the role `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        [Self::Application, Self::Privacy, Self::Signer]
            .into_iter()
            .find(|role| role.name() == name)
    }
}

/// The type of a journal entry, the `type` member of its JSON object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EntryType {
    /// An artefact upload with its canonical bytes and OPT hashes.
    ArtefactUpload,
    /// An approval.
    Approval,
    /// A retirement.
    Retirement,
    /// A grant enabled.
    GrantEnabled,
    /// A grant withdrawn.
    GrantWithdrawn,
    /// A Task Planning definition's lifecycle move.
    LifecycleState,
    /// A halt set, the global halt included.
    Halt,
    /// A halt released.
    HaltRelease,
    /// An operator's release or discard of a commit point a halt held.
    CommitPointDecision,
    /// Safe mode entered.
    SafeModeEntered,
    /// Safe mode lifted.
    SafeModeLifted,
    /// A `deployment` change.
    Deployment,
    /// A `user_mapping` proposal.
    UserMappingProposal,
    /// A `user_mapping` approval.
    UserMappingApproval,
    /// A `user_mapping` retirement.
    UserMappingRetirement,
    /// A runtime setting's proposal, approval, refusal or withdrawal.
    Setting,
    /// The seed of the runtime settings.
    SettingsSeed,
    /// A settings migration.
    SettingsMigration,
    /// An erasure request from a CDR `erase` event.
    ErasureRequestFromEvent,
    /// A `worklist_priority` reset.
    PriorityReset,
    /// A `worklist_priority` pin clear.
    PinClear,
    /// A contest of a score.
    Contest,
    /// A reviewer's outcome.
    ReviewOutcome,
    /// A reviewer's outcome on a contested score.
    ContestedScoreReview,
    /// A privacy-role erasure request.
    ErasureRequest,
    /// A candidate's confirmation.
    CandidateConfirmed,
    /// A candidate's dismissal.
    CandidateDismissed,
    /// The completion of `erasure replay`.
    ErasureReplayComplete,
    /// A restore epoch.
    RestoreEpoch,
    /// A restore epoch's lost-instance record.
    LostInstances,
    /// The fork record of `journal resolve-fork`.
    ForkRecord,
    /// A segment anchor, which opens a sink segment.
    SegmentAnchor,
    /// The state checkpoint after a segment anchor.
    StateCheckpoint,
}

impl EntryType {
    /// Every entry type.
    pub const ALL: [Self; 33] = [
        Self::ArtefactUpload,
        Self::Approval,
        Self::Retirement,
        Self::GrantEnabled,
        Self::GrantWithdrawn,
        Self::LifecycleState,
        Self::Halt,
        Self::HaltRelease,
        Self::CommitPointDecision,
        Self::SafeModeEntered,
        Self::SafeModeLifted,
        Self::Deployment,
        Self::UserMappingProposal,
        Self::UserMappingApproval,
        Self::UserMappingRetirement,
        Self::Setting,
        Self::SettingsSeed,
        Self::SettingsMigration,
        Self::ErasureRequestFromEvent,
        Self::PriorityReset,
        Self::PinClear,
        Self::Contest,
        Self::ReviewOutcome,
        Self::ContestedScoreReview,
        Self::ErasureRequest,
        Self::CandidateConfirmed,
        Self::CandidateDismissed,
        Self::ErasureReplayComplete,
        Self::RestoreEpoch,
        Self::LostInstances,
        Self::ForkRecord,
        Self::SegmentAnchor,
        Self::StateCheckpoint,
    ];

    /// Returns the type as an entry names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ArtefactUpload => "artefact_upload",
            Self::Approval => "approval",
            Self::Retirement => "artefact_retired",
            Self::GrantEnabled => "grant_enabled",
            Self::GrantWithdrawn => "grant_withdrawn",
            Self::LifecycleState => "lifecycle_state",
            Self::Halt => "halt",
            Self::HaltRelease => "halt_release",
            Self::CommitPointDecision => "commit_point_decision",
            Self::SafeModeEntered => "safe_mode_entered",
            Self::SafeModeLifted => "safe_mode_lifted",
            Self::Deployment => "deployment",
            Self::UserMappingProposal => "user_mapping_proposal",
            Self::UserMappingApproval => "user_mapping_approval",
            Self::UserMappingRetirement => "user_mapping_retirement",
            Self::Setting => "setting",
            Self::SettingsSeed => "settings_seed",
            Self::SettingsMigration => "settings_migration",
            Self::ErasureRequestFromEvent => "erasure_request_event",
            Self::PriorityReset => "priority_reset",
            Self::PinClear => "pin_clear",
            Self::Contest => "contest",
            Self::ReviewOutcome => "review_outcome",
            Self::ContestedScoreReview => "contested_score_review",
            Self::ErasureRequest => "erasure_request",
            Self::CandidateConfirmed => "candidate_confirmed",
            Self::CandidateDismissed => "candidate_dismissed",
            Self::ErasureReplayComplete => "erasure_replay_complete",
            Self::RestoreEpoch => "restore_epoch",
            Self::LostInstances => "lost_instances",
            Self::ForkRecord => "fork_record",
            Self::SegmentAnchor => "segment_anchor",
            Self::StateCheckpoint => "state_checkpoint",
        }
    }

    /// Returns the type `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Returns the one role whose journal key may sign the type (the table
    /// of section 8.5).
    #[must_use]
    pub const fn role(self) -> SigningRole {
        match self {
            Self::ErasureRequest
            | Self::CandidateConfirmed
            | Self::CandidateDismissed
            | Self::ErasureReplayComplete => SigningRole::Privacy,
            Self::RestoreEpoch
            | Self::LostInstances
            | Self::ForkRecord
            | Self::SegmentAnchor
            | Self::StateCheckpoint => SigningRole::Signer,
            _ => SigningRole::Application,
        }
    }

    /// Returns whether the type is taken in safe mode before the journal
    /// replay: a halt and the recovery steps (section 25.1).
    #[must_use]
    pub const fn before_replay(self) -> bool {
        matches!(
            self,
            Self::Halt
                | Self::SafeModeEntered
                | Self::RestoreEpoch
                | Self::LostInstances
                | Self::ForkRecord
        )
    }

    /// Returns whether the type is taken in safe mode once the journal
    /// replay is complete: the erasure steps of the recovery, the feed's
    /// `erase` events among them, and the lift (section 25.1, step 3).
    #[must_use]
    pub const fn after_replay(self) -> bool {
        matches!(
            self,
            Self::ErasureRequest
                | Self::ErasureRequestFromEvent
                | Self::CandidateConfirmed
                | Self::CandidateDismissed
                | Self::ErasureReplayComplete
                | Self::SafeModeLifted
        )
    }

    /// Returns whether the type is taken while the sink cannot be written:
    /// a halt and a safe mode entry (section 8.5).
    #[must_use]
    pub const fn during_outage(self) -> bool {
        matches!(self, Self::Halt | Self::SafeModeEntered)
    }

    /// Reads the type of the entry object `entry`.
    ///
    /// # Errors
    ///
    /// Returns [`JournalError::Frame`] for an entry that is no JSON object
    /// and [`JournalError::UnknownType`] for a `type` this build does not
    /// know.
    pub fn of(entry: &serde_json::value::RawValue) -> Result<Self, JournalError> {
        #[derive(serde::Deserialize)]
        struct Typed {
            #[serde(rename = "type")]
            kind: String,
        }
        let typed: Typed = serde_json::from_str(entry.get()).map_err(JournalError::Frame)?;
        Self::named(&typed.kind).ok_or(JournalError::UnknownType)
    }
}

/// A role's journal key: an RFC 9980 ML-DSA-65+Ed25519 key that signs each
/// entry its role writes.
pub trait JournalSigner: Send + Sync {
    /// Returns the role the key signs for.
    fn role(&self) -> SigningRole;

    /// Returns the key's 32-byte v6 fingerprint.
    fn fingerprint(&self) -> [u8; 32];

    /// Returns the binary `OpenPGP` v6 signature packet over `entry`.
    ///
    /// # Errors
    ///
    /// Returns the signing failure.
    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>>;
}

/// The identity of the cluster a control-plane change committed on: the
/// `system_identifier` of `pg_control_system()` and the timeline of the
/// current WAL file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterIdentity {
    /// The system identifier.
    pub system_identifier: i64,
    /// The timeline.
    pub timeline: i64,
}

/// The sink's highest journal entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkHead {
    /// Its sequence.
    pub seq: i64,
    /// Its entry hash.
    pub entry_hash: [u8; 32],
}

/// What a replica last read of the sink: its highest entry and whether the
/// last write reached it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkView {
    /// The highest journal entry the replica last read.
    pub highest: Option<SinkHead>,
    /// Whether the sink took the replica's last write or read.
    pub writable: bool,
}

/// One replica's view of the sink, refreshed by its publisher and its tick.
///
/// The sink only grows, so a stale highest entry never shows a difference
/// that is not there (section 8.5, "The check").
#[derive(Debug)]
pub struct Watch {
    view: Mutex<SinkView>,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            view: Mutex::new(SinkView {
                highest: None,
                writable: true,
            }),
        }
    }
}

impl Watch {
    /// Returns the current view.
    #[must_use]
    pub fn view(&self) -> SinkView {
        *self
            .view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records that the sink was read or written, its highest entry being
    /// `highest`; a lower sequence than one already seen is ignored.
    pub fn saw(&self, highest: Option<SinkHead>) {
        let mut view = self
            .view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        view.writable = true;
        if highest.map(|head| head.seq) > view.highest.map(|head| head.seq) {
            view.highest = highest;
        }
    }

    /// Records that the sink could not be read or written.
    pub fn unavailable(&self) {
        self.view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .writable = false;
    }
}

/// A journal write that failed, which fails its change.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum JournalError {
    /// The store refused a statement of the write.
    #[error("the journal outbox write failed")]
    Store(#[from] sqlx::Error),
    /// The journal key did not sign.
    #[error("the journal key did not sign the entry")]
    Sign(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The entry could not be framed.
    #[error("the journal entry could not be framed")]
    Frame(#[source] serde_json::Error),
    /// The entry names a type this build does not know.
    #[error("the journal entry names an unknown type")]
    UnknownType,
    /// The entry's type is not one the signing role may write.
    #[error("a {role:?} journal key may not sign a {kind:?} entry")]
    WrongRole {
        /// The entry type.
        kind: EntryType,
        /// The role of the key that was to sign it.
        role: SigningRole,
    },
    /// The journal head is at the largest sequence.
    #[error("the journal sequence is exhausted")]
    Exhausted,
    /// The store's cluster identity differs from the one `journal_head`
    /// recorded at the last control-plane commit: a restore, which enters
    /// safe mode (`docs/architecture.md` section 8.5, "The check").
    #[error("the store's cluster identity changed since the last control-plane commit")]
    ClusterChanged {
        /// The identity `journal_head` recorded.
        recorded: ClusterIdentity,
        /// The store's identity now.
        current: ClusterIdentity,
    },
    /// The sink holds an entry above the store's `journal_head`: a restore,
    /// which enters safe mode.
    #[error("the sink holds entry {sink}, above the store's journal head {store}")]
    Behind {
        /// The store's `journal_head`.
        store: i64,
        /// The sink's highest sequence.
        sink: i64,
    },
    /// The store is in safe mode, and the entry is not one safe mode takes
    /// at this step.
    #[error("the store is in safe mode")]
    SafeMode,
    /// The sink cannot be written, and the entry is not a halt or a safe
    /// mode entry.
    #[error("the sink cannot be written; only a halt or a safe mode entry is taken")]
    SinkUnavailable,
    /// Safe mode cannot be lifted before its replay window is replayed.
    #[error("the journal replay of safe mode is not complete")]
    ReplayPending,
    /// Safe mode cannot be lifted while the store lacks a chain head of the
    /// newest published checkpoint that no restore epoch supersedes.
    #[error("the store lacks a chain head of the newest published checkpoint")]
    HeadsMissing(check::Restore),
    /// Safe mode entered on a restore cannot be lifted before the signer
    /// has written its restore epoch with `ferrotask restore-anchor`.
    #[error("the restore epoch of this safe mode is not written")]
    EpochPending,
}

impl JournalError {
    /// Returns whether the error found a restore, which the caller answers
    /// with [`enter_safe_mode`].
    #[must_use]
    pub const fn is_restore(&self) -> bool {
        matches!(self, Self::ClusterChanged { .. } | Self::Behind { .. })
    }
}

/// The entry an outbox row carries, as it was signed.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Frame<'a> {
    pub(crate) seq: i64,
    pub(crate) prev_hash: Option<String>,
    pub(crate) cluster_system_identifier: i64,
    pub(crate) cluster_timeline: i64,
    pub(crate) signing_role: String,
    #[serde(borrow)]
    pub(crate) entry: &'a serde_json::value::RawValue,
}

/// A journal entry the store committed: its sequence and hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appended {
    /// The sequence.
    pub seq: i64,
    /// The entry hash every row of the change names.
    pub entry_hash: [u8; 32],
}

/// The journal head as one transaction reads it.
pub(crate) struct Head {
    pub(crate) seq: i64,
    pub(crate) entry_hash: Option<[u8; 32]>,
    pub(crate) recorded: Option<ClusterIdentity>,
    pub(crate) current: ClusterIdentity,
}

/// Returns `bytes` as a 32-byte hash, or the decode error of a stored hash
/// that breaks its own check.
pub(crate) fn hash32(bytes: &[u8]) -> Result<[u8; 32], JournalError> {
    bytes
        .try_into()
        .map_err(|_not_32| JournalError::Store(sqlx::Error::Decode("a hash is 32 bytes".into())))
}

/// Takes the sequence lock and reads the head, the identity it recorded
/// and the store's identity now.
pub(crate) async fn head(tx: &mut PgConnection) -> Result<Head, JournalError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SEQUENCE_LOCK)
        .execute(&mut *tx)
        .await?;
    read_head(tx).await
}

/// Reads the head and the identities with no lock.
pub(crate) async fn read_head(tx: &mut PgConnection) -> Result<Head, JournalError> {
    let (seq, entry_hash, system, timeline): (i64, Option<Vec<u8>>, Option<i64>, Option<i64>) =
        sqlx::query_as(
            "SELECT seq, entry_hash, cluster_system_identifier, cluster_timeline FROM journal_head",
        )
        .fetch_one(&mut *tx)
        .await?;
    let current = identity(tx).await?;
    Ok(Head {
        seq,
        entry_hash: entry_hash.as_deref().map(hash32).transpose()?,
        recorded: system
            .zip(timeline)
            .map(|(system_identifier, timeline)| ClusterIdentity {
                system_identifier,
                timeline,
            }),
        current,
    })
}

/// Reads the store's cluster identity now.
pub(crate) async fn identity(tx: &mut PgConnection) -> Result<ClusterIdentity, JournalError> {
    let (system_identifier, timeline): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT system_identifier FROM pg_control_system()), \
         (SELECT timeline_id::bigint FROM pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn())))",
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok(ClusterIdentity {
        system_identifier,
        timeline,
    })
}

/// What entered a safe mode (`docs/architecture.md` sections 8.5 and 25.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnteredBy {
    /// A replica's check found a restore or a fork.
    Replica,
    /// A restore epoch run before the server.
    RestoreEpoch,
    /// The fork record of `journal resolve-fork`.
    ForkRecord,
}

impl EnteredBy {
    /// Returns the cause as `safe_mode` names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Replica => "replica",
            Self::RestoreEpoch => "restore_epoch",
            Self::ForkRecord => "fork_record",
        }
    }

    /// Returns the cause `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        [Self::Replica, Self::RestoreEpoch, Self::ForkRecord]
            .into_iter()
            .find(|cause| cause.name() == name)
    }
}

/// The safe mode in effect: the latest `safe_mode` row whose journal entry
/// no fork record superseded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SafeMode {
    /// The row's id.
    pub id: i64,
    /// The sequence of the entry that entered it.
    pub journal_seq: i64,
    /// The `journal_head` sequence when it was entered.
    pub window_store_seq: i64,
    /// The sink's highest sequence when it was entered.
    pub window_sink_seq: i64,
    /// What entered it.
    pub entered_by: EnteredBy,
}

/// Returns the safe mode in effect, or `None` when the latest row is a
/// lift or there is none.
///
/// # Errors
///
/// Returns [`JournalError::Store`] when the read fails.
pub async fn safe_mode(tx: &mut PgConnection) -> Result<Option<SafeMode>, JournalError> {
    type Row = (i64, String, i64, Option<i64>, Option<i64>, Option<String>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT s.safe_mode_id, s.state, s.journal_seq, s.window_store_seq, s.window_sink_seq, \
         s.entered_by FROM safe_mode s \
         WHERE NOT journal_entry_superseded(s.journal_entry) \
         ORDER BY s.safe_mode_id DESC LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, state, journal_seq, window_store_seq, window_sink_seq, entered_by)) = row else {
        return Ok(None);
    };
    if state != "entered" {
        return Ok(None);
    }
    // NOTE: no specification governs this: our own design; the row's checks make an entered row carry all three, so a missing one is a defect.
    let (Some(window_store_seq), Some(window_sink_seq), Some(entered_by)) = (
        window_store_seq,
        window_sink_seq,
        entered_by.as_deref().and_then(EnteredBy::named),
    ) else {
        return Err(JournalError::Store(sqlx::Error::Decode(
            "an entered safe mode names its window and its cause".into(),
        )));
    };
    Ok(Some(SafeMode {
        id,
        journal_seq,
        window_store_seq,
        window_sink_seq,
        entered_by,
    }))
}

/// Returns whether every sequence of `mode`'s replay window holds a live
/// outbox row or a refusal of its replay.
///
/// # Errors
///
/// Returns [`JournalError::Store`] when the read fails.
pub async fn replayed(tx: &mut PgConnection, mode: SafeMode) -> Result<bool, JournalError> {
    let Some(width) = mode.window_sink_seq.checked_sub(mode.window_store_seq) else {
        return Err(JournalError::Exhausted);
    };
    if width <= 0 {
        return Ok(true);
    }
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM generate_series($1 + 1, $2) AS w(seq) \
         WHERE EXISTS (SELECT 1 FROM journal_outbox o WHERE o.seq = w.seq AND o.superseded_by IS NULL) \
            OR EXISTS (SELECT 1 FROM journal_refused r WHERE r.seq = w.seq AND r.safe_mode_id = $3)",
    )
    .bind(mode.window_store_seq)
    .bind(mode.window_sink_seq)
    .bind(mode.id)
    .fetch_one(&mut *tx)
    .await?;
    Ok(held == width)
}

/// Where the next entry goes: its sequence and previous hash, and whether
/// `journal_head` moves to it.
pub(crate) struct Slot {
    pub(crate) seq: i64,
    pub(crate) prev: Option<[u8; 32]>,
    pub(crate) advances: bool,
}

/// Allocates the slot of an entry made in safe mode, or one that enters it.
///
/// The slot is above the higher of `journal_head`, the sink's highest entry
/// and the newest live outbox row, and names the sink's entry as its
/// previous where the sink is at that height (section 8.5); `journal_head`
/// moves to it only when the store holds every entry below it.
pub(crate) async fn above(
    tx: &mut PgConnection,
    head: &Head,
    sink: Option<SinkHead>,
) -> Result<Slot, JournalError> {
    let newest: Option<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, entry_hash FROM journal_outbox WHERE superseded_by IS NULL \
         ORDER BY seq DESC LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let mut base = (head.seq, head.entry_hash);
    if let Some(sink) = sink
        && sink.seq >= base.0
    {
        base = (sink.seq, Some(sink.entry_hash));
    }
    if let Some((seq, hash)) = newest
        && seq > base.0
    {
        base = (seq, Some(hash32(&hash)?));
    }
    Ok(Slot {
        seq: base.0.checked_add(1).ok_or(JournalError::Exhausted)?,
        prev: base.1,
        advances: base.0 == head.seq,
    })
}

/// Frames, signs, hashes and inserts the outbox row at `slot`, and returns
/// its entry hash.
pub(crate) async fn write(
    tx: &mut PgConnection,
    signer: &dyn JournalSigner,
    slot: &Slot,
    identity: ClusterIdentity,
    entry: &serde_json::value::RawValue,
) -> Result<[u8; 32], JournalError> {
    let frame = serde_json::to_vec(&Frame {
        seq: slot.seq,
        prev_hash: slot.prev.map(hex::encode),
        cluster_system_identifier: identity.system_identifier,
        cluster_timeline: identity.timeline,
        signing_role: signer.role().name().to_owned(),
        entry,
    })
    .map_err(JournalError::Frame)?;
    let signature = signer.sign(&frame).map_err(JournalError::Sign)?;
    let entry_hash: [u8; 32] = Sha256::digest(&frame).into();
    sqlx::query(
        "INSERT INTO journal_outbox (seq, prev_hash, cluster_system_identifier, cluster_timeline, \
         signing_role, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(slot.seq)
    .bind(slot.prev.as_ref().map(<[u8; 32]>::as_slice))
    .bind(identity.system_identifier)
    .bind(identity.timeline)
    .bind(signer.role().name())
    .bind(&frame)
    .bind(signature)
    .bind(entry_hash.as_slice())
    .bind(signer.fingerprint().as_slice())
    .bind(SIGNATURE_ALGORITHM)
    .bind(HASH_ALGORITHM)
    .execute(&mut *tx)
    .await?;
    Ok(entry_hash)
}

/// Moves `journal_head` to the entry `seq` with `entry_hash`, committed on
/// the cluster `identity`.
pub(crate) async fn advance(
    tx: &mut PgConnection,
    seq: i64,
    entry_hash: &[u8; 32],
    identity: ClusterIdentity,
) -> Result<(), JournalError> {
    sqlx::query(
        "UPDATE journal_head SET seq = $1, entry_hash = $2, hash_algorithm = $3, \
         cluster_system_identifier = $4, cluster_timeline = $5",
    )
    .bind(seq)
    .bind(entry_hash.as_slice())
    .bind(HASH_ALGORITHM)
    .bind(identity.system_identifier)
    .bind(identity.timeline)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Appends `entry`, a JSON object with its `type`, to the journal inside
/// `tx`, and returns its sequence and hash.
///
/// Under the sequence lock it runs the check of section 8.5 against
/// `view`, what the replica last read of the sink: while the sink cannot
/// be written only a halt or a safe mode entry is taken; in safe mode only
/// a halt and the recovery steps are taken, and once the replay window is
/// replayed the privacy role's erasure steps and the lift; outside safe mode the cluster identity must be the one
/// `journal_head` recorded and the store must hold the sink's highest
/// entry. An entry made in safe mode is allocated above the sink (section
/// 8.5), and the lift moves `journal_head` to itself.
///
/// # Errors
///
/// Returns [`JournalError::UnknownType`] or [`JournalError::WrongRole`]
/// for an entry the signer's role may not write,
/// [`JournalError::SinkUnavailable`] during an outage,
/// [`JournalError::SafeMode`] or [`JournalError::ReplayPending`] in safe
/// mode, [`JournalError::ClusterChanged`] or [`JournalError::Behind`] for
/// a restore, which the caller answers with [`enter_safe_mode`], and
/// another [`JournalError`] when a statement fails, the key does not sign
/// or the sequence is exhausted; the caller's transaction then fails.
pub async fn append(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    entry: &serde_json::value::RawValue,
    view: SinkView,
) -> Result<Appended, JournalError> {
    let kind = EntryType::of(entry)?;
    if kind.role() != signer.role() {
        return Err(JournalError::WrongRole {
            kind,
            role: signer.role(),
        });
    }
    if !view.writable && !kind.during_outage() {
        return Err(JournalError::SinkUnavailable);
    }
    let head = head(tx).await?;
    let slot = if let Some(mode) = safe_mode(tx).await? {
        let replayed = replayed(tx, mode).await?;
        if kind == EntryType::SafeModeLifted && !replayed {
            return Err(JournalError::ReplayPending);
        }
        let taken = kind.before_replay() || (replayed && kind.after_replay());
        if !taken {
            return Err(JournalError::SafeMode);
        }
        let mut slot = above(tx, &head, view.highest).await?;
        slot.advances |= kind == EntryType::SafeModeLifted;
        slot
    } else {
        if kind == EntryType::SafeModeLifted {
            return Err(JournalError::SafeMode);
        }
        if let Some(recorded) = head.recorded
            && recorded != head.current
        {
            return Err(JournalError::ClusterChanged {
                recorded,
                current: head.current,
            });
        }
        if let Some(sink) = view.highest
            && sink.seq > head.seq
        {
            return Err(JournalError::Behind {
                store: head.seq,
                sink: sink.seq,
            });
        }
        Slot {
            seq: head.seq.checked_add(1).ok_or(JournalError::Exhausted)?,
            prev: head.entry_hash,
            advances: true,
        }
    };
    let entry_hash = write(tx, signer, &slot, head.current, entry).await?;
    if slot.advances {
        advance(tx, slot.seq, &entry_hash, head.current).await?;
    }
    Ok(Appended {
        seq: slot.seq,
        entry_hash,
    })
}

/// The "safe mode entered" journal entry.
#[derive(serde::Serialize)]
struct SafeModeEntry {
    #[serde(rename = "type")]
    kind: &'static str,
    window_store_seq: i64,
    window_sink_seq: i64,
}

/// Enters safe mode in a transaction of its own: writes the "safe mode
/// entered" entry and its `safe_mode` row, and returns the entry's
/// sequence, or `None` when the store is in safe mode already.
///
/// The entry is allocated after the higher of `journal_head`, `sink`, the
/// sink's highest entry as the replica last read it, and the newest live
/// outbox row, and the row records the head and the sink as the replay
/// window (`docs/architecture.md` sections 8.5 and 25.1). `journal_head`
/// moves to the entry only when the store holds every entry below it.
///
/// # Errors
///
/// Returns [`JournalError::WrongRole`] for a key that is not the
/// application's, and another [`JournalError`] when a statement fails, the
/// key does not sign or the sequence is exhausted; nothing is stored, and
/// the next acting request finds the difference again.
pub async fn enter_safe_mode(
    pool: &PgPool,
    signer: &dyn JournalSigner,
    sink: Option<SinkHead>,
) -> Result<Option<i64>, JournalError> {
    if signer.role() != SigningRole::Application {
        return Err(JournalError::WrongRole {
            kind: EntryType::SafeModeEntered,
            role: signer.role(),
        });
    }
    let mut tx = pool.begin().await?;
    let head = head(&mut tx).await?;
    if safe_mode(&mut tx).await?.is_some() {
        return Ok(None);
    }
    let window = Window::of(&head, sink);
    let entry = serde_json::value::to_raw_value(&SafeModeEntry {
        kind: EntryType::SafeModeEntered.name(),
        window_store_seq: window.store_seq,
        window_sink_seq: window.sink_seq,
    })
    .map_err(JournalError::Frame)?;
    let entered = enter(&mut tx, signer, &head, sink, &entry, EnteredBy::Replica).await?;
    tx.commit().await?;
    Ok(Some(entered.seq))
}

/// The replay window an entry that enters safe mode records: the store's
/// `journal_head` and the sink's highest sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) store_seq: i64,
    pub(crate) sink_seq: i64,
}

impl Window {
    /// Returns the window of `head` and `sink`.
    pub(crate) fn of(head: &Head, sink: Option<SinkHead>) -> Self {
        Self {
            store_seq: head.seq,
            sink_seq: sink.map_or(0, |sink| sink.seq),
        }
    }
}

/// Writes `entry`, which enters safe mode, allocated above the higher of
/// `journal_head`, `sink` and the newest live outbox row, with its
/// `safe_mode` row recording the window of `head` and `sink`.
pub(crate) async fn enter(
    tx: &mut PgConnection,
    signer: &dyn JournalSigner,
    head: &Head,
    sink: Option<SinkHead>,
    entry: &serde_json::value::RawValue,
    entered_by: EnteredBy,
) -> Result<Appended, JournalError> {
    let window = Window::of(head, sink);
    let slot = above(tx, head, sink).await?;
    let entry_hash = write(tx, signer, &slot, head.current, entry).await?;
    if slot.advances {
        advance(tx, slot.seq, &entry_hash, head.current).await?;
    }
    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', $1, $2, $3, $4, $5)",
    )
    .bind(slot.seq)
    .bind(entry_hash.as_slice())
    .bind(window.store_seq)
    .bind(window.sink_seq)
    .bind(entered_by.name())
    .execute(&mut *tx)
    .await?;
    Ok(Appended {
        seq: slot.seq,
        entry_hash,
    })
}

/// The "safe mode lifted" journal entry.
#[derive(serde::Serialize)]
struct LiftEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    lifted_by: &'a str,
}

/// Lifts safe mode in a transaction of its own, for `lifter`, and returns
/// the lift entry's sequence.
///
/// # Errors
///
/// Returns [`JournalError::ReplayPending`] before the replay window is
/// replayed, [`JournalError::HeadsMissing`] while the store lacks a chain
/// head of `newest`, the newest head the sink holds,
/// [`JournalError::EpochPending`] while a safe mode entered on a restore
/// has no restore epoch, [`JournalError::SafeMode`] outside safe mode, and another
/// [`JournalError`] as [`append`] does.
pub async fn lift_safe_mode(
    pool: &PgPool,
    signer: &dyn JournalSigner,
    view: SinkView,
    lifter: &str,
    newest: Option<&HeadRecord>,
) -> Result<i64, JournalError> {
    let mut tx = pool.begin().await?;
    if let Some(newest) = newest
        && let Some(restore) = check::published_heads(&mut tx, newest).await?.restore()
    {
        return Err(JournalError::HeadsMissing(restore));
    }
    if let Some(mode) = safe_mode(&mut tx).await?
        && mode.entered_by != EnteredBy::ForkRecord
        && replayed(&mut tx, mode).await?
        && !epoch_written(&mut tx, mode).await?
    {
        return Err(JournalError::EpochPending);
    }
    let entry = serde_json::value::to_raw_value(&LiftEntry {
        kind: EntryType::SafeModeLifted.name(),
        lifted_by: lifter,
    })
    .map_err(JournalError::Frame)?;
    let appended = append(&mut tx, signer, &entry, view).await?;
    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', $1, $2, $3, clock_timestamp())",
    )
    .bind(appended.seq)
    .bind(appended.entry_hash.as_slice())
    .bind(lifter)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(appended.seq)
}

/// Returns whether a restore epoch was committed at or after the entry
/// that entered `mode` (`docs/architecture.md` section 25.1, step 1).
async fn epoch_written(tx: &mut PgConnection, mode: SafeMode) -> Result<bool, JournalError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM restore_epoch e JOIN journal_outbox o \
           ON o.entry_hash = e.journal_entry AND o.superseded_by IS NULL \
         WHERE e.record_kind = 'epoch' AND o.seq >= $1)",
    )
    .bind(mode.journal_seq)
    .fetch_one(&mut *tx)
    .await?)
}
