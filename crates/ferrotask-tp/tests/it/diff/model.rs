// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The generated `openehr-proc` model, read from the crate's sources: every
//! type of the definition and history modules by the class name its
//! `#[doc(alias)]` carries.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

/// The generated modules the diff test compares.
const MODULES: &[&str] = &["definition", "history"];

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
}

#[derive(Deserialize)]
struct MetadataPackage {
    name: String,
    manifest_path: PathBuf,
}

/// The generated types by class name: a struct's fields (name and whether
/// it is an `Option`), and the names that are enums.
#[derive(Debug, Default)]
pub(super) struct Model {
    pub(super) structs: BTreeMap<String, BTreeMap<String, bool>>,
    pub(super) enums: BTreeSet<String>,
}

impl Model {
    /// Reads the sources of the `openehr-proc` package this workspace locks.
    pub(super) fn load() -> Self {
        let output = Command::new(env!("CARGO"))
            .args(["metadata", "--format-version", "1", "--offline", "--locked"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("cargo metadata runs");
        assert!(
            output.status.success(),
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata: Metadata =
            serde_json::from_slice(&output.stdout).expect("cargo metadata is JSON");
        let manifest = metadata
            .packages
            .iter()
            .find(|p| p.name == "openehr-proc")
            .map(|p| p.manifest_path.clone())
            .expect("the workspace locks openehr-proc");
        let src = manifest
            .parent()
            .expect("a package directory")
            .join("src/v1_7/task_planning");
        let mut model = Self::default();
        for module in MODULES {
            for entry in std::fs::read_dir(src.join(module)).expect("a generated module lists") {
                let path = entry.expect("an entry").path();
                if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("mod.rs") {
                    model.read(&path);
                }
            }
        }
        model
    }

    fn read(&mut self, path: &Path) {
        let file = syn::parse_file(&std::fs::read_to_string(path).expect("a generated file reads"))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for item in file.items {
            match item {
                syn::Item::Struct(s) => {
                    if let Some(class) = alias(&s.attrs) {
                        let fields = s
                            .fields
                            .iter()
                            .map(|f| {
                                let name = f.ident.as_ref().expect("a named field").to_string();
                                (name.trim_start_matches("r#").to_owned(), is_option(&f.ty))
                            })
                            .collect();
                        assert!(
                            self.structs.insert(class.clone(), fields).is_none(),
                            "{class}: two structs"
                        );
                    }
                }
                syn::Item::Enum(e) => {
                    if let Some(class) = alias(&e.attrs) {
                        assert!(self.enums.insert(class.clone()), "{class}: two enums");
                    }
                }
                _ => {}
            }
        }
    }
}

/// The class name of a `#[doc(alias = "...")]` attribute.
fn alias(attrs: &[syn::Attribute]) -> Option<String> {
    let mut out = None;
    for attr in attrs.iter().filter(|a| a.path().is_ident("doc")) {
        if let syn::Meta::List(_) = attr.meta {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("alias") {
                    let value: syn::LitStr = meta.value()?.parse()?;
                    out = Some(value.value());
                }
                Ok(())
            })
            .expect("a doc attribute parses");
        }
    }
    out
}

/// Whether `ty` is an `Option<..>`.
fn is_option(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Option"))
}
