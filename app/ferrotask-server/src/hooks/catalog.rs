// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deployed decision modules and the triggers each serves
//! (`docs/architecture.md` sections 11.1 and 11.2; CDS 3.0.0 draft, "REST
//! binding (ITS)").
//!
//! A deployment of a decision module is the governance profile's
//! `DEPLOYMENT` ([`Deployment`]): its `TRIGGER_BINDING`s, the default
//! language of its card text, the parameter values in force and the data
//! category its decision records are retained under. One binding of kind `cds_hook` is one CDS
//! Service ([`Service`]), listed by its `service_id`. [`StoreCatalog`] reads
//! the current version of every such deployment whose approval is in force,
//! loads its module against the OPTs the approval names, with the modules
//! it imports and the definitions a `plan_activation` names, and keeps the
//! loaded set until a deployment changes. A deployment whose module or
//! settings do not load serves nothing and is logged. No specification
//! governs this: our own design.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::load::{LoadContext, deployed_literals};
use ferrotask_cds::refusal::LoadError;
use ferrotask_cds::set::{LoadFailure, LoadedModule, ModuleSet, MovedFailure};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::governance::{Deployment, TriggerBinding};
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_store::artefact::ArtefactError;
use ferrotask_store::hook::{self, Serving};
use ferrotask_store::lifecycle;
use ferrotask_store::store::Store;
use ferrotask_tp::canonical::{NoArtefactObject, signed_form};
use ferrotask_tp::source::DefinitionSource;
use openehr_cds::draft::cds_3_0::result::trigger_kind::TriggerKind;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde::Deserialize;

/// One deployed decision module, whatever hooks it binds.
#[derive(Debug, Clone)]
pub struct Deployed {
    /// The deployment.
    pub deployment_id: String,
    /// The loaded module.
    pub module: Arc<LoadedModule>,
    /// The deployment as the governance profile's `DEPLOYMENT`.
    pub deployment: Deployment,
    /// The parameter values in force, each an EL literal, by name.
    pub parameters: BTreeMap<String, String>,
    /// The OPT hashes its approval names, the program it runs.
    pub template_hashes: Vec<[u8; 32]>,
}

/// How a deployed module is named to a reader: its title and its purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// The module's title, or the concept its identifier carries (CDS
    /// 3.0.0 draft master03, "Intended use").
    pub title: String,
    /// The module's purpose in the rendering language.
    pub purpose: Option<String>,
}

/// Describes `module` in the first of `languages` it carries, then in its
/// original language.
#[must_use]
pub fn describe<'a>(
    module: &LoadedModule,
    languages: impl IntoIterator<Item = &'a str>,
) -> Described {
    let definition = module.module();
    let language = ferrotask_cds::render::language(module, languages);
    let item = definition
        .description
        .as_ref()
        .and_then(|description| description.details.as_ref())
        .and_then(|details| details.get(&language).or_else(|| details.values().next()));
    let id = definition.id.value.as_str();
    let concept = id.split_once("::").map_or(id, |(_, rest)| rest);
    let title = item
        .and_then(|item| item.other_details.as_ref()?.get("title").cloned())
        .unwrap_or_else(|| {
            concept
                .split_once(".v")
                .map_or(concept, |(concept, _)| concept)
                .to_owned()
        });
    Described {
        title,
        purpose: item.map(|item| item.purpose.clone()),
    }
}

/// One hook a deployment binds: a `TRIGGER_BINDING` of kind `cds_hook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The service id, the `{id}` of `{baseUrl}/cds-services/{id}`.
    pub id: String,
    /// The hook, such as `patient-view`.
    pub hook: String,
}

impl Binding {
    /// The hook `binding` binds, `None` for a binding of another kind or
    /// one without its hook and service id.
    #[must_use]
    pub fn of(binding: &TriggerBinding) -> Option<Self> {
        (binding.kind == TriggerKind::CdsHook)
            .then(|| {
                Some(Self {
                    id: binding.service_id.clone()?,
                    hook: binding.hook.clone()?,
                })
            })
            .flatten()
    }
}

