// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use openehr_its::rest::client::{Credentials, RetryPolicy};
use url::Url;

/// An invented EHR id, never a real one.
pub(crate) const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// An invented composition version uid in that EHR.
pub(crate) const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";

/// The bearer token the static test identity sends.
pub(crate) const TOKEN: &str = "test-token-cdr";

/// A base URL a test can change between calls.
#[derive(Debug, Clone, Default)]
pub(crate) struct Moving(Arc<Mutex<Option<Url>>>);

impl Moving {
    /// Points the location at `url`, or at nothing.
    pub(crate) fn set(&self, url: Option<&str>) {
        *self.0.lock().unwrap() = url.map(|url| Url::parse(url).unwrap());
    }

    /// Returns the location closure the adapter reads per call.
    pub(crate) fn location(&self) -> impl Fn() -> Option<Url> + Send + Sync + 'static {
        let shared = Arc::clone(&self.0);
        move || shared.lock().unwrap().clone()
    }
}

/// The configuration of the suite: no retry, so a refusal answers once, and
/// a short timeout.
pub(crate) fn config() -> Config {
    Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        })
}

/// Returns the adapter for the server at `base`, acting under the static
/// test bearer token.
pub(crate) fn adapter(base: &str) -> ItsRestCdr {
    let moving = Moving::default();
    moving.set(Some(&format!("{base}/openehr/v1")));
    ItsRestCdr::new(&config(), moving.location(), Credentials::bearer(TOKEN)).unwrap()
}
