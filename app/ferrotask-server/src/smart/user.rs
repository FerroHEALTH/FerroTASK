// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The identity of a CDS Hooks call's user on the CDR (`docs/architecture.md`
//! sections 11.2 and 11.3, steps 2 to 5).
//!
//! The verified CDS client's `iss` and the hook's `context.userId` map to a
//! CDR subject through the `user_mapping` table. FerroTASK then signs a user
//! assertion for that subject (`ferrohealth-smart`'s `AssertedUser`: header
//! `typ` `user-assertion+jwt`, `iss` FerroTASK's client id, `sub` the
//! subject, `aud` the token endpoint, a fresh `jti`, and the one extra claim
//! `cds_client`, the client's `iss`), with the client's own key, an ML-DSA-65
//! key, and exchanges it as the RFC 8693 `subject_token` with no
//! `actor_token`. The crate holds the issued token to naming the subject,
//! an `act` naming FerroTASK, no scope beyond the `cdr` setting's ceiling,
//! no refresh token and no `exp` past the assertion's, and keeps it in
//! memory per subject, `cds_client` and scope set. A user FerroTASK cannot
//! act for is refused, never read under the service identity. No
//! specification governs this: our own design over RFC 8693 §2.1.

use std::time::Duration;

use ferrohealth_smart::client::TokenError;
use ferrohealth_smart::client::onward::{AssertedUser, OnwardError};
use ferrotask_cdr::onward::{ActingFor, CdrOnward, OnwardRefusal};
use http::StatusCode;

use crate::user_mapping::UserMappings;

/// The claim of the user assertion that names the CDS client.
pub const CDS_CLIENT: &str = "cds_client";

