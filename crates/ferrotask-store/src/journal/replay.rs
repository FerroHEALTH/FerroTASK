// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Step 2 of the recovery of `docs/architecture.md` section 25.1: the
//! application role replays from the sink the entries of the replay window
//! the safe mode in effect records.
//!
//! Each entry is verified first: its frame hashes to its entry hash, it
//! names its sequence and the time of its change, chains to the entry
//! below, and its signature is
//! an RFC 9980 ML-DSA-65+Ed25519 signature under the journal key of the
//! one role that may write its type. An entry under a key with no
//! certificate here stops the replay: the entries after it would else be
//! applied before it. It goes on once the certificate is named, or once a
//! person accepted the entry by name (`journal::gap`). Another refused entry
//! is recorded in `journal_refused` and applies nothing. An accepted entry is written
//! under its original sequence with its outbox row already marked
//! published, so the sink holds each change once, and its change is
//! applied. No specification governs this: our own design.

use std::collections::BTreeMap;

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::signature::read_all;
use serde_json::value::RawValue;
use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, PgPool};

use crate::journal::lift::{UnknownKey, accepted};
use crate::journal::safe_mode::safe_mode;
use crate::journal::{
    Appended, ClusterIdentity, EntryType, Frame, HASH_ALGORITHM, JournalError, SIGNATURE_ALGORITHM,
    SigningRole, advance, head,
};
use crate::signed_time::SignedTime;
use crate::sink::record::JournalRecord;
use crate::sink::{Sink, SinkError};
use crate::upload::{self, ServedTemplates};
use crate::{halt, settings};

/// The journal certificates of the three roles, each the public half of an
/// ML-DSA-65+Ed25519 journal key of its role: the one in use and the retired
/// ones, whose entries stay in the journal.
#[derive(Debug, Clone)]
pub struct Keyring {
    certificates: Vec<(SigningRole, Certificate)>,
}

impl Keyring {
    /// Creates the keyring from each role's certificate in use.
    #[must_use]
    pub fn new(application: Certificate, privacy: Certificate, signer: Certificate) -> Self {
        Self {
            certificates: vec![
                (SigningRole::Application, application),
                (SigningRole::Privacy, privacy),
                (SigningRole::Signer, signer),
            ],
        }
    }

    /// Adds the certificate of a retired journal key of `role`.
    #[must_use]
    pub fn with_retired(mut self, role: SigningRole, certificate: Certificate) -> Self {
        self.certificates.push((role, certificate));
        self
    }

    /// Whether a certificate of any role has `fingerprint`.
    fn knows(&self, fingerprint: &[u8]) -> bool {
        self.certificates
            .iter()
            .any(|(_, certificate)| certificate.fingerprint().as_bytes() == fingerprint)
    }

    /// Returns the certificate of `role` with `fingerprint`.
    #[must_use]
    pub fn certificate(&self, role: SigningRole, fingerprint: &[u8]) -> Option<&Certificate> {
        self.certificates
            .iter()
            .find(|(held, certificate)| {
                *held == role && certificate.fingerprint().as_bytes() == fingerprint
            })
            .map(|(_, certificate)| certificate)
    }
}

/// Why a sink entry was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The frame does not read, names no time of its change in its one
    /// form, does not hash to its entry hash, names another sequence or an
    /// unknown role or type.
    Frame,
    /// The entry does not name the hash of the entry below.
    Chain,
    /// The entry's type is not one its signing role may write.
    EntryType,
    /// The entry is signed under the journal key of another role.
    WrongRoleKey,
    /// The entry is signed under a key no certificate here names, as a
    /// retired one whose certificate is missing.
    UnknownKey,
    /// The signature is not an ML-DSA-65+Ed25519 signature that verifies.
    Signature,
    /// An artefact upload whose operational template the CDR now serves
    /// with another hash, or not at all (`docs/architecture.md` section
    /// 25.1, step 2): it is applied nowhere.
    ChangedOpt,
    /// An entry that verifies now and that a replay refused before, so its
    /// change is not in force: only [`crate::journal::gap`] names one.
    NotInForce,
}

