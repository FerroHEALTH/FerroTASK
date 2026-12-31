// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The marks of the subjects whose deployed decision modules are due to be
//! evaluated again for their A2b outputs (`docs/architecture.md` section
//! 10.1, Recomputation).
//!
//! A change touching one of a module's data requirements for an EHR marks
//! that module for the EHR's subject key ([`mark`], from the change lane's
//! sink, in the transaction that moves the feed position), and a new task
//! execution of the EHR marks every module through the store's own trigger.
//! The scheduler takes the marks ([`take`]) and removes each it evaluated
//! ([`done`]), so a mark survives a restart and a mark another replica holds
//! is skipped. No specification governs this: our own design.

use sqlx::PgConnection;
use uuid::Uuid;

/// One mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The mark's id.
    pub id: i64,
    /// The subject key of the EHR.
    pub key_id: Uuid,
    /// The module marked, `None` for every module.
    pub artefact_hash: Option<Vec<u8>>,
}

/// Marks, in one statement inside `tx`, each module of `marks` for its subject.
///
/// Each mark is a subject key and the module's content hash. A mark
/// already standing, or named twice, stays one, and the new marks take
/// their ids in the order of `marks`. An empty run runs no statement.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn mark(tx: &mut PgConnection, marks: &[(Uuid, &[u8])]) -> Result<(), sqlx::Error> {
    if marks.is_empty() {
        return Ok(());
    }
    let (key_ids, artefact_hashes): (Vec<Uuid>, Vec<&[u8]>) = marks.iter().copied().unzip();
    sqlx::query(
        "INSERT INTO reevaluation (key_id, artefact_hash) \
         SELECT key_id, artefact_hash \
         FROM unnest($1::uuid[], $2::bytea[]) WITH ORDINALITY AS run (key_id, artefact_hash, place) \
         ORDER BY place \
         ON CONFLICT DO NOTHING",
    )
    .bind(key_ids)
    .bind(artefact_hashes)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Takes up to `limit` marks, oldest first, locked for the rest of `tx` so
/// no other replica takes them; a mark another transaction holds is
/// skipped, and so is one whose subject an erasure holds.
///
/// `tx` holds each mark's subject key too, so an erasure waits for the
/// evaluation and then takes along what it kept (`docs/architecture.md`
/// section 8.5, "Writers and the erasure"), and a mark whose subject
/// another replica evaluates is skipped: two evaluations of one subject
/// never run at once, so the later one reads the later record.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn take(tx: &mut PgConnection, limit: i64) -> Result<Vec<Mark>, sqlx::Error> {
    let rows: Vec<(i64, Uuid, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT r.mark_id, r.key_id, r.artefact_hash \
         FROM reevaluation r JOIN subject_key k ON k.key_id = r.key_id \
         ORDER BY r.mark_id LIMIT $1 \
         FOR UPDATE OF r SKIP LOCKED FOR NO KEY UPDATE OF k SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, key_id, artefact_hash)| Mark {
            id,
            key_id,
            artefact_hash,
        })
        .collect())
}

/// Removes the mark `id`, inside `tx`.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn done(tx: &mut PgConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM reevaluation WHERE mark_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// The archetypes the data requirements of a deployed decision module name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirements {
    /// The module's content hash.
    pub artefact_hash: Vec<u8>,
    /// The archetype id of each data requirement.
    pub archetypes: Vec<String>,
}

/// The members of a decision module's canonical form this read needs.
#[derive(serde::Deserialize)]
struct Read {
    #[serde(default)]
    data_requirements: Vec<Requirement>,
}

#[derive(serde::Deserialize)]
struct Requirement {
    archetype_id: String,
}

/// Returns the data requirements' archetypes of every decision module a
/// current deployment serves, in artefact hash order.
///
/// # Errors
///
/// Returns the failing statement's error, or a decode error for a stored
/// module that does not read.
pub async fn deployed(conn: &mut PgConnection) -> Result<Vec<Requirements>, sqlx::Error> {
    let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT DISTINCT artefact.content_hash, artefact.canonical FROM \
         (SELECT DISTINCT ON (deployment_id) artefact_hash, withdrawn FROM deployment \
          ORDER BY deployment_id, version DESC) current \
         JOIN artefact ON artefact.content_hash = current.artefact_hash AND artefact.kind = 'cds' \
         WHERE NOT current.withdrawn \
         ORDER BY artefact.content_hash",
    )
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|(artefact_hash, canonical)| {
            let read: Read = serde_json::from_slice(&canonical)
                .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
            Ok(Requirements {
                artefact_hash,
                archetypes: read
                    .data_requirements
                    .into_iter()
                    .map(|requirement| requirement.archetype_id)
                    .collect(),
            })
        })
        .collect()
}
