// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The set of loaded decision modules, each keyed by its complete
//! identifier (CDS 3.0.0 draft, master03, Identity and versions: "References
//! pin one version"), and the loaded module an evaluation reads.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use sha2::Digest as _;

use ferrotask_engine::retrieve::compile::CompiledRequirement;
use ferrotask_tp::source::ModuleSource;
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::module::module_signature::ModuleSignature;
use openehr_cds::draft::cds_3_0::module::signature_item::SignatureItem;

use crate::check::expr::Expressions;
use crate::check::{Ctx, items, run};
use crate::load::{LoadContext, deployed_literal};
use crate::read::read;
use crate::refusal::{Findings, LoadCode, LoadError};
use ferrotask_engine::cdr::{Query, StoredQuery};
use ferrotask_engine::governance::Deployment;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_tp::canonical::{DigestAlgorithm, artefact_bytes, authentication_bytes};
use ferrotask_tp::id::ModuleIdParts;
use ferrotask_tp::library::admits_move;

/// A module that passed every load check.
#[derive(Debug)]
pub struct LoadedModule {
    module: DecisionModule,
    id: ModuleIdParts,
    state: LifecycleState,
    canonical: Vec<u8>,
    authentication: Option<Vec<u8>>,
    expressions: Expressions,
    requirements: Vec<CompiledRequirement>,
    imports: BTreeMap<String, Arc<LoadedModule>>,
}

impl LoadedModule {
    /// Returns the module as read onto the generated model.
    #[must_use]
    pub fn module(&self) -> &DecisionModule {
        &self.module
    }

    /// Returns the parts of the module's identifier.
    #[must_use]
    pub fn id(&self) -> &ModuleIdParts {
        &self.id
    }

    /// Returns the module's lifecycle state.
    #[must_use]
    pub fn state(&self) -> LifecycleState {
        self.state
    }

    /// Returns the canonical bytes of the module (master12, Canonical form).
    #[must_use]
    pub fn canonical(&self) -> &[u8] {
        &self.canonical
    }

    /// Returns the RFC 8785 bytes of the module's `authentication` member,
    /// which its canonical form leaves out, `None` when it carries none.
    #[must_use]
    pub fn authentication(&self) -> Option<&[u8]> {
        self.authentication.as_deref()
    }

    /// Returns the SHA-256 of the canonical bytes, the content hash the
    /// store keys the module's artefact by and its stored queries are named
    /// from (`CompiledRequirement::stored_query`).
    #[must_use]
    pub fn content_hash(&self) -> [u8; 32] {
        sha2::Sha256::digest(&self.canonical).into()
    }

    /// Returns the module's content digest under `algorithm`.
    #[must_use]
    pub fn digest(&self, algorithm: DigestAlgorithm) -> ContentDigest {
        ContentDigest {
            algorithm: algorithm.name().to_owned(),
            value: algorithm.hex(&self.canonical),
        }
    }

    /// Returns every expression of the module, typed at load, by the JSON
    /// pointer of the member holding its text.
    #[must_use]
    pub fn expressions(&self) -> &Expressions {
        &self.expressions
    }

    /// Returns the module's data requirements, each checked and compiled to
    /// its AQL query at load, in the order the module lists them.
    #[must_use]
    pub fn requirements(&self) -> &[CompiledRequirement] {
        &self.requirements
    }

    /// Returns the stored queries an evaluation of the module runs: one per
    /// data requirement of it and of every module it imports, each once.
    #[must_use]
    pub fn stored_queries(&self) -> Vec<StoredQuery> {
        let mut queries: BTreeMap<Query, StoredQuery> = BTreeMap::new();
        let mut stack = vec![self];
        while let Some(module) = stack.pop() {
            for requirement in &module.requirements {
                let stored = requirement.stored_query();
                queries.insert(stored.query().clone(), stored);
            }
            stack.extend(module.imports.values().map(Arc::as_ref));
        }
        queries.into_values().collect()
    }

    /// Returns the loaded module each import alias names.
    #[must_use]
    pub fn imports(&self) -> &BTreeMap<String, Arc<LoadedModule>> {
        &self.imports
    }

    /// Returns the module's signature, its inputs and outputs as typed items
    /// (master03, `DECISION_MODULE.signature()`).
    #[must_use]
    pub fn signature(&self) -> ModuleSignature {
        let inputs: Vec<SignatureItem> = items(&self.module.inputs)
            .iter()
            .map(|input| SignatureItem {
                name: input.name.clone(),
                r#type: input.r#type.clone(),
                min: input.min.unwrap_or(0),
                max: input.max,
                data_requirement: input.data_requirement.clone(),
                element: input.element.clone(),
            })
            .collect();
        let outputs: Vec<SignatureItem> = items(&self.module.outputs)
            .iter()
            .map(|output| SignatureItem {
                name: output.name.clone(),
                r#type: output.r#type.clone(),
                min: 0,
                max: None,
                data_requirement: None,
                element: None,
            })
            .collect();
        ModuleSignature {
            inputs: (!inputs.is_empty()).then_some(inputs),
            outputs: (!outputs.is_empty()).then_some(outputs),
        }
    }

