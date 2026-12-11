// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The fixture system caller: the engine's `SystemCaller` port answered
//! from stated outputs, keeping every request it was asked.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::sync::{Mutex, PoisonError};

use ferrotask_engine::system_call::{SystemAnswer, SystemCaller, SystemRequest};
use serde_json::value::RawValue;

/// A call the fixture cannot answer, standing in for a system's refusal.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FixtureSystemError {
    /// No answer is stated for the operation.
    #[error("the fixture holds no answer for the operation")]
    UnknownOperation,
    /// The system was set to refuse every call, as an upstream `503`.
    #[error("the fixture system refused the call with 503")]
    Refused,
}

/// The engine's system caller over stated answers.
#[derive(Debug, Default)]
pub struct FixtureSystems {
    answers: BTreeMap<(String, String), BTreeMap<String, Box<RawValue>>>,
    failing: bool,
    requests: Mutex<Vec<SystemRequest>>,
}

impl FixtureSystems {
    /// Returns the fixture answering `operation` of `system` with
    /// `outputs`, each a name and its canonical JSON.
    ///
    /// # Panics
    ///
    /// Panics when an output is no JSON, a defect of the test that states
    /// it.
    #[must_use]
    pub fn with_answer(mut self, system: &str, operation: &str, outputs: &[(&str, &str)]) -> Self {
        let outputs = outputs
            .iter()
            .map(|(name, json)| {
                #[expect(clippy::expect_used, reason = "a test states its outputs as JSON")]
                let value = RawValue::from_string((*json).to_owned())
                    .expect("a stated output should be JSON");
                ((*name).to_owned(), value)
            })
            .collect();
        self.answers
            .insert((system.to_owned(), operation.to_owned()), outputs);
        self
    }

    /// Returns the fixture refusing every call.
    #[must_use]
    pub fn failing(mut self) -> Self {
        self.failing = true;
        self
    }

    /// Returns every request so far, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<SystemRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl SystemCaller for FixtureSystems {
    type Error = FixtureSystemError;

    fn call(
        &self,
        request: &SystemRequest,
    ) -> impl Future<Output = Result<SystemAnswer, FixtureSystemError>> + Send {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.clone());
        let answer = if self.failing {
            Err(FixtureSystemError::Refused)
        } else {
            self.answers
                .get(&(request.system.clone(), request.operation.clone()))
                .map(|outputs| SystemAnswer {
                    outputs: outputs.clone(),
                })
                .ok_or(FixtureSystemError::UnknownOperation)
        };
        ready(answer)
    }
}
