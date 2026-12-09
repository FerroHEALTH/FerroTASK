// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The fixture terminology adapter: the engine's terminology port answered
//! from tables a test states, so an evaluation test needs no server.
//!
//! The tables are test data only; production answers go through the
//! deployment's terminology server (`docs/architecture.md` section 5.4).
//! Every call is logged, so a test can assert that a case made none, and an
//! operation can be set to fail.

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, ready};
use std::sync::{Mutex, PoisonError};

use ferrotask_engine::terminology::{Subsumption, TerminologyPort};

/// One call the fixture answered, with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// `CodeSystem/$subsumes` of `code_a` and `code_b` in `system`.
    Subsumes {
        /// The system.
        system: String,
        /// Code A, the bound code.
        code_a: String,
        /// Code B, the tested value.
        code_b: String,
    },
    /// `ValueSet/$validate-code` of `code` against `value_set`.
    ValidateCode {
        /// The value set.
        value_set: String,
        /// The code.
        code: String,
    },
    /// `ValueSet/$expand` with `count` 0 of `value_set`.
    Expand {
        /// The value set.
        value_set: String,
    },
    /// `ConceptMap/$translate` of `code` into `target_system`.
    Translate {
        /// The code.
        code: String,
        /// The target system.
        target_system: String,
    },
}

/// The failure a fixture call reports, standing in for a server's refusal.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FixtureError {
    /// The operation was set to fail.
    #[error("the fixture terminology server refused the call")]
    Refused,
    /// `$validate-code` named a value set the fixture does not know.
    #[error("the fixture terminology server knows no value set {0:?}")]
    UnknownValueSet(String),
}

/// An operation a test can make fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failing {
    /// `CodeSystem/$subsumes`.
    Subsumes,
    /// `ValueSet/$validate-code`.
    ValidateCode,
    /// `ValueSet/$expand`.
    Expand,
    /// `ConceptMap/$translate`.
    Translate,
}

/// The engine's terminology port over tables a test states.
#[derive(Debug, Default)]
pub struct FixtureTerminology {
    below: BTreeSet<(String, String, String)>,
    members: BTreeMap<String, BTreeSet<(String, String)>>,
    translations: BTreeMap<(String, String, String), Vec<String>>,
    failing: BTreeSet<Failing>,
    calls: Mutex<Vec<Call>>,
}

impl FixtureTerminology {
    /// Creates a fixture that knows nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// States that `descendant` is below `ancestor` in `system`.
    #[must_use]
    pub fn with_subsumption(mut self, system: &str, ancestor: &str, descendant: &str) -> Self {
        self.below.insert((
            system.to_owned(),
            ancestor.to_owned(),
            descendant.to_owned(),
        ));
        self
    }

    /// States a value set the server knows, with its members as (system,
    /// code) pairs.
    #[must_use]
    pub fn with_value_set(mut self, url: &str, members: &[(&str, &str)]) -> Self {
        self.members.insert(
            url.to_owned(),
            members
                .iter()
                .map(|(system, code)| ((*system).to_owned(), (*code).to_owned()))
                .collect(),
        );
        self
    }

    /// States that `code` of `system` translates to `to` in `target_system`.
    #[must_use]
    pub fn with_translation(
        mut self,
        system: &str,
        code: &str,
        target_system: &str,
        to: &[&str],
    ) -> Self {
        self.translations.insert(
            (system.to_owned(), code.to_owned(), target_system.to_owned()),
            to.iter().map(|code| (*code).to_owned()).collect(),
        );
        self
    }

    /// Makes every call of `operation` fail.
    #[must_use]
    pub fn failing(mut self, operation: Failing) -> Self {
        self.failing.insert(operation);
        self
    }

    /// Returns every call answered so far, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<Call> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn log(&self, call: Call) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn refuse(&self, operation: Failing) -> Result<(), FixtureError> {
        if self.failing.contains(&operation) {
            Err(FixtureError::Refused)
        } else {
            Ok(())
        }
    }
}

impl TerminologyPort for FixtureTerminology {
    type Error = FixtureError;

    fn subsumes(
        &self,
        system: &str,
        code_a: &str,
        code_b: &str,
    ) -> impl Future<Output = Result<Subsumption, Self::Error>> + Send {
        self.log(Call::Subsumes {
            system: system.to_owned(),
            code_a: code_a.to_owned(),
            code_b: code_b.to_owned(),
        });
        let below = |a: &str, b: &str| {
            self.below
                .contains(&(system.to_owned(), a.to_owned(), b.to_owned()))
        };
        ready(self.refuse(Failing::Subsumes).map(|()| {
            if code_a == code_b {
                Subsumption::Equivalent
            } else if below(code_a, code_b) {
                Subsumption::Subsumes
            } else if below(code_b, code_a) {
                Subsumption::SubsumedBy
            } else {
                Subsumption::NotSubsumed
            }
        }))
    }

    fn validate_code(
        &self,
        value_set: &str,
        system: &str,
        code: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        self.log(Call::ValidateCode {
            value_set: value_set.to_owned(),
            code: code.to_owned(),
        });
        let answer = self.refuse(Failing::ValidateCode).and_then(|()| {
            self.members
                .get(value_set)
                .map(|members| members.contains(&(system.to_owned(), code.to_owned())))
                .ok_or_else(|| FixtureError::UnknownValueSet(value_set.to_owned()))
        });
        ready(answer)
    }

    fn value_set_known(
        &self,
        value_set: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        self.log(Call::Expand {
            value_set: value_set.to_owned(),
        });
        ready(
            self.refuse(Failing::Expand)
                .map(|()| self.members.contains_key(value_set)),
        )
    }

    fn translate(
        &self,
        system: &str,
        code: &str,
        target_system: &str,
    ) -> impl Future<Output = Result<Vec<String>, Self::Error>> + Send {
        self.log(Call::Translate {
            code: code.to_owned(),
            target_system: target_system.to_owned(),
        });
        let key = (system.to_owned(), code.to_owned(), target_system.to_owned());
        ready(
            self.refuse(Failing::Translate)
                .map(|()| self.translations.get(&key).cloned().unwrap_or_default()),
        )
    }
}