    /// Returns the data requirements of the module and of every module in its
    /// import closure, each once, with the identifier of the module that
    /// declares it (master03, `DECISION_MODULE.all_data_requirements()`).
    #[must_use]
    pub fn all_data_requirements(&self) -> Vec<(&str, &DataRequirement)> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&LoadedModule> = vec![self];
        while let Some(module) = stack.pop() {
            if !seen.insert(module.module.id.value.as_str()) {
                continue;
            }
            out.extend(
                items(&module.module.data_requirements)
                    .iter()
                    .map(|requirement| (module.module.id.value.as_str(), requirement)),
            );
            stack.extend(module.imports.values().map(Arc::as_ref));
        }
        out
    }
}

/// Why a module was not loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadFailure {
    /// The module fails load checks.
    #[error(transparent)]
    Refused(#[from] LoadError),
    /// A module with the same identifier and other content is loaded: the
    /// content of a version never changes (master03, Lifecycle).
    #[error("`{id}` is loaded with other content")]
    Conflict {
        /// The identifier.
        id: String,
    },
}

/// Why a module was not loaded in the lifecycle state a move set.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MovedFailure {
    /// The module does not load.
    #[error(transparent)]
    Load(#[from] LoadFailure),
    /// No move reaches the state from the state the module declares, or the
    /// module is loaded in another state (master03, "Lifecycle").
    #[error("`{id}` is not in the lifecycle state `{}`", state.as_str())]
    NoMove {
        /// The identifier.
        id: String,
        /// The state it was to be in.
        state: LifecycleState,
    },
}

/// A module the load checks admitted, or the one already loaded under its
/// identifier with the same content.
enum Admission {
    Loaded(Arc<LoadedModule>),
    New(Box<LoadedModule>),
}

/// The loaded modules, by complete identifier.
#[derive(Debug, Default)]
pub struct ModuleSet {
    modules: BTreeMap<String, Arc<LoadedModule>>,
}