impl Refusal {
    /// Returns the refusal as `journal_refused` names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Frame => "frame",
            Self::Chain => "chain",
            Self::EntryType => "entry_type",
            Self::WrongRoleKey => "wrong_role_key",
            Self::UnknownKey => "unknown_key",
            Self::Signature => "signature",
            Self::ChangedOpt => "changed_opt",
            Self::NotInForce => "not_in_force",
        }
    }
}

/// A sink entry that verified: its role, type and entry object.
#[derive(Debug)]
pub struct Verified {
    /// The role whose key signed it.
    pub role: SigningRole,
    /// Its type.
    pub kind: EntryType,
    /// Its cluster identity.
    pub identity: ClusterIdentity,
    /// The time its change was made.
    pub made_at: SignedTime,
    /// The entry object.
    pub entry: Box<RawValue>,
}

/// What a verifier knows of the entry one below a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Below {
    /// The record is the first entry, and names no previous hash.
    First,
    /// The entry below has this hash.
    Hash([u8; 32]),
    /// The entry below is not known, as below the oldest remaining segment.
    Unknown,
}

/// Verifies `record` under `keys`, given what is known of the entry below.
///
/// # Errors
///
/// Returns the [`Refusal`] of an entry that does not verify.
pub fn verify(record: &JournalRecord, below: Below, keys: &Keyring) -> Result<Verified, Refusal> {
    if record.signature_algorithm != SIGNATURE_ALGORITHM || record.hash_algorithm != HASH_ALGORITHM
    {
        return Err(Refusal::Signature);
    }
    let digest: [u8; 32] = Sha256::digest(&record.entry).into();
    if digest != record.entry_hash {
        return Err(Refusal::Frame);
    }
    let frame: Frame<'_> = serde_json::from_slice(&record.entry).map_err(|_bad| Refusal::Frame)?;
    let prev = frame
        .prev_hash
        .as_deref()
        .map(|hash| {
            hex::decode(hash)
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        })
        .map(|hash| hash.ok_or(Refusal::Frame))
        .transpose()?;
    if frame.seq != record.seq || prev != record.prev_hash {
        return Err(Refusal::Frame);
    }
    let chains = match below {
        Below::First => record.prev_hash.is_none(),
        Below::Hash(hash) => record.prev_hash == Some(hash),
        Below::Unknown => true,
    };
    if !chains {
        return Err(Refusal::Chain);
    }
    let role = SigningRole::named(&frame.signing_role).ok_or(Refusal::Frame)?;
    let kind = EntryType::of(frame.entry).map_err(|_unknown| Refusal::Frame)?;
    if kind.role() != role {
        return Err(Refusal::EntryType);
    }
    let certificate = keys
        .certificate(role, record.key_id.as_slice())
        .ok_or_else(|| {
            if keys.knows(record.key_id.as_slice()) {
                Refusal::WrongRoleKey
            } else {
                Refusal::UnknownKey
            }
        })?;
    let packets = read_all(&record.signature).map_err(|_bad| Refusal::Signature)?;
    let [packet] = packets.as_slice() else {
        return Err(Refusal::Signature);
    };
    certificate
        .verify(&packet.signature, record.entry.as_slice())
        .map_err(|_invalid| Refusal::Signature)?;
    Ok(Verified {
        role,
        kind,
        identity: ClusterIdentity {
            system_identifier: frame.cluster_system_identifier,
            timeline: frame.cluster_timeline,
        },
        made_at: frame.made_at,
        entry: frame.entry.to_owned(),
    })
}

/// What one replayed entry did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replayed {
    /// Its change was applied.
    Applied,
    /// It was recorded with no change of its own: a safe mode entry or
    /// lift of a lost episode, a signer record already in the sink as a
    /// published head, or a retirement or deployment of an artefact the
    /// restored store does not hold or approve.
    Recorded,
    /// A privacy entry, recorded for `erasure replay` to apply (step 3).
    LeftToPrivacy,
    /// It was refused.
    Refused(Refusal),
}

/// The replay's report: each window sequence with what it did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Each replayed sequence, in order.
    pub entries: Vec<(i64, Replayed)>,
}

