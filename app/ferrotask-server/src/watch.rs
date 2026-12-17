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
//! (`docs/architecture.md` section 10.1, Recomputation). The subject keys a
//! run of commits needs are made inside its transaction, in one statement
//! for the run, and its marks in one more, so a page that rolls back leaves
//! no key and no mark.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use ferrotask_engine::change::ChangeEvent;
use ferrotask_engine::retrieve::templates::archetype_ids;
use ferrotask_store::feed::{ChangeSink, FeedError};
use ferrotask_store::reevaluation;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::subject::{self, SubjectError};
use ferrotask_store::watch;
use sqlx::PgConnection;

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
    kek: Option<Arc<Kek>>,
}

impl Watches {
    /// Returns the sink that finds an event's EHR under every key of
    /// `lookup`.
    #[must_use]
    pub fn new(lookup: Arc<LookupKeys>) -> Self {
        Self {
            lookup,
            archetypes: Arc::default(),
            kek: None,
        }
    }

    /// Returns this sink also marking the modules a change touches for
    /// evaluation again, making each EHR's subject key under `kek`, inside
    /// the page's transaction, when the store holds none yet.
    #[must_use]
    pub fn reevaluating(mut self, kek: Arc<Kek>) -> Self {
        self.kek = Some(kek);
        self
    }

    /// Marks, inside `tx`, for each EHR of `changed`, every deployed module
    /// a data requirement of which names one of the EHR's changed
    /// archetypes, making the subject keys of those EHRs in one statement
    /// and the marks in another.
    async fn mark(
        &self,
        tx: &mut PgConnection,
        changed: &BTreeMap<&str, BTreeSet<String>>,
    ) -> Result<(), FeedError> {
        let Some(kek) = &self.kek else {
            return Ok(());
        };
        if changed.values().all(BTreeSet::is_empty) {
            return Ok(());
        }
        let deployed = reevaluation::deployed(&mut *tx).await?;
        let touched: Vec<(&str, Vec<&[u8]>)> = changed
            .iter()
            .map(|(ehr, archetypes)| {
                let modules: Vec<&[u8]> = deployed
                    .iter()
                    .filter(|module| module.archetypes.iter().any(|id| archetypes.contains(id)))
                    .map(|module| module.artefact_hash.as_slice())
                    .collect();
                (*ehr, modules)
            })
            .filter(|(_, modules)| !modules.is_empty())
            .collect();
        if touched.is_empty() {
            return Ok(());
        }
        let ehrs: Vec<&str> = touched.iter().map(|(ehr, _)| *ehr).collect();
        let keys = subject::make::keys_for(&mut *tx, &ehrs, &self.lookup, kek)
            .await
            .map_err(|error| FeedError::Sink(Box::new(error)))?;
        let mut marks = Vec::new();
        for (ehr, modules) in touched {
            let key = keys
                .get(ehr)
                .ok_or_else(|| FeedError::Sink(Box::new(SubjectError::Unanswered)))?;
            marks.extend(modules.into_iter().map(|artefact| (key.key_id(), artefact)));
        }
        reevaluation::mark(&mut *tx, &marks).await?;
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
    async fn apply(&self, tx: &mut PgConnection, events: &[ChangeEvent]) -> Result<(), FeedError> {
        let mut changed: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for event in events {
            let (Some(ehr), Some(contribution)) = (&event.ehr_id, &event.contribution) else {
                continue;
            };
            let indexes = self.lookup.indexes(ehr.as_str());
            let templates: BTreeSet<&str> = event
                .versions
                .iter()
                .filter_map(|version| version.template_id.as_deref())
                .collect();
            let of_ehr = changed.entry(ehr.as_str()).or_default();
            for template in templates {
                let archetypes = self.archetypes_of(tx, template).await?;
                of_ehr.extend(archetypes.iter().cloned());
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
        }
        self.mark(tx, &changed).await
    }
}
