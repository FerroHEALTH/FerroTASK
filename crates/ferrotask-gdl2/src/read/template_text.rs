// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The source text of each output template's `object`, which the patched
//! GDL2 table defines as the template's JSON object text exactly as written
//! (FerroTASK #335). The strict walk checks every member; this pass only
//! borrows the raw text of the one member kept verbatim.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Deserialize)]
struct Document<'a> {
    #[serde(borrow, default)]
    definition: Option<Definition<'a>>,
}

#[derive(Deserialize)]
struct Definition<'a> {
    #[serde(borrow, default)]
    templates: Option<BTreeMap<String, Template<'a>>>,
}

#[derive(Deserialize)]
struct Template<'a> {
    #[serde(borrow, default)]
    object: Option<&'a RawValue>,
}

/// The raw `object` text of each template, keyed by the template's key.
pub(crate) fn objects(json: &str) -> Result<BTreeMap<String, String>, serde_json::Error> {
    let document: Document<'_> = serde_json::from_str(json)?;
    Ok(document
        .definition
        .and_then(|d| d.templates)
        .into_iter()
        .flatten()
        .filter_map(|(k, t)| t.object.map(|o| (k, o.get().to_owned())))
        .collect())
}
