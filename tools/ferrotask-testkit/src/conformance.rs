// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pass lists a corpus runner measures against (`docs/architecture.md`
//! section 14).
//!
//! A runner builds one [`Case`] per case of its corpus and hands them to
//! [`record`], which writes the measured list to
//! `target/conformance/<corpus>/pass-list.txt` (or under the directory
//! [`OUT_VARIABLE`] names), rewrites the committed
//! `conformance/<corpus>/pass-list.txt` when [`UPDATE_VARIABLE`] is `1`, and
//! compares the two. The runner's test asserts that no listed pass
//! regressed; `scripts/checks/conformance.sh --corpora` fails on any other
//! difference between the measured and the committed list, a new pass
//! included, and asks for `--update`.
//!
//! A list holds one line per case in path order: the case path when it
//! passes, `fail <path>: <reason>` when it fails, and a last line
//! `total <n>`, under a `#` header line pair with its SPDX identifiers. No specification governs the format: our own design, after
//! FerroBRIDGE's instrument.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// The workspace root, relative to this crate's manifest.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The environment variable that names the directory the measured lists go
/// to, `target/conformance` at the workspace root when unset.
pub const OUT_VARIABLE: &str = "FERROTASK_CONFORMANCE_OUT";

/// The environment variable that, set to `1`, rewrites the committed lists.
pub const UPDATE_VARIABLE: &str = "FERROTASK_CONFORMANCE_UPDATE";

/// One corpus a runner measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Corpus {
    /// The GDL2 corpora: the `*.test.yml` files of gdl-guideline-models and
    /// the bjornna/gdl2 language cases, one case per file.
    Gdl2,
}

impl Corpus {
    /// The corpus's directory under `conformance/`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Gdl2 => "gdl2-corpus",
        }
    }

    /// The committed pass list.
    #[must_use]
    pub fn pass_list(self) -> PathBuf {
        Path::new(ROOT)
            .join("conformance")
            .join(self.id())
            .join("pass-list.txt")
    }

    /// The measured pass list.
    #[must_use]
    pub fn measured(self) -> PathBuf {
        std::env::var_os(OUT_VARIABLE)
            .map_or_else(
                || Path::new(ROOT).join("target").join("conformance"),
                PathBuf::from,
            )
            .join(self.id())
            .join("pass-list.txt")
    }
}

impl fmt::Display for Corpus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// One case's verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    path: String,
    failure: Option<String>,
}

impl Case {
    /// A case that passes.
    #[must_use]
    pub fn pass(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            failure: None,
        }
    }

    /// A case that fails for `reason`, which names the issue that records
    /// it.
    #[must_use]
    pub fn fail(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            failure: Some(reason.into()),
        }
    }

    /// The case path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Why the case fails, or `None` when it passes.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }
}

/// What a measured run changed against the committed list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The listed passes that no longer pass, each with its reason.
    pub regressed: Vec<(String, String)>,
    /// The passes the list does not hold.
    pub newly_passing: Vec<String>,
}

/// Why a run could not be recorded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConformanceError {
    /// Two cases share a path.
    #[error("the {corpus} corpus reports the case {path:?} twice")]
    DuplicateCase {
        /// The corpus.
        corpus: Corpus,
        /// The path.
        path: String,
    },
    /// A case path or reason would break the list's line format.
    #[error("the {corpus} corpus reports the case {path:?} in a form a list line cannot hold")]
    Malformed {
        /// The corpus.
        corpus: Corpus,
        /// The path.
        path: String,
    },
    /// A list could not be read or written.
    #[error("cannot access {}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The failure.
        #[source]
        source: std::io::Error,
    },
}

/// Writes the measured list of `cases`, rewrites the committed list under
/// [`UPDATE_VARIABLE`], and compares the measured passes with the committed
/// list.
///
/// # Errors
///
/// Returns [`ConformanceError`] for two cases with one path, a path or
/// reason a line cannot hold, and a list that does not read or write.
pub fn record(corpus: Corpus, cases: &[Case]) -> Result<Outcome, ConformanceError> {
    let mut verdicts: BTreeMap<&str, &Case> = BTreeMap::new();
    for case in cases {
        let malformed = case.path.is_empty()
            || case.path.starts_with("fail ")
            || case.path.starts_with("total ")
            || case.path.starts_with('#')
            || case.path.contains(['\n', '\r'])
            || case
                .failure
                .as_deref()
                .is_some_and(|r| r.contains(['\n', '\r']));
        if malformed {
            return Err(ConformanceError::Malformed {
                corpus,
                path: case.path.clone(),
            });
        }
        if verdicts.insert(case.path.as_str(), case).is_some() {
            return Err(ConformanceError::DuplicateCase {
                corpus,
                path: case.path.clone(),
            });
        }
    }
    let text = render(&verdicts);
    write(&corpus.measured(), &text)?;
    let list = corpus.pass_list();
    if std::env::var(UPDATE_VARIABLE).is_ok_and(|value| value == "1") {
        write(&list, &text)?;
    }
    let committed = match std::fs::read_to_string(&list) {
        Ok(committed) => committed,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => return Err(ConformanceError::Io { path: list, source }),
    };
    let listed: Vec<&str> = committed
        .lines()
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with("fail ")
                && !line.starts_with("total ")
        })
        .collect();
    let regressed = listed
        .iter()
        .filter_map(|path| match verdicts.get(path) {
            Some(case) => case
                .failure()
                .map(|reason| ((*path).to_owned(), reason.to_owned())),
            None => Some((
                (*path).to_owned(),
                String::from("the corpus no longer holds it"),
            )),
        })
        .collect();
    let newly_passing = verdicts
        .iter()
        .filter(|(path, case)| case.failure.is_none() && !listed.contains(path))
        .map(|(path, _)| (*path).to_owned())
        .collect();
    Ok(Outcome {
        regressed,
        newly_passing,
    })
}

/// The header every list opens with, which no case line can start with.
const HEADER: &str =
    "# SPDX-FileCopyrightText: Cadasto B.V.\n# SPDX-License-Identifier: BUSL-1.1\n";

fn render(verdicts: &BTreeMap<&str, &Case>) -> String {
    let mut text = String::from(HEADER);
    for (path, case) in verdicts {
        match &case.failure {
            None => text.push_str(path),
            Some(reason) => {
                text.push_str("fail ");
                text.push_str(path);
                text.push_str(": ");
                text.push_str(reason);
            }
        }
        text.push('\n');
    }
    text.push_str("total ");
    text.push_str(&verdicts.len().to_string());
    text.push('\n');
    text
}

fn write(path: &Path, text: &str) -> Result<(), ConformanceError> {
    let io = |source| ConformanceError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(path, text).map_err(io)
}
