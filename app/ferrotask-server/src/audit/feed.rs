// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The client the ITI-20 ATX: FHIR Feed sends through: FerroTASK's
//! `ferrohealth-smart` outbound client for `[audit.endpoint]`.
//!
//! `ihe-atna` owns the Send Audit Resource Request and reads the answer's
//! status and body (ITI TF-2 §3.20.4.2); this client owns the TLS, the
//! timeouts, the credential and its renewal, and the tries of one round. No
//! specification governs the seam: our own design, as FerroSMART's.

use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::client::outbound::{OutboundClient, SendError};
use http::Method;
use http::header::CONTENT_TYPE;
use ihe_atna::atna::feed::{
    FeedAnswer, FeedClient, FeedConfigError, FeedRepository, FeedSendError,
};
use url::Url;

/// Returns the audit record repository at `client`'s URL, sent to through
/// `client`, over `https` alone unless `cleartext` accepts `http`.
///
/// A failed round waits the longest backoff of the endpoint's own `retry`
/// table before the forwarder sends again.
///
/// # Errors
///
/// The [`FeedConfigError`] of a URL the FHIR Feed refuses, such as an `http`
/// URL without `cleartext`, or of a zero `max_backoff`.
pub(super) fn repository(
    client: OutboundClient,
    cleartext: bool,
) -> Result<FeedRepository, FeedConfigError> {
    let base = client.url().clone();
    let between_rounds = Duration::from(client.retry().max_backoff);
    let sender = Arc::new(Feed(client));
    if cleartext {
        FeedRepository::cleartext(&base, sender, between_rounds)
    } else {
        FeedRepository::new(&base, sender, between_rounds)
    }
}

/// The `[audit.endpoint]` client, as the FHIR Feed's client.
#[derive(Debug)]
struct Feed(OutboundClient);

#[async_trait::async_trait]
impl FeedClient for Feed {
    fn authorizes(&self) -> bool {
        self.0.authorization().is_some()
    }

    async fn post(
        &self,
        url: &Url,
        content_type: &'static str,
        body: &[u8],
    ) -> Result<FeedAnswer, FeedSendError> {
        let answer = self
            .0
            .send(&Method::POST, url, |request| {
                request
                    .header(CONTENT_TYPE, content_type)
                    .body(body.to_vec())
            })
            .await
            .map_err(|error| match error {
                // NOTE: ihe-atna's FeedClient, an error carries no URL, so the repository's
                // userinfo and query never reach a log.
                SendError::Transport(error) => {
                    FeedSendError::Transport(Box::new(error.without_url()))
                }
                other => FeedSendError::Credentials(Box::new(other)),
            })?;
        let status = answer.status();
        let headers = answer.headers().clone();
        let body = answer
            .bytes()
            .await
            .map_err(|error| FeedSendError::Transport(Box::new(error.without_url())))?;
        Ok(FeedAnswer::new(status, &headers, body.to_vec()))
    }
}
