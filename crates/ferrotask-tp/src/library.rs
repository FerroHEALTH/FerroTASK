// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The loaded definitions: `load_definition`, `validate_definition`,
//! `get_definition`, `list_definitions` and `set_lifecycle_state` of the
//! PROC 2.0.0 draft ("Definition operations").
//!
//! A loaded definition is immutable and keyed by its `DEFINITION_ID` and
//! the SHA-256 hash of its canonical JSON (rule D8): loading the same
//! content again returns the loaded version, and other content under a
//! loaded identifier is refused. The one change a loaded definition admits
//! is its lifecycle state, by the moves that keep its identifier valid.
//! The library lives in memory; the store that persists it is no
//! specification's and joins with its own issue.

use std::collections::BTreeMap;
use std::fmt;

use ferrotask_operator_api::lifecycle::LifecycleState;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use sha2::{Digest, Sha256};

use crate::read::{ReadError, read};
use crate::refusal::{Fault, Refusal};
use crate::rules::{self, Ports};
use crate::signature::SignatureCheck;
use crate::source::{DefinitionSource, ExpressionCheck, ModuleSource, TemplateCheck};

/// The SHA-256 hash of a definition's canonical JSON.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    fn of(definition: &ProcDefinition) -> Result<Self, LoadError> {
        let json = serde_json::to_vec(definition).map_err(LoadError::Write)?;
        Ok(Self(Sha256::digest(&json).into()))
    }

    /// Returns the hash's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha-256:{}", hex::encode(self.0))
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// One loaded definition version.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    definition: ProcDefinition,
    hash: ContentHash,
}

impl Loaded {
    /// Returns the definition.
    #[must_use]
    pub fn definition(&self) -> &ProcDefinition {
        &self.definition
    }

    /// Returns the hash of the content as loaded.
    #[must_use]
    pub fn hash(&self) -> ContentHash {
        self.hash
    }

    /// Returns the definition's lifecycle state, if it has a description.
    #[must_use]
    pub fn lifecycle_state(&self) -> Option<&str> {
        lifecycle_state(&self.definition)
    }
}