/// One CDS Service: a hook a deployment binds, with its loaded module.
#[derive(Debug, Clone)]
pub struct Service {
    /// The hook it binds and how discovery lists it.
    pub binding: Binding,
    /// The deployment that binds it.
    pub deployment_id: String,
    /// The loaded module.
    pub module: Arc<LoadedModule>,
    /// The parameter values in force.
    pub parameters: BTreeMap<String, String>,
    /// The data category its decision records are retained under.
    pub data_category: String,
    /// The deployment's default language of card text.
    pub language: Option<String>,
}

impl Service {
    /// Returns the module's content hash.
    #[must_use]
    pub fn artefact_hash(&self) -> [u8; 32] {
        self.module.content_hash()
    }
}

/// The services, in deployment and binding order.
pub type Services = Arc<Vec<Service>>;

/// A catalog that could not be read.
#[derive(Debug, thiserror::Error)]
#[error("the CDS Services could not be read")]
pub struct CatalogError(#[source] pub ArtefactError);

impl From<sqlx::Error> for CatalogError {
    fn from(error: sqlx::Error) -> Self {
        Self(ArtefactError::Store(error))
    }
}

/// Where the CDS Services come from.
pub trait Catalog: Send + Sync + 'static {
    /// Returns the services as they stand now.
    fn services(&self)
    -> Pin<Box<dyn Future<Output = Result<Services, CatalogError>> + Send + '_>>;
}

/// A catalog that serves a fixed list, for a deployment built in code.
#[derive(Debug, Clone)]
pub struct Fixed(pub Services);

impl Catalog for Fixed {
    fn services(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Services, CatalogError>> + Send + '_>> {
        let services = Arc::clone(&self.0);
        Box::pin(async move { Ok(services) })
    }
}

/// The deployment versions and the lifecycle moves a loaded catalog was
/// read at, with its services and its deployed modules.
type Held = Option<(Read, Services, Arc<Vec<Deployed>>)>;

/// What a loaded catalog depends on: each serving deployment's version and
/// each stored artefact's latest lifecycle move.
type Read = (Vec<(String, i32)>, Moves);

/// The latest lifecycle move of each stored artefact that has one, by its
/// content hash.
type Moves = BTreeMap<Vec<u8>, String>;

/// The catalog of the deployments the store holds.
pub struct StoreCatalog {
    store: Store,
    keyring: Arc<Keyring>,
    held: Mutex<Held>,
}

impl std::fmt::Debug for StoreCatalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreCatalog").finish_non_exhaustive()
    }
}

impl StoreCatalog {
    /// Returns the catalog over `store`, checking a `published` module's
    /// signature under the keys of `keyring`.
    #[must_use]
    pub fn new(store: Store, keyring: Keyring) -> Self {
        Self {
            store,
            keyring: Arc::new(keyring),
            held: Mutex::new(None),
        }
    }

    /// Returns every deployed decision module that loads, as the store holds
    /// them now.
    ///
    /// # Errors
    ///
    /// Returns [`CatalogError`] when the store cannot be read.
    pub async fn deployed(&self) -> Result<Arc<Vec<Deployed>>, CatalogError> {
        Ok(self.read().await?.1)
    }

    async fn read(&self) -> Result<(Services, Arc<Vec<Deployed>>), CatalogError> {
        let mut conn = self.store.pool().acquire().await?;
        let serving = hook::serving(&mut conn).await?;
        // NOTE: CDS 3.0.0 draft master03, "Lifecycle": a move changes what is evaluated, so the loaded set is read again after one.
        let moves = lifecycle::moves(&mut conn).await.map_err(CatalogError)?;
        let versions: Read = (
            serving
                .iter()
                .map(|deployment| (deployment.deployment_id.clone(), deployment.version))
                .collect(),
            moves,
        );
        if let Some((held, services, deployed)) = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && *held == versions
        {
            return Ok((Arc::clone(services), Arc::clone(deployed)));
        }
        let modules = forms(&mut conn, &versions.1).await?;
        let definitions = Definitions::read(&hook::definitions(&mut conn).await?);
        drop(conn);
        let mut services = Vec::new();
        let mut deployed = Vec::new();
        for deployment in &serving {
            match load(deployment, &modules, &definitions, &self.keyring) {
                Ok(loaded) => {
                    services.extend(bindings(&loaded));
                    deployed.push(loaded);
                }
                Err(why) => tracing::error!(
                    deployment = deployment.deployment_id.as_str(),
                    module = deployment.declared_id.as_str(),
                    reason = %why,
                    "a deployed decision module does not load; it serves no hook"
                ),
            }
        }
        let services: Services = Arc::new(services);
        let deployed = Arc::new(deployed);
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((versions, Arc::clone(&services), Arc::clone(&deployed)));
        Ok((services, deployed))
    }
}