/// A replay that stopped; the entries replayed before it stay committed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReplayError {
    /// The store is not in safe mode.
    #[error("the store is not in safe mode; there is no replay window")]
    NotInSafeMode,
    /// The sink lacks an entry of the replay window.
    #[error("the sink holds no entry {0} of the replay window")]
    Missing(i64),
    /// The entry is signed under a key no certificate here names.
    #[error(transparent)]
    UnknownKey(#[from] UnknownKey),
    /// This build applies no change of this type.
    #[error("entry {seq} is a {kind:?} change this build cannot apply")]
    Unapplied {
        /// The sequence.
        seq: i64,
        /// The type.
        kind: EntryType,
    },
    /// The sink refused a read.
    #[error("the sink refused the replay")]
    Sink(#[from] SinkError),
    /// A store statement failed.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The entry's halt change does not apply.
    #[error("entry {seq} does not apply as its halt change")]
    Halt {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: halt::HaltError,
    },
    /// The entry's artefact upload does not read, or the CDR could not be
    /// asked for its templates.
    #[error("entry {seq} does not apply as its artefact upload")]
    Upload {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: upload::UploadError,
    },
    /// The entry's retirement does not apply.
    #[error("entry {seq} does not apply as its retirement")]
    Retirement {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::artefact::ArtefactError,
    },
    /// The entry's approval, grant, withdrawal or lifecycle move does not
    /// apply.
    #[error("entry {seq} does not apply as its approval, grant or lifecycle change")]
    Approval {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::artefact::ArtefactError,
    },
    /// The entry's deployment version does not apply.
    #[error("entry {seq} does not apply as its deployment version")]
    Deployment {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::deployment::DeploymentError,
    },
    /// The entry's commit point decision does not apply.
    #[error("entry {seq} does not apply as its commit point decision")]
    CommitPoint {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::commit::CommitPointError,
    },
    /// The entry's user mapping step does not apply.
    #[error("entry {seq} does not apply as its user mapping step")]
    UserMapping {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::user_mapping::MappingError,
    },
    /// The entry's contest or reviewer's outcome does not apply.
    #[error("entry {seq} does not apply as its contest or outcome")]
    Contest {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::contest::ContestError,
    },
    /// The entry's erasure request from a feed event does not apply.
    #[error("entry {seq} does not apply as its erasure request")]
    Feed {
        /// The sequence.
        seq: i64,
        /// The failure.
        #[source]
        source: crate::feed::FeedError,
    },
    /// The entry's change does not read.
    #[error("entry {seq} does not read as its change")]
    Change {
        /// The sequence.
        seq: i64,
        /// The decoding failure.
        #[source]
        source: settings::SettingsError,
    },
}

/// Replays the window of the safe mode in effect from `sink` into `pool`,
/// one transaction per entry, checking each artefact upload against the
/// templates the CDR serves through `served`.
///
/// # Errors
///
/// Returns [`ReplayError`] when the store is not in safe mode, the sink
/// lacks a window entry or holds one under an unknown key that no person
/// accepted, an accepted entry's change cannot be applied, the
/// CDR cannot be asked for an upload's template, or a statement fails.
pub async fn replay<S: ServedTemplates + Sync>(
    pool: &PgPool,
    sink: &Sink,
    keys: &Keyring,
    served: &S,
) -> Result<Report, ReplayError> {
    let mut connection = pool.acquire().await.map_err(JournalError::from)?;
    let mode = safe_mode(&mut connection)
        .await?
        .ok_or(ReplayError::NotInSafeMode)?;
    let accepted = accepted(&mut connection, mode).await?;
    drop(connection);
    let read = sink.records().await?;
    let window: BTreeMap<i64, &JournalRecord> =
        read.journal().map(|record| (record.seq, record)).collect();
    let mut report = Report::default();
    let first = mode
        .window_store_seq
        .checked_add(1)
        .ok_or(JournalError::Exhausted)?;
    for seq in first..=mode.window_sink_seq {
        let mut tx = pool.begin().await.map_err(JournalError::from)?;
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM journal_outbox WHERE seq = $1 AND superseded_by IS NULL) \
             OR EXISTS (SELECT 1 FROM journal_refused WHERE seq = $1 AND safe_mode_id = $2)",
        )
        .bind(seq)
        .bind(mode.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(JournalError::from)?;
        if held {
            continue;
        }
        let record = *window.get(&seq).ok_or(ReplayError::Missing(seq))?;
        let below = match seq.checked_sub(1) {
            Some(0) | None => Below::First,
            Some(below) => window
                .get(&below)
                .map_or(Below::Unknown, |held| Below::Hash(held.entry_hash)),
        };
        let current = head(&mut tx).await?;
        let replayed = match verify(record, below, keys) {
            Err(Refusal::UnknownKey) if !accepted.contains(&(seq, record.entry_hash)) => {
                let waits = UnknownKey::at(&mut tx, record, read.journal())
                    .await
                    .map_err(JournalError::from)?;
                return Err(waits.into());
            }
            Err(refusal) => refuse(&mut tx, mode.id, record, refusal, None).await?,
            Ok(verified)
                if verified.role == SigningRole::Application
                    && verified.kind == EntryType::ArtefactUpload =>
            {
                let appended = Appended {
                    seq,
                    entry_hash: record.entry_hash,
                };
                match upload::replay(&mut tx, &verified.entry, &appended, served)
                    .await
                    .map_err(|source| ReplayError::Upload { seq, source })?
                {
                    upload::Replayed::Applied(_) => {
                        insert(&mut tx, record, &verified).await?;
                        Replayed::Applied
                    }
                    upload::Replayed::ChangedOpt(artefact) => {
                        refuse(
                            &mut tx,
                            mode.id,
                            record,
                            Refusal::ChangedOpt,
                            Some(&artefact),
                        )
                        .await?
                    }
                }
            }
            Ok(verified) => {
                insert(&mut tx, record, &verified).await?;
                apply(&mut tx, seq, record, &verified).await?
            }
        };
        if seq > current.seq {
            advance(&mut tx, seq, &record.entry_hash, current.current).await?;
        }
        tx.commit().await.map_err(JournalError::from)?;
        report.entries.push((seq, replayed));
    }
    Ok(report)
}

