// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The making of the subject keys of a set of EHRs.
//!
//! The keys are found or made inside a caller's transaction, in one
//! statement for the set (`docs/architecture.md` section 8.5). No
//! specification governs this: our own design.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgConnection;
use uuid::Uuid;

use super::{EHR_ID_COLUMN, SUBJECT_KEY_LOCK, SubjectError};
use crate::seal::{INDEX_ALGORITHM, Kek, LookupKeys, SEAL_ALGORITHM, SubjectKey, WRAP_ALGORITHM};

/// The id of the current lookup key, recording the one configured key when
/// the store names none yet.
async fn current_lookup(
    connection: &mut PgConnection,
    lookup: &LookupKeys,
) -> Result<String, SubjectError> {
    let named: Option<String> = sqlx::query_scalar("SELECT lookup_key_id FROM lookup_key")
        .fetch_one(&mut *connection)
        .await?;
    let id = if let Some(id) = named {
        id
    } else {
        let only = lookup.only().ok_or(SubjectError::NoCurrentLookupKey)?;
        sqlx::query("UPDATE lookup_key SET lookup_key_id = $1 WHERE lookup_key_id IS NULL")
            .bind(only)
            .execute(&mut *connection)
            .await?;
        sqlx::query_scalar("SELECT lookup_key_id FROM lookup_key")
            .fetch_one(&mut *connection)
            .await?
    };
    lookup
        .get(&id)
        .map_err(|_unknown| SubjectError::LookupKeyMissing { id: id.clone() })?;
    Ok(id)
}

/// The first 64 bits of `index`, as the per-subject lock's key.
fn lock_key(index: &[u8; 32]) -> i64 {
    let (first, _rest) = index.split_at(8);
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(first);
    i64::from_be_bytes(bytes)
}

/// The columns the key-making statement answers for one subject: its
/// ordinal, its key id, and, for a row the store already held, the
/// wrapped key with its algorithm and key-encryption key.
type MadeRow = (i32, Uuid, Option<Vec<u8>>, Option<String>, Option<String>);

/// The statement that makes the keys of a set of subjects: it finds each
/// subject's row under every retained lookup key, inserts the generated
/// key of each subject it finds none for, and answers one row per subject.
const MAKE_KEYS: &str = "WITH input AS ( \
       SELECT * FROM unnest($1::int4[], $2::bytea[], $3::uuid[], $4::bytea[], $5::bytea[]) \
         AS i (ordinal, ehr_index, key_id, ehr_id_sealed, wrapped_key) \
     ), found AS ( \
       SELECT DISTINCT ON (r.ordinal) r.ordinal, s.key_id, s.wrapped_key, s.wrap_algorithm, s.kek_id \
       FROM unnest($6::int4[], $7::bytea[]) AS r (ordinal, ehr_index) \
       JOIN subject_key s ON s.ehr_index = r.ehr_index \
       ORDER BY r.ordinal, s.key_id \
     ), made AS ( \
       INSERT INTO subject_key (key_id, ehr_index, ehr_index_algorithm, lookup_key_id, \
         ehr_id_sealed, seal_algorithm, wrapped_key, wrap_algorithm, kek_id) \
       SELECT i.key_id, i.ehr_index, $8, $9, i.ehr_id_sealed, $10, i.wrapped_key, $11, $12 \
       FROM input i WHERE NOT EXISTS (SELECT 1 FROM found f WHERE f.ordinal = i.ordinal) \
       ORDER BY i.ordinal \
       RETURNING key_id \
     ) \
     SELECT f.ordinal, f.key_id, f.wrapped_key, f.wrap_algorithm, f.kek_id FROM found f \
     UNION ALL \
     SELECT i.ordinal, i.key_id, NULL, NULL, NULL FROM made m JOIN input i ON i.key_id = m.key_id";

