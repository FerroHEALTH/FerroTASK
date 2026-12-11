// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operational templates a module's paths resolve in, as the CDR served
//! them.
//!
//! The caller fetches each template from the CDR's definition endpoint
//! (ITS-REST Release-1.1.0, Definition API) before a load, so the loader
//! does no I/O and digests the bytes the CDR served (CDS 3.0.0 draft,
//! master12, Digests and signatures). The paths themselves are resolved by
//! `ferrotask_engine::retrieve`.

use std::collections::BTreeMap;

use ferrotask_engine::retrieve::templates::{DuplicateTemplate, Templates};

/// The templates fetched for one load: the bytes each was served as, by the
/// template id it states, and the templates read.
#[derive(Debug, Clone, Default)]
pub struct Artefacts {
    served: BTreeMap<String, Vec<u8>>,
    templates: Templates,
}

/// Served bytes that do not read as a set of templates.
#[derive(Debug, thiserror::Error)]
pub enum ArtefactError {
    /// The bytes are no UTF-8 text.
    #[error("a served template is no UTF-8 text")]
    Text(#[source] std::str::Utf8Error),
    /// The text is no OPT 1.4 document.
    #[error("a served template is no OPT 1.4 document")]
    Template(#[source] openehr_its::xml::runtime::XmlError),
    /// Two templates state the same template id.
    #[error(transparent)]
    Duplicate(#[from] DuplicateTemplate),
}

impl Artefacts {
    /// Reads the templates the CDR served, each keyed by the template id it
    /// states.
    ///
    /// # Errors
    ///
    /// Returns [`ArtefactError`] for bytes that are no OPT 1.4 document, or
    /// for two documents that state one template id.
    pub fn new(served: impl IntoIterator<Item = Vec<u8>>) -> Result<Self, ArtefactError> {
        let mut by_id = BTreeMap::new();
        let mut read = Vec::new();
        for bytes in served {
            let text = std::str::from_utf8(&bytes).map_err(ArtefactError::Text)?;
            let template = openehr_its::opt14::from_xml(text).map_err(ArtefactError::Template)?;
            by_id.insert(template.template_id.value.clone(), bytes);
            read.push(template);
        }
        Ok(Self {
            served: by_id,
            templates: Templates::new(read)?,
        })
    }

    /// Returns the bytes the CDR served for `template_id`, which a template
    /// pin's digest covers.
    #[must_use]
    pub fn bytes(&self, template_id: &str) -> Option<&[u8]> {
        self.served.get(template_id).map(Vec::as_slice)
    }

    /// Returns the templates read.
    #[must_use]
    pub fn templates(&self) -> &Templates {
        &self.templates
    }
}