impl Catalog for StoreCatalog {
    fn services(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Services, CatalogError>> + Send + '_>> {
        Box::pin(async move { Ok(self.read().await?.0) })
    }
}

/// The stored Task Planning definitions, read as their upload stored them.
struct Definitions(BTreeMap<String, ProcDefinition>);

impl Definitions {
    fn read(stored: &[Vec<u8>]) -> Self {
        // NOTE: a stored definition was held to every definition rule at upload; one that no longer reads names no plan.
        Self(
            stored
                .iter()
                .filter_map(|bytes| serde_json::from_slice::<ProcDefinition>(bytes).ok())
                .map(|definition| {
                    let id = match &definition {
                        ProcDefinition::WorkPlan(plan) => plan.definition_id.value.clone(),
                        ProcDefinition::TaskDefinition(task) => task.definition_id.value.clone(),
                    };
                    (id, definition)
                })
                .collect(),
        )
    }
}

impl DefinitionSource for Definitions {
    fn definition(&self, id: &str) -> Option<&ProcDefinition> {
        self.0.get(id)
    }
}

/// Each stored decision module's JSON form with its `authentication`, and
/// the lifecycle state it is in, by its complete identifier.
type Forms = BTreeMap<String, (Result<Vec<u8>, NoArtefactObject>, Option<LifecycleState>)>;

/// Reads every stored decision module's form, each in the lifecycle state
/// its latest move in `moves` set or its description declares.
async fn forms(conn: &mut sqlx::PgConnection, moves: &Moves) -> Result<Forms, sqlx::Error> {
    Ok(hook::modules(conn)
        .await?
        .into_iter()
        .map(|module| {
            let form = signed_form(&module.canonical, module.authentication.as_deref());
            // NOTE: no specification governs this: our own design; a form whose state does not read is refused at its load, so it is in no state.
            let state =
                lifecycle::effective(moves.get(&module.content_hash).cloned(), &module.canonical)
                    .ok()
                    .as_deref()
                    .and_then(LifecycleState::named);
            (module.declared_id, (form, state))
        })
        .collect())
}

/// The module names a decision module imports, read before it loads.
#[derive(Deserialize)]
struct Imports {
    #[serde(default)]
    imports: Vec<Import>,
}

#[derive(Deserialize)]
struct Import {
    module: ImportedId,
}

#[derive(Deserialize)]
struct ImportedId {
    value: String,
}

/// Loads `deployment`'s module into a set of its own, the modules it
/// imports first.
fn load(
    deployment: &Serving,
    modules: &Forms,
    definitions: &Definitions,
    keyring: &Keyring,
) -> Result<Deployed, Unloadable> {
    let unread = |why: String| Unloadable::Unread(why);
    let profile: Deployment =
        serde_json::from_str(&deployment.settings).map_err(|error| unread(error.to_string()))?;
    let artefacts = Artefacts::new(deployment.templates.iter().cloned())
        .map_err(|error| unread(error.to_string()))?;
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions,
    };
    let mut set = ModuleSet::default();
    let module = load_with_imports(&mut set, &deployment.declared_id, modules, &context, 0)?;
    if module.content_hash().as_slice() != deployment.artefact_hash.as_slice() {
        return Err(unread(
            "the stored module under its identifier is another upload".to_owned(),
        ));
    }
    let parameters = deployed_literals(&module, &profile.parameters)
        .map_err(|name| unread(format!("the deployed value of `{name}` does not read")))?;
    let template_hashes = deployment
        .template_hashes
        .iter()
        .map(|hash| <[u8; 32]>::try_from(hash.as_slice()))
        .collect::<Result<_, _>>()
        .map_err(|_short| {
            unread("an approval names a template hash of another length".to_owned())
        })?;
    Ok(Deployed {
        deployment_id: deployment.deployment_id.clone(),
        module,
        deployment: profile,
        parameters,
        template_hashes,
    })
}