/// Why a CDS Hooks call's user cannot be acted for. No variant carries a
/// user id, a subject or a token.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UserRefusal {
    /// The hook names no `context.userId` (`403`).
    #[error("the hook names no context.userId")]
    NoUser,
    /// No approved mapping names the client and the user (`403`).
    #[error("no user mapping names the client and the user")]
    Unmapped,
    /// The authorization server refused the exchange, or issued a token the
    /// onward check refuses, a clinician without a live grant among them
    /// (`403`).
    #[error("the authorization server refused to act for the user")]
    Refused(#[source] OnwardRefusal),
    /// The authorization server could not be reached or answered with a
    /// server error (`503` with `Retry-After`).
    #[error("the authorization server could not be reached")]
    Unavailable(#[source] OnwardRefusal),
    /// FerroTASK cannot exchange at all: no onward lane, no scope ceiling,
    /// or a credential that does not sign (`503`).
    #[error("FerroTASK is not configured to act for a user")]
    NotConfigured(#[source] Option<OnwardRefusal>),
    /// The replica cannot serve the settings that name the scope ceiling
    /// (`503` with `Retry-After`).
    #[error("the runtime settings cannot be served")]
    Settings(#[source] OnwardRefusal),
    /// The user mapping could not be read (`503` with `Retry-After`).
    #[error("the user mapping could not be read")]
    Store(#[source] crate::user_mapping::Refusal),
}

impl UserRefusal {
    /// Returns the status a CDS Service answers with (section 11.2).
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        match self {
            Self::NoUser | Self::Unmapped | Self::Refused(_) => StatusCode::FORBIDDEN,
            Self::Unavailable(_) | Self::NotConfigured(_) | Self::Settings(_) | Self::Store(_) => {
                StatusCode::SERVICE_UNAVAILABLE
            }
        }
    }

    /// Returns whether the answer carries `Retry-After`: an outage a retry
    /// may outlast.
    #[must_use]
    pub const fn retry(&self) -> bool {
        matches!(
            self,
            Self::Unavailable(_) | Self::Settings(_) | Self::Store(_)
        )
    }
}

/// The user of a CDS Hooks call as FerroTASK acts for them.
#[derive(Debug, Clone)]
pub struct Acted {
    /// The CDR subject the user mapping named.
    pub subject: String,
    /// The identity every CDR call for the user carries.
    pub identity: ActingFor,
}

/// The CDR identity of CDS Hooks users.
#[derive(Debug, Clone)]
pub struct CdsUsers {
    mappings: UserMappings,
    onward: Option<CdrOnward>,
}

impl CdsUsers {
    /// Returns the identity over `mappings` and the onward lane `onward`.
    #[must_use]
    pub const fn new(mappings: UserMappings, onward: Option<CdrOnward>) -> Self {
        Self { mappings, onward }
    }

    /// Returns the user the CDR reads of the call by the verified client
    /// `client_iss` for the hook's user `user_id` are made for: the mapped
    /// subject and the identity those reads carry, the exchange made once
    /// now with an assertion living `lifetime`.
    ///
    /// # Errors
    ///
    /// The [`UserRefusal`] whose status the call answers with; each is
    /// logged with its typed reason.
    pub async fn acting(
        &self,
        client_iss: &str,
        user_id: Option<&str>,
        lifetime: Duration,
    ) -> Result<Acted, UserRefusal> {
        let outcome = self.exchange(client_iss, user_id, lifetime).await;
        if let Err(refusal) = &outcome {
            tracing::warn!(
                cds_client = client_iss,
                status = refusal.status().as_u16(),
                reason = %refusal,
                "a CDS Hooks user is not acted for"
            );
        }
        outcome
    }

    async fn exchange(
        &self,
        client_iss: &str,
        user_id: Option<&str>,
        lifetime: Duration,
    ) -> Result<Acted, UserRefusal> {
        let user_id = user_id
            .filter(|user| !user.trim().is_empty())
            .ok_or(UserRefusal::NoUser)?;
        let subject = self
            .mappings
            .subject(client_iss, user_id)
            .await
            .map_err(UserRefusal::Store)?
            .ok_or(UserRefusal::Unmapped)?;
        let onward = self
            .onward
            .as_ref()
            .ok_or(UserRefusal::NotConfigured(None))?;
        let user = AssertedUser::new(subject.clone())
            .and_then(|user| user.with_claim(CDS_CLIENT, client_iss.into()))
            .and_then(|user| user.with_lifetime(lifetime))
            .map_err(|error| UserRefusal::NotConfigured(Some(OnwardRefusal::Exchange(error))))?;
        let identity = onward.for_user(user).await.map_err(judge)?;
        Ok(Acted { subject, identity })
    }
}

/// Returns the refusal `refusal` of the exchange answers with: an outage
/// is `503`, settings the replica cannot serve `503`, a refusal of the user
/// `403`, and a fault of FerroTASK's own configuration `503` with no retry.
fn judge(refusal: OnwardRefusal) -> UserRefusal {
    let error = match &refusal {
        OnwardRefusal::Exchange(error) => error,
        OnwardRefusal::CeilingUnread => return UserRefusal::Settings(refusal),
        _ => return UserRefusal::NotConfigured(Some(refusal)),
    };
    match error {
        OnwardError::Token(TokenError::Discovery(_) | TokenError::Malformed { .. }) => {
            UserRefusal::Unavailable(refusal)
        }
        OnwardError::Token(TokenError::Refused { status, .. }) if status.is_server_error() => {
            UserRefusal::Unavailable(refusal)
        }
        OnwardError::Token(TokenError::Refused { .. })
        | OnwardError::Rejected(_)
        | OnwardError::RefreshToken
        | OnwardError::IssuedTokenType { .. }
        | OnwardError::InteractionRequired { .. } => UserRefusal::Refused(refusal),
        _ => UserRefusal::NotConfigured(Some(refusal)),
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_cdr::onward::OnwardRefusal;
    use http::StatusCode;

    use super::{UserRefusal, judge};

    #[test]
    fn settings_the_replica_cannot_serve_are_an_outage_a_retry_may_outlast() {
        let refused = judge(OnwardRefusal::CeilingUnread);
        assert!(matches!(refused, UserRefusal::Settings(_)), "{refused:?}");
        assert_eq!(StatusCode::SERVICE_UNAVAILABLE, refused.status());
        assert!(refused.retry(), "the answer carries Retry-After");
    }

    #[test]
    fn no_scope_ceiling_is_a_fault_of_the_configuration() {
        let refused = judge(OnwardRefusal::NoCeiling);
        assert!(
            matches!(refused, UserRefusal::NotConfigured(Some(_))),
            "{refused:?}"
        );
        assert!(!refused.retry(), "no retry outlasts a missing ceiling");
    }
}
