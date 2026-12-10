// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt switches as an evaluation reads them (`docs/architecture.md`
//! section 25.10).
//!
//! The caller reads the halts in force in the acting transaction and hands
//! them in as a value; the engine refuses every evaluation of a halted
//! artefact, and every evaluation under the global halt, before it reads
//! anything. No specification governs this: our own design.

use std::collections::BTreeSet;

/// The halts in force when an evaluation starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Halts {
    global: bool,
    artefacts: BTreeSet<String>,
}

impl Halts {
    /// Returns the halts with every switch off.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            global: false,
            artefacts: BTreeSet::new(),
        }
    }

    /// Returns the halts with the global halt on, from its switch or from
    /// safe mode.
    #[must_use]
    pub fn global() -> Self {
        Self {
            global: true,
            artefacts: BTreeSet::new(),
        }
    }

    /// Returns the halts with the artefact of content hash `content_hash`,
    /// lower-case hexadecimal, halted too.
    #[must_use]
    pub fn with_artefact(mut self, content_hash: impl Into<String>) -> Self {
        self.artefacts.insert(content_hash.into());
        self
    }

    /// Returns whether the artefact of content hash `content_hash` is
    /// halted.
    #[must_use]
    pub fn halts(&self, content_hash: &str) -> bool {
        self.global || self.artefacts.contains(content_hash)
    }

    /// Refuses the artefact of content hash `content_hash` when it is
    /// halted.
    ///
    /// # Errors
    ///
    /// Returns [`Halted`] naming the switch that holds it.
    pub fn admit(&self, content_hash: &str) -> Result<(), Halted> {
        if self.global {
            Err(Halted::Global)
        } else if self.artefacts.contains(content_hash) {
            Err(Halted::Artefact)
        } else {
            Ok(())
        }
    }
}

/// An evaluation refused because its artefact is halted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Halted {
    /// The global halt holds every artefact.
    #[error("the global halt holds every evaluation")]
    Global,
    /// The artefact's own halt holds it.
    #[error("the artefact is halted")]
    Artefact,
}
