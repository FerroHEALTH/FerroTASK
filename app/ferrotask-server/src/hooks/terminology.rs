// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology server a hook's evaluation asks: the `terminology`
//! runtime setting's server, its client built once per URL
//! (`docs/architecture.md` sections 5.4 and 25.11), and the port that
//! remembers whether a failed question was an outage, so the call answers
//! `503` with `Retry-After` for one and `500` for any other failure
//! (section 11.2).

use std::sync::{Arc, Mutex, PoisonError};

use ferrobridge_term::client::Client;
use ferrobridge_term::config::{Config, WireVersion};
use ferrotask_cds::evaluate::terminology::{Answer, Question, TerminologyServer};

use crate::settings::snapshot::Snapshot;
use crate::terminology::{AskError, ServerTerminology, TerminologyError};

/// The client of the server the settings name, held while the URL stays.
#[derive(Debug, Default)]
pub(crate) struct Terminologies {
    held: Mutex<Option<(String, Arc<ServerTerminology>)>>,
}

impl Terminologies {
    /// Returns the client of the server `snapshot` names, `None` while it
    /// names none or its client cannot be built, which is logged.
    pub(crate) fn current(&self, snapshot: &Snapshot) -> Option<Arc<ServerTerminology>> {
        let url = snapshot.groups().terminology.server.as_ref()?.url.clone();
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, client)) = held.as_ref()
            && *at == url
        {
            return Some(Arc::clone(client));
        }
        // NOTE: docs/architecture.md section 25.11: the settings validation admits only an https URL, so a stored one parses.
        let base = url::Url::parse(&url).ok()?;
        match Client::new(Config::new(base, WireVersion::R4)) {
            Ok(client) => {
                let client = Arc::new(ServerTerminology::new(client));
                *held = Some((url, Arc::clone(&client)));
                Some(client)
            }
            Err(error) => {
                tracing::error!(error = %error, "the terminology client does not build");
                None
            }
        }
    }
}

/// A question a hook's evaluation could not have answered.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WatchedError {
    /// No terminology server is set.
    #[error("no terminology server is set")]
    Unset,
    /// The server failed the question.
    #[error(transparent)]
    Asked(#[from] AskError),
}

/// The terminology port of one evaluation, remembering whether a failed
/// question was an outage.
pub(crate) struct Watched<'a> {
    server: Option<&'a Arc<ServerTerminology>>,
    failed: Mutex<Option<bool>>,
}

impl<'a> Watched<'a> {
    /// Returns the port over `server`.
    pub(crate) fn new(server: Option<&'a Arc<ServerTerminology>>) -> Self {
        Self {
            server,
            failed: Mutex::new(None),
        }
    }

    /// Returns whether a question failed, and whether that failure was an
    /// outage: no server set, a server unreachable, timed out or failing on
    /// its side.
    pub(crate) fn failed(&self) -> Option<bool> {
        *self.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, outage: bool) {
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        *failed = Some(failed.unwrap_or(false) || outage);
    }
}

impl TerminologyServer for Watched<'_> {
    type Error = WatchedError;

    async fn ask(&self, question: &Question) -> Result<Answer, WatchedError> {
        let Some(server) = self.server else {
            self.fail(true);
            return Err(WatchedError::Unset);
        };
        let answered = server.ask(question).await;
        if let Err(error) = &answered {
            self.fail(matches!(&error.source, TerminologyError::Call(call) if call.is_retryable()));
        }
        Ok(answered?)
    }
}