/// Returns the key of each EHR of `ehr_ids`, making and storing inside
/// `tx`, in one statement, the key of each EHR the store holds none for.
///
/// It takes the subject-key lock in shared mode, reads the current lookup
/// key, and takes the per-subject lock of every EHR in lock-key order, so
/// a concurrent maker of one of these keys waits for `tx` to end and one
/// EHR never gets two rows. A key made here is gone when `tx` rolls back.
///
/// # Errors
///
/// Returns [`SubjectError::LookupKeyMissing`] when the store's current
/// lookup key is not configured here, [`SubjectError::KekMissing`] for a
/// row wrapped under another key-encryption key, and another
/// [`SubjectError`] when a statement fails or a key does not open.
pub async fn keys_for(
    tx: &mut PgConnection,
    ehr_ids: &[&str],
    lookup: &LookupKeys,
    kek: &Kek,
) -> Result<BTreeMap<String, SubjectKey>, SubjectError> {
    let subjects: Vec<&str> = ehr_ids
        .iter()
        .copied()
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .collect();
    if subjects.is_empty() {
        return Ok(BTreeMap::new());
    }
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
        .bind(SUBJECT_KEY_LOCK)
        .execute(&mut *tx)
        .await?;
    let current_id = current_lookup(tx, lookup).await?;
    let current = lookup.get(&current_id)?;
    let indexes: Vec<[u8; 32]> = subjects.iter().map(|ehr| current.index(ehr)).collect();
    let locks: Vec<i64> = indexes
        .iter()
        .map(lock_key)
        .collect::<BTreeSet<i64>>()
        .into_iter()
        .collect();
    // NOTE: no specification governs this: our own design; the locks are taken in one order, so two makers never deadlock on them.
    sqlx::query("SELECT pg_advisory_xact_lock(k) FROM unnest($1::int8[]) AS u (k)")
        .bind(&locks)
        .execute(&mut *tx)
        .await?;
    let mut generated = Vec::with_capacity(subjects.len());
    let mut input = MakeInput::default();
    for (ordinal, (ehr_id, index)) in subjects.iter().zip(&indexes).enumerate() {
        let ordinal = i32::try_from(ordinal).map_err(|_many| SubjectError::Unanswered)?;
        let key = kek.generate_key()?;
        input.ordinals.push(ordinal);
        input.indexes.push(index.to_vec());
        input.key_ids.push(key.key_id());
        input
            .sealed
            .push(key.seal(EHR_ID_COLUMN, ehr_id.as_bytes())?);
        input.wrapped.push(kek.wrap(&key)?);
        for retained in lookup.indexes(ehr_id) {
            input.retained_ordinals.push(ordinal);
            input.retained.push(retained);
        }
        generated.push(key);
    }
    let rows: Vec<MadeRow> = sqlx::query_as(MAKE_KEYS)
        .bind(&input.ordinals)
        .bind(&input.indexes)
        .bind(&input.key_ids)
        .bind(&input.sealed)
        .bind(&input.wrapped)
        .bind(&input.retained_ordinals)
        .bind(&input.retained)
        .bind(INDEX_ALGORITHM)
        .bind(&current_id)
        .bind(SEAL_ALGORITHM)
        .bind(WRAP_ALGORITHM)
        .bind(kek.id())
        .fetch_all(&mut *tx)
        .await?;
    answered(&subjects, generated, rows, kek)
}

/// The arrays the key-making statement takes, one entry per subject, and
/// one per subject and retained lookup key for the search.
#[derive(Default)]
struct MakeInput {
    ordinals: Vec<i32>,
    indexes: Vec<Vec<u8>>,
    key_ids: Vec<Uuid>,
    sealed: Vec<Vec<u8>>,
    wrapped: Vec<Vec<u8>>,
    retained_ordinals: Vec<i32>,
    retained: Vec<Vec<u8>>,
}

/// A stored key as a row answers it: the wrapped key, its algorithm and the
/// key-encryption key it is wrapped under.
type Stored = (Vec<u8>, String, String);