/// Why a deployment of a decision module was refused, or serves nothing.
#[derive(Debug, thiserror::Error)]
pub enum Unloadable {
    /// The deployment fails one or more load checks (CDS 3.0.0 draft
    /// master13; the governance profile, "Deployments").
    #[error(transparent)]
    Refused(LoadError),
    /// The module, an import or a template does not load.
    #[error("{0}")]
    Unread(String),
    /// The store could not be read.
    #[error("the store could not be read")]
    Store(#[source] ArtefactError),
}

/// Loads the stored module `id` with its imports against `templates`, the
/// OPTs its approval names, and checks `deployment` of it, `new` for a
/// first version, with the module in the lifecycle state `state`.
///
/// # Errors
///
/// Returns [`Unloadable`] when the store cannot be read, the module does not
/// load or the deployment fails a load check.
pub async fn deployable(
    conn: &mut sqlx::PgConnection,
    id: &str,
    templates: Vec<Vec<u8>>,
    keyring: &Keyring,
    state: LifecycleState,
    (deployment, new): (&Deployment, bool),
) -> Result<Arc<LoadedModule>, Unloadable> {
    let moves = lifecycle::moves(conn).await.map_err(Unloadable::Store)?;
    let modules = forms(conn, &moves)
        .await
        .map_err(|error| Unloadable::Store(error.into()))?;
    let definitions = Definitions::read(
        &hook::definitions(conn)
            .await
            .map_err(|error| Unloadable::Store(error.into()))?,
    );
    let artefacts =
        Artefacts::new(templates).map_err(|error| Unloadable::Unread(error.to_string()))?;
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &definitions,
    };
    let mut set = ModuleSet::default();
    let module = load_with_imports(&mut set, id, &modules, &context, 0)?;
    set.check_deployment(&module, state, (deployment, new), &context)
        .map_err(Unloadable::Refused)?;
    Ok(module)
}

/// A service per hook `deployed` binds.
fn bindings(deployed: &Deployed) -> Vec<Service> {
    deployed
        .deployment
        .triggers
        .iter()
        .filter_map(Binding::of)
        .map(|binding| Service {
            binding,
            deployment_id: deployed.deployment_id.clone(),
            module: Arc::clone(&deployed.module),
            parameters: deployed.parameters.clone(),
            data_category: deployed.deployment.category(),
            language: deployed.deployment.language.clone(),
        })
        .collect()
}

/// The deepest import chain a module may have; a deeper one is a cycle the
/// load check refuses.
const IMPORT_DEPTH: usize = 32;

fn load_with_imports(
    set: &mut ModuleSet,
    id: &str,
    modules: &Forms,
    context: &LoadContext<'_>,
    depth: usize,
) -> Result<Arc<LoadedModule>, Unloadable> {
    let unread = |why: String| Unloadable::Unread(why);
    if let Some(loaded) = set.get(id) {
        return Ok(Arc::clone(loaded));
    }
    if depth > IMPORT_DEPTH {
        return Err(unread(format!(
            "the imports of `{id}` go deeper than {IMPORT_DEPTH}"
        )));
    }
    let (form, state) = modules
        .get(id)
        .ok_or_else(|| unread(format!("no stored module is `{id}`")))?;
    let bytes = form.as_ref().map_err(|error| unread(error.to_string()))?;
    let state =
        state.ok_or_else(|| unread(format!("the lifecycle state of `{id}` does not read")))?;
    let text = std::str::from_utf8(bytes).map_err(|error| unread(error.to_string()))?;
    let imports: Imports = serde_json::from_str(text).map_err(|error| unread(error.to_string()))?;
    for import in imports.imports {
        load_with_imports(set, &import.module.value, modules, context, depth + 1)?;
    }
    set.load_moved(text, context, state)
        .map_err(|failure| match failure {
            MovedFailure::Load(LoadFailure::Refused(error)) => Unloadable::Refused(error),
            other => unread(other.to_string()),
        })
}
