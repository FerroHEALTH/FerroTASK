// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The change lane's sink over the watch index (PROC 2.0.0 draft, "Data
//! requirements and change detection"; `docs/architecture.md` section 9.3).
//!
//! [`Watches`] takes each commit inside the transaction that moves the
//! feed position. For each changed composition it names the archetypes of
//! the composition's template, as the deployed operational template roots
//! them, looks up the live watches of the event's EHR on those archetypes,
//! and records each match as a variable to read again. A change of an
//! archetype no watch names records nothing and reads nothing from the CDR.
//! With [`Watches::reevaluating`] it also marks, for the EHR's subject key,
//! each deployed decision module a data requirement of which names one of
//! those archetypes, so the scheduler evaluates it again for its A2b outputs
//! (`docs/architecture.md` section 10.1, Recomputation).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use ferrotask_engine::change::ChangeEvent;
use ferrotask_engine::retrieve::templates::archetype_ids;
use ferrotask_store::feed::{ChangeSink, FeedError};
use ferrotask_store::reevaluation;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::subject;
use ferrotask_store::watch;
use sqlx::PgConnection;
use sqlx::PgPool;

pub mod rereads;

/// A stored operational template that does not read.
#[derive(Debug, thiserror::Error)]
#[error("the stored operational template {template_id} does not read")]
pub struct UnreadTemplate {
    template_id: String,
    #[source]
    source: Box<dyn std::error::Error + Send + Sync>,
}

/// The archetype ids each stored template roots, by content hash.
type Archetypes = BTreeMap<Vec<u8>, Arc<BTreeSet<String>>>;

/// The watch index as the change lane's sink.
#[derive(Debug, Clone)]
pub struct Watches {
    lookup: Arc<LookupKeys>,
    archetypes: Arc<Mutex<Archetypes>>,
    reevaluating: Option<Reevaluating>,
}

/// What marking a module for a new subject needs: the store a subject key
/// is made in, and the key-encryption key it is wrapped under.
#[derive(Clone)]
struct Reevaluating {
    pool: PgPool,
    kek: Arc<Kek>,
}

impl std::fmt::Debug for Reevaluating {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reevaluating").finish_non_exhaustive()
    }
}

impl Watches {
    /// Returns the sink that finds an event's EHR under every key of
    /// `lookup`.
    #[must_use]
    pub fn new(lookup: Arc<LookupKeys>) -> Self {
        Self {
            lookup,
            archetypes: Arc::default(),
            reevaluating: None,
        }
    }

    /// Returns this sink also marking the modules a change touches for
    /// evaluation again, making the EHR's subject key in `pool` under `kek`
    /// when the store holds none yet.
    #[must_use]
    pub fn reevaluating(mut self, pool: PgPool, kek: Arc<Kek>) -> Self {
        self.reevaluating = Some(Reevaluating { pool, kek });
        self
    }

    /// Marks, inside `tx`, every deployed module a data requirement of which
    /// names one of `archetypes`, for the EHR `ehr`.
    async fn mark(
        &self,
        tx: &mut PgConnection,
        ehr: &str,
        archetypes: &BTreeSet<String>,
    ) -> Result<(), FeedError> {
        let Some(reevaluating) = &self.reevaluating else {
            return Ok(());
        };
        let touched: Vec<Vec<u8>> = reevaluation::deployed(&mut *tx)
            .await?
            .into_iter()
            .filter(|module| module.archetypes.iter().any(|id| archetypes.contains(id)))
            .map(|module| module.artefact_hash)
            .collect();
        if touched.is_empty() {
            return Ok(());
        }
        let key = subject::key_for(&reevaluating.pool, ehr, &self.lookup, &reevaluating.kek)
            .await
            .map_err(|error| FeedError::Sink(Box::new(error)))?;
        for artefact in touched {
            reevaluation::mark(&mut *tx, key.key_id(), &artefact).await?;
        }
        Ok(())
    }

    /// Returns the archetype ids every stored template with the id
    /// `template_id` roots; none for a template the store does not hold.
    async fn archetypes_of(
        &self,
        tx: &mut PgConnection,
        template_id: &str,
    ) -> Result<Vec<String>, FeedError> {
        let hashes: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT content_hash FROM template WHERE template_id = $1 ORDER BY content_hash",
        )
        .bind(template_id)
        .fetch_all(&mut *tx)
        .await?;
        let mut found = BTreeSet::new();
        for hash in hashes {
            let known = self
                .archetypes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&hash)
                .cloned();
            let ids = if let Some(ids) = known {
                ids
            } else {
                let ids = Arc::new(read_template(tx, &hash, template_id).await?);
                self.archetypes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(hash, Arc::clone(&ids));
                ids
            };
            found.extend(ids.iter().cloned());
        }
        Ok(found.into_iter().collect())
    }
}

/// Reads the archetype ids of the stored template `hash`.
async fn read_template(
    tx: &mut PgConnection,
    hash: &[u8],
    template_id: &str,
) -> Result<BTreeSet<String>, FeedError> {
    let unread = |source: Box<dyn std::error::Error + Send + Sync>| {
        FeedError::Sink(Box::new(UnreadTemplate {
            template_id: template_id.to_owned(),
            source,
        }))
    };
    let content: Vec<u8> =
        sqlx::query_scalar("SELECT content FROM template WHERE content_hash = $1")
            .bind(hash)
            .fetch_one(&mut *tx)
            .await?;
    let xml = String::from_utf8(content).map_err(|error| unread(Box::new(error)))?;
    let template = openehr_its::opt14::from_xml(&xml).map_err(|error| unread(Box::new(error)))?;
    Ok(archetype_ids(&template))
}

impl ChangeSink for Watches {
    async fn apply(&self, tx: &mut PgConnection, event: &ChangeEvent) -> Result<(), FeedError> {
        {
            let (Some(ehr), Some(contribution)) = (&event.ehr_id, &event.contribution) else {
                return Ok(());
            };
            let indexes = self.lookup.indexes(ehr.as_str());
            let templates: BTreeSet<&str> = event
                .versions
                .iter()
                .filter_map(|version| version.template_id.as_deref())
                .collect();
            let mut changed = BTreeSet::new();
            for template in templates {
                let archetypes = self.archetypes_of(tx, template).await?;
                changed.extend(archetypes.iter().cloned());
                let watched = watch::matching(tx, &indexes, &archetypes, Some(template))
                    .await
                    .map_err(|error| FeedError::Sink(Box::new(error)))?;
                for one in &watched {
                    watch::note(
                        tx,
                        one,
                        contribution.as_str(),
                        event.committed_at.as_deref(),
                    )
                    .await
                    .map_err(|error| FeedError::Sink(Box::new(error)))?;
                }
            }
            self.mark(tx, ehr.as_str(), &changed).await?;
            Ok(())
        }
    }
}