/// A definition the library does not load.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The reader refuses the document.
    #[error("the definition does not read")]
    Read(#[source] ReadError),
    /// The definition breaks one or more definition rules.
    #[error("the definition breaks {} definition rule(s)", .0.len())]
    Refused(Vec<Refusal>),
    /// No definition is loaded under the identifier.
    #[error("no definition is loaded under `{id}`")]
    NotLoaded {
        /// The identifier asked for.
        id: String,
    },
    /// The definition could not be written as canonical JSON to hash it.
    #[error("the definition could not be written as canonical JSON")]
    Write(#[source] serde_json::Error),
}

/// The loaded definitions, in identifier order.
#[derive(Debug, Clone, Default)]
pub struct Library {
    loaded: BTreeMap<String, Loaded>,
}

impl DefinitionSource for Library {
    fn definition(&self, id: &str) -> Option<&ProcDefinition> {
        self.loaded.get(id).map(Loaded::definition)
    }
}

impl Library {
    /// Reads `json` and checks it against the definition rules, without
    /// loading it (`validate_definition`).
    ///
    /// A published definition's signatures verify under `signatures`, the
    /// keys the deployment trusts (PROC 2.0.0 draft, "Approval and
    /// publication").
    ///
    /// # Errors
    ///
    /// [`LoadError::Read`] when the document does not read,
    /// [`LoadError::Refused`] with every refusal when it breaks a rule, and
    /// [`LoadError::Write`] when it cannot be written as canonical JSON for
    /// the template check.
    pub fn validate(
        &self,
        json: &[u8],
        modules: &dyn ModuleSource,
        expressions: &dyn ExpressionCheck,
        templates: &dyn TemplateCheck,
        signatures: &dyn SignatureCheck,
    ) -> Result<ProcDefinition, LoadError> {
        let definition = read(json).map_err(LoadError::Read)?;
        let ports = Ports {
            definitions: self,
            modules,
            expressions,
            signatures,
        };
        let mut refusals = rules::check(&definition, ports);
        refusals.extend(rules::template::check(&definition, templates).map_err(LoadError::Write)?);
        if refusals.is_empty() {
            Ok(definition)
        } else {
            Err(LoadError::Refused(refusals))
        }
    }

    /// Validates `json` and loads it under its `DEFINITION_ID`
    /// (`load_definition`). Loading content already loaded under its
    /// identifier returns the loaded version.
    ///
    /// # Errors
    ///
    /// As [`Self::validate`], and [`LoadError::Refused`] naming D8 when
    /// other content is loaded under the identifier.
    pub fn load(
        &mut self,
        json: &[u8],
        modules: &dyn ModuleSource,
        expressions: &dyn ExpressionCheck,
        templates: &dyn TemplateCheck,
        signatures: &dyn SignatureCheck,
    ) -> Result<&Loaded, LoadError> {
        let definition = self.validate(json, modules, expressions, templates, signatures)?;
        let hash = ContentHash::of(&definition)?;
        let id = definition_id(&definition).to_owned();
        if let Some(loaded) = self.loaded.get(&id)
            && loaded.hash != hash
        {
            return Err(LoadError::Refused(vec![Refusal {
                path: "/definition_id/value".to_owned(),
                fault: Fault::Changed { id },
            }]));
        }
        Ok(self.loaded.entry(id).or_insert(Loaded { definition, hash }))
    }

    /// Returns the definition loaded under `id` (`get_definition`).
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Loaded> {
        self.loaded.get(id)
    }

    /// Returns every loaded identifier, in order (`list_definitions`).
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.loaded.keys().map(String::as_str)
    }

    /// Moves the definition loaded under `id` to `state`
    /// (`set_lifecycle_state`): from `published` to `deprecated`, or from
    /// `development` or `release_candidate` to `rejected`.
    ///
    /// # Errors
    ///
    /// [`LoadError::NotLoaded`] when nothing is loaded under `id`, and
    /// [`LoadError::Refused`] naming D8 for any other move.
    pub fn set_lifecycle_state(&mut self, id: &str, state: &str) -> Result<(), LoadError> {
        let loaded = self
            .loaded
            .get_mut(id)
            .ok_or_else(|| LoadError::NotLoaded { id: id.to_owned() })?;
        let from = lifecycle_state(&loaded.definition)
            .unwrap_or_default()
            .to_owned();
        let allowed = admits_move(&from, state);
        let description = match &mut loaded.definition {
            ProcDefinition::WorkPlan(plan) => plan.description.as_deref_mut(),
            ProcDefinition::TaskDefinition(task) => task.description.as_deref_mut(),
        };
        match description {
            Some(description) if allowed => {
                state.clone_into(&mut description.lifecycle_state);
                Ok(())
            }
            _ => Err(LoadError::Refused(vec![Refusal {
                path: "/description/lifecycle_state".to_owned(),
                fault: Fault::LifecycleMove {
                    from,
                    to: state.to_owned(),
                },
            }])),
        }
    }
}

/// Returns whether `set_lifecycle_state` moves a loaded definition from
/// the lifecycle state `from` to `to`.
#[must_use]
pub fn admits_move(from: &str, to: &str) -> bool {
    // NOTE: PROC 2.0.0 draft, "Versioning": only the moves that keep the
    // identifier valid are made on a loaded definition.
    matches!(
        (LifecycleState::named(from), LifecycleState::named(to)),
        (
            Some(LifecycleState::Published),
            Some(LifecycleState::Deprecated)
        ) | (
            Some(LifecycleState::Development | LifecycleState::ReleaseCandidate),
            Some(LifecycleState::Rejected)
        )
    )
}

fn definition_id(definition: &ProcDefinition) -> &str {
    match definition {
        ProcDefinition::WorkPlan(plan) => &plan.definition_id.value,
        ProcDefinition::TaskDefinition(task) => &task.definition_id.value,
    }
}

/// Returns the lifecycle state `definition`'s description states, if it
/// has a description.
#[must_use]
pub fn lifecycle_state(definition: &ProcDefinition) -> Option<&str> {
    let description = match definition {
        ProcDefinition::WorkPlan(plan) => plan.description.as_deref(),
        ProcDefinition::TaskDefinition(task) => task.description.as_deref(),
    };
    description.map(|d| d.lifecycle_state.as_str())
}
