// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask-draft-bmm`: generates the `P_BMM` 2.4 schemas of FerroTASK's two
//! openEHR specification drafts from the class tables of their text, so a
//! schema can never say what its text does not.
//!
//! `ferrotask-draft-bmm [--root DIR]` writes
//! `docs/drafts/proc/openehr_proc_2.0.0-draft.bmm.json` from
//! `docs/drafts/proc/openehr_proc.adoc` and
//! `docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json` from the chapters
//! `docs/drafts/cds/master*.adoc`. With `--check` it writes nothing and
//! exits 1 when a committed schema differs from what its text gives, which
//! is the drift check `scripts/checks/draft-bmm.sh` runs. No specification
//! governs how a schema is derived from its text: FerroTASK's own design
//! (#489).
#![expect(clippy::print_stderr, reason = "a tool crate reports on stdio")]

mod bmm;
mod cds;
mod json;
mod proc;
mod table;
mod text;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// What can stop a run.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// A marker the reader relies on is missing from a text.
    #[error("{file}: no line holds {marker}")]
    Missing {
        /// The text.
        file: &'static str,
        /// The marker.
        marker: String,
    },
    /// A class table lies where no package is defined.
    #[error("{file}: the table of {class} lies outside every chapter that defines a package")]
    Outside {
        /// The text.
        file: &'static str,
        /// The class.
        class: String,
    },
    /// An enumeration table could not be read.
    #[error("{file}: the {enumeration} enumeration: {source}")]
    Enumeration {
        /// The text.
        file: String,
        /// The enumeration.
        enumeration: String,
        /// The cause.
        #[source]
        source: table::EnumerationError,
    },
    /// The command line is not understood.
    #[error("usage: ferrotask-draft-bmm [--check] [--root DIR]")]
    Usage,
}

/// The run mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Write,
    Check,
}

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|source| Error::Io {
        path: path.to_owned(),
        source,
    })
}

/// The CDS chapters under `root`, in file name order.
fn chapters(root: &Path) -> Result<Vec<cds::Chapter>, Error> {
    let dir = root.join(cds::DIR);
    let entries = std::fs::read_dir(&dir).map_err(|source| Error::Io {
        path: dir.clone(),
        source,
    })?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: dir.clone(),
            source,
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let adoc = Path::new(&name).extension().is_some_and(|e| e == "adoc");
        if name.starts_with("master") && adoc {
            names.push(name);
        }
    }
    names.sort();
    names
        .into_iter()
        .map(|name| {
            Ok(cds::Chapter {
                text: read(&dir.join(&name))?,
                name,
            })
        })
        .collect()
}

/// Generates both schemas and writes or checks them; returns the schemas
/// that differ from their committed form.
fn run(root: &Path, mode: Mode) -> Result<Vec<&'static str>, Error> {
    let generated = [
        (
            proc::SCHEMA,
            proc::generate(&read(&root.join(proc::TEXT))?)?,
        ),
        (cds::SCHEMA, cds::generate(&chapters(root)?)?),
    ];
    let mut differ = Vec::new();
    for (schema, text) in generated {
        let path = root.join(schema);
        let committed = match std::fs::read_to_string(&path) {
            Ok(committed) => Some(committed),
            // NOTE: FerroTASK #489; a schema not yet written differs from its text.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(source) => return Err(Error::Io { path, source }),
        };
        if committed.as_deref() == Some(text.as_str()) {
            continue;
        }
        differ.push(schema);
        if mode == Mode::Write {
            std::fs::write(&path, text).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
        }
    }
    Ok(differ)
}

fn parse(args: impl Iterator<Item = String>) -> Result<(Mode, PathBuf), Error> {
    let mut mode = Mode::Write;
    let mut root = PathBuf::from(".");
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => mode = Mode::Check,
            "--root" => root = PathBuf::from(args.next().ok_or(Error::Usage)?),
            _ => return Err(Error::Usage),
        }
    }
    Ok((mode, root))
}

fn main() -> ExitCode {
    let outcome =
        parse(std::env::args().skip(1)).and_then(|(mode, root)| Ok((mode, run(&root, mode)?)));
    match outcome {
        Ok((_, differ)) if differ.is_empty() => ExitCode::SUCCESS,
        Ok((Mode::Write, differ)) => {
            for schema in differ {
                eprintln!("ferrotask-draft-bmm: wrote {schema}");
            }
            ExitCode::SUCCESS
        }
        Ok((Mode::Check, differ)) => {
            for schema in differ {
                eprintln!(
                    "draft-bmm: {schema} differs from the class tables of its text; run `cargo run -p ferrotask-draft-bmm` and commit the result"
                );
            }
            ExitCode::FAILURE
        }
        Err(Error::Usage) => {
            eprintln!("{}", Error::Usage);
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("ferrotask-draft-bmm: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, run};
    use std::path::Path;

    #[test]
    fn the_committed_schemas_match_their_text() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let differ = run(&root, Mode::Check).expect("both drafts should read");
        assert!(
            differ.is_empty(),
            "regenerate with `cargo run -p ferrotask-draft-bmm`: {differ:?}"
        );
    }
}