impl ModuleSet {
    /// Returns the loaded module with the complete identifier `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Arc<LoadedModule>> {
        self.modules.get(id)
    }

    /// Loads a module from its JSON form, after every load check of
    /// master13 passes; the modules it imports are loaded first.
    ///
    /// Loading the same content again returns the module already loaded.
    ///
    /// # Errors
    ///
    /// Returns [`LoadFailure::Refused`] with every failing check, and
    /// [`LoadFailure::Conflict`] when the identifier is loaded with other
    /// content.
    pub fn load(
        &mut self,
        text: &str,
        context: &LoadContext<'_>,
    ) -> Result<Arc<LoadedModule>, LoadFailure> {
        match self.admit(text, context)? {
            Admission::Loaded(loaded) => Ok(loaded),
            Admission::New(module) => Ok(self.insert(*module)),
        }
    }

    /// Loads a module as [`ModuleSet::load`] does, in the lifecycle state
    /// `effective`: its latest `set_lifecycle_state` move, or the state its
    /// description declares while it has none.
    ///
    /// The module passes the load checks of the state it declares, and
    /// `effective` is that state or one a move on a loaded module reaches:
    /// `published` to `deprecated`, `development` or `release_candidate` to
    /// `rejected` (master03, "Lifecycle"). An evaluation reads the loaded
    /// module's state, so a `deprecated` one is evaluated with its warning.
    ///
    /// # Errors
    ///
    /// Returns what [`ModuleSet::load`] returns, [`LoadFailure::Refused`]
    /// with `L-LIFECYCLE-REJECTED` when `effective` is `rejected`, each as
    /// [`MovedFailure::Load`], and [`MovedFailure::NoMove`] when no move reaches `effective` from the
    /// declared state or the module is loaded in another state.
    pub fn load_moved(
        &mut self,
        text: &str,
        context: &LoadContext<'_>,
        effective: LifecycleState,
    ) -> Result<Arc<LoadedModule>, MovedFailure> {
        let module = match self.admit(text, context)? {
            Admission::Loaded(loaded) if loaded.state == effective => return Ok(loaded),
            Admission::Loaded(loaded) => {
                return Err(MovedFailure::NoMove {
                    id: loaded.module.id.value.clone(),
                    state: effective,
                });
            }
            Admission::New(module) => *module,
        };
        if module.state != effective && !admits_move(module.state.as_str(), effective.as_str()) {
            return Err(MovedFailure::NoMove {
                id: module.module.id.value.clone(),
                state: effective,
            });
        }
        // NOTE: CDS 3.0.0 draft master03, "Lifecycle": an engine evaluates no loaded module that moves to rejected; master13 names its code.
        if effective == LifecycleState::Rejected {
            let mut findings = Findings::default();
            findings.refuse(
                LoadCode::LifecycleRejected,
                "/description/lifecycle_state",
                "the module was moved to rejected",
            );
            return Err(LoadFailure::Refused(findings.refused()).into());
        }
        Ok(self.insert(LoadedModule {
            state: effective,
            ..module
        }))
    }

    /// Runs every load check on the module `text`, or finds it loaded.
    fn admit(&self, text: &str, context: &LoadContext<'_>) -> Result<Admission, LoadFailure> {
        let mut findings = Findings::default();
        let Some(read) = read(text, &mut findings) else {
            return Err(findings.refused().into());
        };
        let (canonical, authentication) = match artefact_bytes(&read.form)
            .and_then(|canonical| Ok((canonical, authentication_bytes(&read.form)?)))
        {
            Ok(bytes) => bytes,
            Err(error) => {
                findings.refuse(LoadCode::JsonShape, "", error.to_string());
                return Err(findings.refused().into());
            }
        };
        let id = read.module.id.value.clone();
        if let Some(loaded) = self.modules.get(&id) {
            return if loaded.canonical == canonical {
                Ok(Admission::Loaded(Arc::clone(loaded)))
            } else {
                Err(LoadFailure::Conflict { id })
            };
        }
        let none = BTreeMap::new();
        let mut ctx = Ctx::new(&read.module, &canonical, context, self, &none);
        let (expressions, requirements) = run(&mut ctx);
        let parts = ctx.id.clone();
        let state = ctx.state;
        let findings = ctx.into_findings();
        let (Some(parts), Some(state)) = (parts.filter(|_| findings.is_clean()), state) else {
            return Err(findings.refused().into());
        };
        let imports = items(&read.module.imports)
            .iter()
            .filter_map(|import| {
                Some((
                    import.alias.clone(),
                    Arc::clone(self.modules.get(&import.module.value)?),
                ))
            })
            .collect();
        Ok(Admission::New(Box::new(LoadedModule {
            module: read.module,
            id: parts,
            state,
            canonical,
            authentication,
            expressions,
            requirements,
            imports,
        })))
    }

    /// Adds `module` to the set under its identifier.
    fn insert(&mut self, module: LoadedModule) -> Arc<LoadedModule> {
        let loaded = Arc::new(module);
        self.modules
            .insert(loaded.module.id.value.clone(), Arc::clone(&loaded));
        loaded
    }

    /// Checks a loaded module again for a deployment: the deployed parameter
    /// values, the tables under them, the deployment's ceiling and the
    /// module's lifecycle state `state`, its latest move or its description's.
    ///
    /// A `rejected` module takes no deployment and a `deprecated` one no new
    /// deployment; `development`, `release_candidate` and `published` are
    /// deployed, the first two for evaluations that are not for clinical
    /// use (master03, "Lifecycle").
    ///
    /// # Errors
    ///
    /// Returns [`LoadError`] with every failing deployment check.
    pub fn check_deployment(
        &self,
        module: &LoadedModule,
        state: LifecycleState,
        (deployment, new): (&Deployment, bool),
        context: &LoadContext<'_>,
    ) -> Result<(), LoadError> {
        let literals: BTreeMap<String, String> = deployment
            .parameters
            .iter()
            .filter_map(|supplied| {
                deployed_literal(module, supplied).map(|literal| (supplied.name.clone(), literal))
            })
            .collect();
        let mut ctx = Ctx::new(&module.module, &module.canonical, context, self, &literals);
        let declared = items(&module.module.parameters);
        for supplied in &deployment.parameters {
            match declared.iter().position(|p| p.name == supplied.name) {
                None => ctx.refuse(
                    LoadCode::Param,
                    "/parameters",
                    format!("the module declares no parameter `{}`", supplied.name),
                ),
                Some(index) if !literals.contains_key(&supplied.name) => ctx.refuse(
                    LoadCode::Param,
                    format!("/parameters/{index}"),
                    format!(
                        "the deployed value of `{}` is no value of its type",
                        supplied.name
                    ),
                ),
                Some(_) => {}
            }
        }
        if deployment.ceiling() == AutomationCeiling::UnattendedDerived
            && module.module.automation_ceiling != Some(AutomationCeiling::UnattendedDerived)
        {
            ctx.refuse(
                LoadCode::Ceiling,
                "/automation_ceiling",
                "the deployment's ceiling exceeds the module's",
            );
        }
        // NOTE: CDS 3.0.0 draft master03, "Lifecycle": an engine evaluates no loaded module that moves to rejected, so none is deployed.
        match state {
            LifecycleState::Rejected => ctx.refuse(
                LoadCode::LifecycleRejected,
                "/description/lifecycle_state",
                "a rejected module is never deployed",
            ),
            LifecycleState::Deprecated if new => ctx.refuse(
                LoadCode::Deprecated,
                "/description/lifecycle_state",
                "a deprecated module is never deployed anew",
            ),
            _ => {}
        }
        let _checked = run(&mut ctx);
        ctx.into_findings()
            .keep(&[
                LoadCode::Param,
                LoadCode::TableOverlap,
                LoadCode::TableIncomplete,
                LoadCode::Ceiling,
                LoadCode::Deprecated,
                LoadCode::LifecycleRejected,
            ])
            .finish()
    }
}

impl ModuleSource for ModuleSet {
    fn module(&self, id: &str) -> Option<&DecisionModule> {
        self.modules.get(id).map(|loaded| &loaded.module)
    }
}
