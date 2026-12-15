// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Safe mode: entering it, its replay window and lifting it
//! (`docs/architecture.md` sections 8.5 and 25.1). No specification governs
//! this: our own design.

use sqlx::{PgConnection, PgPool};

use crate::journal::{
    Appended, EntryType, Head, JournalError, JournalSigner, SigningRole, SinkHead, SinkView, above,
    advance, append, check, head, write,
};
use crate::sink::record::HeadRecord;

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
