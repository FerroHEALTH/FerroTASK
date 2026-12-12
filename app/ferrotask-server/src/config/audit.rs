// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[audit]` section: the audit record repository every access record
//! goes to, the spool records wait in, and the category map they are
//! classified by (`docs/architecture.md` sections 11.5 and 25.11).
//!
//! The record is Regulation (EU) 2025/327 Annex II 3.2's, sent as an IHE
//! BALP `AuditEvent` over the ITI-20 ATX: FHIR Feed. The section is
//! bootstrap: every runtime settings step writes its record through this
//! lane, so the lane cannot be configured from the settings it records. No
//! specification governs the keys: our own design, in FerroBRIDGE's shape.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ehds_logging::map::{CategoryMap, Declared, Matching};
use ferrohealth_config::units::{ByteSize, Duration};
use ferrohealth_smart::config::endpoint::{EndpointSection, RetrySection};
use ihe_atna::atna::spool::Bounds;
use serde::{Deserialize, Serialize};

use crate::config::error::Error;

/// The `[audit]` section as written.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditSection {
    /// The audit record repository: its FHIR base as `url`, under which
    /// records are created as `[base]/AuditEvent`, the timeouts, the retry
    /// between deliveries, the TLS and the credentials.
    pub endpoint: EndpointSection,
    /// Whether an `http` base is accepted, for a TLS terminator beside
    /// FerroTASK that the operator answers for.
    pub cleartext: bool,
    /// The directory records are stored in until the repository takes them.
    pub spool_dir: Option<PathBuf>,
    /// The most records the spool holds at once.
    pub max_records: usize,
    /// The most bytes the spool holds at once.
    pub max_size: ByteSize,
    /// The longest storing one record may take.
    pub write_timeout: Duration,
    /// How FerroTASK names itself as the recording system
    /// (`AuditEvent.source.observer`).
    pub source_id: String,
    /// The site FerroTASK runs at (`AuditEvent.source.site`).
    pub site: Option<String>,
    /// The categories the data under each template and archetype belong to.
    pub categories: CategoriesSection,
}

impl Default for AuditSection {
    fn default() -> Self {
        Self {
            endpoint: EndpointSection {
                retry: RetrySection {
                    max_backoff: Duration::from_secs(60),
                    ..RetrySection::default()
                },
                ..EndpointSection::default()
            },
            cleartext: false,
            spool_dir: None,
            max_records: 10_000,
            max_size: ByteSize::from_mib(64),
            write_timeout: Duration::from_secs(2),
            source_id: String::from("ferrotask"),
            site: None,
            categories: CategoriesSection::default(),
        }
    }
}

/// The deployment's category map (Annex II 3.2(c)): each template id and
/// archetype id to its Art 14(1) categories, or to `none`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CategoriesSection {
    /// The national categories the map may name, each `<system>|<code>`.
    pub national: Vec<String>,
    /// The categories of the data under each template id.
    pub templates: BTreeMap<String, Declared>,
    /// The categories of the data under each archetype id.
    pub archetypes: BTreeMap<String, Declared>,
}

/// The `[audit]` section, checked: the spool's place and bounds, and the
/// category map built. The repository's client is built when the lane
/// opens, inside the runtime its TLS needs.
#[derive(Debug, Clone)]
pub struct AuditSettings {
    /// The section as written, for the repository's client.
    pub section: AuditSection,
    /// The spool's directory.
    pub spool: PathBuf,
    /// The spool's bounds.
    pub bounds: Bounds,
    /// The deployment's category map.
    pub categories: CategoryMap,
}

impl AuditSettings {
    /// Returns how long a command-line job waits for the repository to take
    /// its records: one call's timeout and the longest backoff between
    /// rounds (no specification governs the bound: our own design).
    #[must_use]
    pub fn delivery_bound(&self) -> std::time::Duration {
        let endpoint = &self.section.endpoint;
        endpoint
            .timeout
            .get()
            .saturating_add(std::time::Duration::from(endpoint.retry.max_backoff))
    }
}

impl AuditSection {
    /// Checks the section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Missing`] without `spool_dir` or `endpoint.url`,
    /// [`Error::Value`] for a zero bound or an empty `source_id`, and
    /// [`Error::Categories`] for a category map `ehds-logging` refuses.
    pub fn resolve(&self) -> Result<AuditSettings, Error> {
        let spool = self.spool_dir.clone().ok_or_else(|| Error::Missing {
            key: String::from("audit.spool_dir"),
        })?;
        if self.endpoint.url.is_empty() {
            return Err(Error::Missing {
                key: String::from("audit.endpoint.url"),
            });
        }
        for (key, zero) in [
            ("audit.write_timeout", self.write_timeout.is_zero()),
            ("audit.max_size", self.max_size.is_zero()),
            ("audit.max_records", self.max_records == 0),
        ] {
            if zero {
                return Err(Error::Value {
                    key: key.to_owned(),
                    rule: "it bounds every record above zero",
                });
            }
        }
        if self.source_id.trim().is_empty() {
            return Err(Error::Value {
                key: String::from("audit.source_id"),
                rule: "it names the recording system",
            });
        }
        // NOTE: openEHR BASE Release 1.3.0, Identification Package, "Composite Identifiers and
        // Case": template and archetype ids compare case-insensitively.
        let categories = CategoryMap::declare_with(
            Matching::OpenEhr,
            &self.categories.national,
            &self.categories.templates,
            &self.categories.archetypes,
        )
        .map_err(|source| Error::Categories {
            source: Box::new(source),
        })?;
        Ok(AuditSettings {
            section: self.clone(),
            spool,
            bounds: Bounds {
                max_messages: self.max_records,
                max_bytes: self.max_size.bytes(),
                write_timeout: self.write_timeout.get(),
            },
            categories,
        })
    }
}
