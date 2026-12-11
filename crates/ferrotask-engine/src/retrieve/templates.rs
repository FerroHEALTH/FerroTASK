// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operational templates a requirement's paths are checked against.
//!
//! ITS-REST 1.1.0 serves operational templates and no archetypes (CDS 3.0.0
//! draft, master03 `DEPENDENCY_MANIFEST.Published_digests`), so a deployment
//! holds the OPT 1.4 documents its artefacts pin, read with `openehr-its`.

use std::collections::{BTreeMap, BTreeSet};

use openehr_its::opt14::types::{CArchetypeRoot, CAttribute, CObject, OperationalTemplate};

/// The deployment's operational templates, by the `template_id` each states.
#[derive(Debug, Clone, Default)]
pub struct Templates(BTreeMap<String, OperationalTemplate>);

/// Two templates state the same `template_id`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("two operational templates state the template id {0}")]
pub struct DuplicateTemplate(pub String);

impl Templates {
    /// Keys each template by the `template_id` it states.
    ///
    /// # Errors
    ///
    /// Returns [`DuplicateTemplate`] for a template id two templates state.
    pub fn new(
        templates: impl IntoIterator<Item = OperationalTemplate>,
    ) -> Result<Self, DuplicateTemplate> {
        let mut by_id = BTreeMap::new();
        for template in templates {
            let id = template.template_id.value.clone();
            if by_id.insert(id.clone(), template).is_some() {
                return Err(DuplicateTemplate(id));
            }
        }
        Ok(Self(by_id))
    }

    /// Returns the template `id`, when the deployment holds it.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&OperationalTemplate> {
        self.0.get(id)
    }

    /// Returns every template, in template id order.
    pub fn iter(&self) -> impl Iterator<Item = &OperationalTemplate> {
        self.0.values()
    }
}

/// Returns every archetype root of `template` for `archetype_id`, in
/// document order.
#[must_use]
pub fn archetype_roots<'a>(
    template: &'a OperationalTemplate,
    archetype_id: &str,
) -> Vec<&'a CArchetypeRoot> {
    let mut found = Vec::new();
    let mut pending = vec![&template.definition];
    while let Some(root) = pending.pop() {
        if root.archetype_id.value == archetype_id {
            found.push(root);
        }
        let mut nested = Vec::new();
        collect_roots(&root.attributes, &mut nested);
        pending.extend(nested.into_iter().rev());
    }
    found
}

/// Returns the archetype id of every archetype root of `template`, its
/// definition's own included.
#[must_use]
pub fn archetype_ids(template: &OperationalTemplate) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut pending = vec![&template.definition];
    while let Some(root) = pending.pop() {
        found.insert(root.archetype_id.value.clone());
        collect_roots(&root.attributes, &mut pending);
    }
    found
}

/// Collects the archetype roots under `attributes`, without descending into
/// them.
fn collect_roots<'a>(attributes: &'a [CAttribute], out: &mut Vec<&'a CArchetypeRoot>) {
    for attribute in attributes {
        let children = match attribute {
            CAttribute::CMultipleAttribute(multiple) => &multiple.children,
            CAttribute::CSingleAttribute(single) => &single.children,
        };
        for child in children {
            match child {
                CObject::CArchetypeRoot(root) => out.push(root),
                CObject::CComplexObject(object) => collect_roots(&object.attributes, out),
                CObject::TComplexObject(object) => collect_roots(&object.attributes, out),
                _ => {}
            }
        }
    }
}