/// Records the refusal of the sink entry `record` in `journal_refused`,
/// with the artefact a changed template refused.
async fn refuse(
    tx: &mut PgConnection,
    safe_mode_id: i64,
    record: &JournalRecord,
    refusal: Refusal,
    artefact: Option<&[u8; 32]>,
) -> Result<Replayed, JournalError> {
    sqlx::query(
        "INSERT INTO journal_refused (safe_mode_id, seq, entry_hash, reason, artefact_hash) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(safe_mode_id)
    .bind(record.seq)
    .bind(record.entry_hash.as_slice())
    .bind(refusal.name())
    .bind(artefact.map(<[u8; 32]>::as_slice))
    .execute(&mut *tx)
    .await?;
    tracing::warn!(
        seq = record.seq,
        reason = refusal.name(),
        "replay refused a journal entry"
    );
    Ok(Replayed::Refused(refusal))
}

/// Writes the outbox row of a verified sink entry, already marked
/// published.
async fn insert(
    tx: &mut PgConnection,
    record: &JournalRecord,
    verified: &Verified,
) -> Result<(), JournalError> {
    sqlx::query(
        "INSERT INTO journal_outbox (seq, prev_hash, cluster_system_identifier, cluster_timeline, \
         signing_role, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm, \
         published_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, clock_timestamp())",
    )
    .bind(record.seq)
    .bind(record.prev_hash.as_ref().map(<[u8; 32]>::as_slice))
    .bind(verified.identity.system_identifier)
    .bind(verified.identity.timeline)
    .bind(verified.role.name())
    .bind(&record.entry)
    .bind(&record.signature)
    .bind(record.entry_hash.as_slice())
    .bind(record.key_id.as_slice())
    .bind(&record.signature_algorithm)
    .bind(&record.hash_algorithm)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Applies the change of a verified entry under its original sequence.
async fn apply(
    tx: &mut PgConnection,
    seq: i64,
    record: &JournalRecord,
    verified: &Verified,
) -> Result<Replayed, ReplayError> {
    if verified.role == SigningRole::Privacy {
        return Ok(Replayed::LeftToPrivacy);
    }
    if verified.role == SigningRole::Signer {
        return Ok(Replayed::Recorded);
    }
    match verified.kind {
        // NOTE: docs/architecture.md section 8.5: a retry made a point due, and a restored point is reconciled by its key, so its replay changes none.
        EntryType::SafeModeEntered
        | EntryType::SafeModeLifted
        | EntryType::CommitAfterErasure
        | EntryType::CommitPointRetry => Ok(Replayed::Recorded),
        EntryType::Setting | EntryType::SettingsSeed | EntryType::SettingsMigration => {
            settings::replay(tx, verified.kind, &verified.entry, seq, &record.entry_hash)
                .await
                .map_err(|source| ReplayError::Change { seq, source })?;
            Ok(Replayed::Applied)
        }
        EntryType::Halt | EntryType::HaltRelease => {
            let appended = Appended {
                seq,
                entry_hash: record.entry_hash,
            };
            halt::replay(tx, verified.kind, &verified.entry, &appended)
                .await
                .map_err(|source| ReplayError::Halt { seq, source })?;
            Ok(Replayed::Applied)
        }
        EntryType::Retirement => {
            let applied = crate::artefact::replay(tx, &verified.entry, &record.entry_hash)
                .await
                .map_err(|source| ReplayError::Retirement { seq, source })?;
            Ok(applied_or_recorded(applied))
        }
        EntryType::Approval
        | EntryType::GrantEnabled
        | EntryType::GrantWithdrawn
        | EntryType::LifecycleState => {
            let applied = approval_step(tx, verified, &record.entry_hash)
                .await
                .map_err(|source| ReplayError::Approval { seq, source })?;
            Ok(applied_or_recorded(applied))
        }
        EntryType::Deployment => {
            let applied = crate::deployment::replay(tx, &verified.entry, &record.entry_hash)
                .await
                .map_err(|source| ReplayError::Deployment { seq, source })?;
            Ok(applied_or_recorded(applied))
        }
        EntryType::CommitPointDecision => {
            let applied = crate::commit::decision::replay(tx, &verified.entry, &record.entry_hash)
                .await
                .map_err(|source| ReplayError::CommitPoint { seq, source })?;
            Ok(applied_or_recorded(applied))
        }
        EntryType::UserMappingProposal
        | EntryType::UserMappingApproval
        | EntryType::UserMappingRetirement
        | EntryType::Contest
        | EntryType::ContestedScoreReview => people(tx, seq, record, verified).await,
        EntryType::ErasureRequestFromEvent => {
            let appended = Appended {
                seq,
                entry_hash: record.entry_hash,
            };
            crate::feed::replay(tx, &verified.entry, &appended)
                .await
                .map_err(|source| ReplayError::Feed { seq, source })?;
            Ok(Replayed::Applied)
        }
        kind => Err(ReplayError::Unapplied { seq, kind }),
    }
}

/// Applies an approval, a grant, a withdrawal or a lifecycle move again
/// under its original entry `entry_hash`, and returns whether it changed
/// anything.
async fn approval_step(
    tx: &mut PgConnection,
    verified: &Verified,
    entry_hash: &[u8; 32],
) -> Result<bool, crate::artefact::ArtefactError> {
    let entry = &verified.entry;
    match verified.kind {
        EntryType::Approval => crate::approval::replay_approval(tx, entry, entry_hash).await,
        EntryType::GrantEnabled => crate::approval::replay_grant(tx, entry, entry_hash).await,
        EntryType::GrantWithdrawn => {
            crate::approval::replay_withdrawal(tx, entry, entry_hash).await
        }
        _ => crate::lifecycle::replay(tx, entry, entry_hash).await,
    }
}

/// Applies again a step people take on a mapping or a contest: a user
/// mapping step, a contest or an outcome.
async fn people(
    tx: &mut PgConnection,
    seq: i64,
    record: &JournalRecord,
    verified: &Verified,
) -> Result<Replayed, ReplayError> {
    let (kind, entry, hash) = (verified.kind, &verified.entry, &record.entry_hash);
    let applied = match kind {
        EntryType::Contest | EntryType::ContestedScoreReview => {
            crate::contest::replay(tx, kind, entry, hash)
                .await
                .map_err(|source| ReplayError::Contest { seq, source })?
        }
        _ => crate::user_mapping::replay(tx, kind, entry, hash)
            .await
            .map_err(|source| ReplayError::UserMapping { seq, source })?,
    };
    Ok(applied_or_recorded(applied))
}

/// Names an entry whose change was applied, or found nothing to change.
const fn applied_or_recorded(applied: bool) -> Replayed {
    if applied {
        Replayed::Applied
    } else {
        Replayed::Recorded
    }
}