/// Returns the key of each of `subjects` from the statement's `rows`: the
/// stored key a row names, opened under `kek`, or the `generated` key of a
/// subject whose row the statement inserted.
fn answered(
    subjects: &[&str],
    generated: Vec<SubjectKey>,
    rows: Vec<MadeRow>,
    kek: &Kek,
) -> Result<BTreeMap<String, SubjectKey>, SubjectError> {
    let mut by_ordinal: BTreeMap<i32, (Uuid, Option<Stored>)> = BTreeMap::new();
    for (ordinal, key_id, wrapped, algorithm, wrapped_under) in rows {
        let stored = match (wrapped, algorithm, wrapped_under) {
            (Some(wrapped), Some(algorithm), Some(wrapped_under)) => {
                Some((wrapped, algorithm, wrapped_under))
            }
            (None, None, None) => None,
            _ => return Err(SubjectError::Unanswered),
        };
        if by_ordinal.insert(ordinal, (key_id, stored)).is_some() {
            return Err(SubjectError::Unanswered);
        }
    }
    let mut keys = BTreeMap::new();
    for (ordinal, (ehr_id, made)) in subjects.iter().zip(generated).enumerate() {
        let ordinal = i32::try_from(ordinal).map_err(|_many| SubjectError::Unanswered)?;
        let (key_id, stored) = by_ordinal
            .remove(&ordinal)
            .ok_or(SubjectError::Unanswered)?;
        let key = match stored {
            Some((wrapped, algorithm, wrapped_under)) => {
                if wrapped_under != kek.id() {
                    return Err(SubjectError::KekMissing {
                        key_id,
                        kek_id: wrapped_under,
                    });
                }
                kek.unwrap_key(key_id, &algorithm, &wrapped)?
            }
            None if key_id == made.key_id() => made,
            None => return Err(SubjectError::Unanswered),
        };
        keys.insert((*ehr_id).to_owned(), key);
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EHR_A: &str = "3f1c2b7a-5d4e-4c3b-9a2f-1e0d9c8b7a61";
    const EHR_B: &str = "9b8a7c6d-2e1f-4a0b-8c9d-0e1f2a3b4c5d";

    fn kek(id: &str) -> Kek {
        Kek::new(id, &[0x4b; 32]).unwrap()
    }

    /// The row of a key the store already held, wrapped under `kek`.
    fn stored(ordinal: i32, key: &SubjectKey, kek: &Kek) -> MadeRow {
        (
            ordinal,
            key.key_id(),
            Some(kek.wrap(key).unwrap()),
            Some(WRAP_ALGORITHM.to_owned()),
            Some(kek.id().to_owned()),
        )
    }

    /// The row of a key the statement inserted.
    fn made(ordinal: i32, key: &SubjectKey) -> MadeRow {
        (ordinal, key.key_id(), None, None, None)
    }

    #[test]
    fn an_inserted_row_answers_the_generated_key_and_a_stored_row_its_own() {
        let kek = kek("kek-1");
        let held = kek.generate_key().unwrap();
        let generated = vec![kek.generate_key().unwrap(), kek.generate_key().unwrap()];
        let new_id = generated[1].key_id();
        let rows = vec![stored(0, &held, &kek), made(1, &generated[1])];
        let keys = answered(&[EHR_A, EHR_B], generated, rows, &kek).unwrap();
        assert_eq!(held.key_id(), keys[EHR_A].key_id());
        assert_eq!(new_id, keys[EHR_B].key_id());
    }

    #[test]
    fn a_stored_row_under_another_key_encryption_key_is_refused() {
        let other = kek("kek-2");
        let held = other.generate_key().unwrap();
        let kek = kek("kek-1");
        let generated = vec![kek.generate_key().unwrap()];
        let refused =
            answered(&[EHR_A], generated, vec![stored(0, &held, &other)], &kek).unwrap_err();
        assert!(
            matches!(&refused, SubjectError::KekMissing { key_id, kek_id } if *key_id == held.key_id() && kek_id == "kek-2"),
            "{refused:?}"
        );
    }

    #[test]
    fn a_subject_the_statement_left_unanswered_is_refused() {
        let kek = kek("kek-1");
        let generated = vec![kek.generate_key().unwrap(), kek.generate_key().unwrap()];
        let rows = vec![made(0, &generated[0])];
        let refused = answered(&[EHR_A, EHR_B], generated, rows, &kek).unwrap_err();
        assert!(matches!(refused, SubjectError::Unanswered), "{refused:?}");
    }

    #[test]
    fn an_inserted_row_naming_another_key_is_refused() {
        let kek = kek("kek-1");
        let stranger = kek.generate_key().unwrap();
        let generated = vec![kek.generate_key().unwrap()];
        let refused = answered(&[EHR_A], generated, vec![made(0, &stranger)], &kek).unwrap_err();
        assert!(matches!(refused, SubjectError::Unanswered), "{refused:?}");
    }

    #[test]
    fn two_rows_for_one_subject_are_refused() {
        let kek = kek("kek-1");
        let generated = vec![kek.generate_key().unwrap()];
        let rows = vec![made(0, &generated[0]), made(0, &generated[0])];
        let refused = answered(&[EHR_A], generated, rows, &kek).unwrap_err();
        assert!(matches!(refused, SubjectError::Unanswered), "{refused:?}");
    }

    #[test]
    fn a_row_with_part_of_a_stored_key_is_refused() {
        let kek = kek("kek-1");
        let generated = vec![kek.generate_key().unwrap()];
        let key_id = generated[0].key_id();
        let rows = vec![(0, key_id, Some(vec![1]), None, None)];
        let refused = answered(&[EHR_A], generated, rows, &kek).unwrap_err();
        assert!(matches!(refused, SubjectError::Unanswered), "{refused:?}");
    }
}
