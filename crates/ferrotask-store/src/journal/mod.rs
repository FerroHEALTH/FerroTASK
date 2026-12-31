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
//! the cluster identity, the signing role and the database clock's time of
//! the change ([`SignedTime`]), signed with the acting role's journal key, and
//! hashed with SHA-256. Each entry type is accepted only
//! under the key of the role allowed to write it ([`EntryType::role`]).
//!
//! [`publish`] appends the committed rows to the out-of-store sink in
//! sequence order under the sink lock and stops at a fork, [`check`]
//! compares the store with its cluster identity and the sink, [`fork`]
//! resolves a fork under the signer key, [`replay`] applies a safe mode's
//! replay window from the sink, [`safe_mode`](mod@safe_mode) enters and
//! lifts safe mode, and [`segment`] writes the segment anchor and the state
//! checkpoint and verifies the remaining chain. No specification governs
//! this: our own design.

pub mod check;
mod entry_type;
pub mod fork;
pub mod gap;
pub mod lift;
pub mod publish;
pub mod replay;
pub mod safe_mode;
pub mod segment;

use std::sync::Mutex;

use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::clock;
use crate::journal::safe_mode::{replayed, safe_mode};
use crate::signed_time::SignedTime;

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
    /// An operator's retry of a commit point in `commit pending`.
    CommitPointRetry,
    /// A commit in flight when its subject was erased, which reached the CDR
    /// or may have.
    CommitAfterErasure,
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
    /// A contest of a score.
    Contest,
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
    /// The acceptance of a gap by `journal accept-gap`.
    GapAccepted,
    /// The fork record of `journal resolve-fork`.
    ForkRecord,
    /// A segment anchor, which opens a sink segment.
    SegmentAnchor,
    /// The state checkpoint after a segment anchor.
    StateCheckpoint,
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
/// that is not there (section 8.5, "The check"). A lift is the exception: the
/// sink may be another one by then, so [`Watch::reset`] takes what it read.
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

    /// Records `highest` as the sink's highest entry whatever was seen before,
    /// as a lift read it: the sink may be another one than before.
    pub fn reset(&self, highest: Option<SinkHead>) {
        *self
            .view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = SinkView {
            highest,
            writable: true,
        };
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
    /// with [`safe_mode::enter_safe_mode`].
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
    pub(crate) made_at: SignedTime,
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
    /// The highest live entry the store published.
    pub(crate) published: Option<i64>,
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
    type Row = (
        i64,
        Option<Vec<u8>>,
        Option<i64>,
        Option<i64>,
        i64,
        i64,
        Option<i64>,
    );
    let (seq, entry_hash, system, timeline, system_now, timeline_now, published): Row = sqlx::query_as(
        "SELECT seq, entry_hash, cluster_system_identifier, cluster_timeline, \
         (SELECT system_identifier FROM pg_control_system()), \
         (SELECT timeline_id::bigint FROM pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn()))), \
         (SELECT max(o.seq) FROM journal_outbox o \
          WHERE o.published_at IS NOT NULL AND o.superseded_by IS NULL) \
         FROM journal_head",
    )
    .fetch_one(&mut *tx)
    .await?;
    let current = ClusterIdentity {
        system_identifier: system_now,
        timeline: timeline_now,
    };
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
        published,
    })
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

/// Frames `entry` with the database clock's time, signs, hashes and inserts
/// the outbox row at `slot`, and returns its entry hash.
pub(crate) async fn write(
    tx: &mut PgConnection,
    signer: &dyn JournalSigner,
    slot: &Slot,
    identity: ClusterIdentity,
    entry: &serde_json::value::RawValue,
) -> Result<[u8; 32], JournalError> {
    let now = clock::now(&mut *tx).await?;
    let made_at = SignedTime::from_microsecond(now.as_microsecond()).ok_or_else(|| {
        JournalError::Store(sqlx::Error::Decode(
            "the database clock is out of range".into(),
        ))
    })?;
    let frame = serde_json::to_vec(&Frame {
        seq: slot.seq,
        prev_hash: slot.prev.map(hex::encode),
        cluster_system_identifier: identity.system_identifier,
        cluster_timeline: identity.timeline,
        signing_role: signer.role().name().to_owned(),
        made_at,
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
/// a restore, which the caller answers with [`safe_mode::enter_safe_mode`], and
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
