// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The refusals that answer a failed CDR call and a token exchange that
//! stopped one.

use ferrotask_cdr::error::CdrError;
use ferrotask_cdr::onward::{OnwardRefusal, refusal_in};

use super::{ApiError, Upstream, proc};

impl ApiError {
    /// A CDR call failed: its upstream status, refusal class and request id,
    /// or, for a call the person's token exchange stopped, the refusal
    /// [`Self::onward`] gives.
    #[must_use]
    pub fn cdr(error: &CdrError) -> Self {
        if let Some(refusal) = refusal_in(error) {
            return Self::onward(refusal);
        }
        let mut refused = Self::new(proc::CDR, "the CDR refused or failed a call");
        refused.0.upstream = Upstream {
            status: error.status().map(|status| status.as_u16()),
            class: error.class().map(|class| format!("{class:?}")),
            request_id: error.request_id().map(|id| id.as_str().to_owned()),
        };
        refused
    }

    /// The refusal for a CDR failure in the source chain of `error`: the one
    /// [`Self::onward`] gives for an exchange refusal, else the one
    /// [`Self::cdr`] gives for the first [`CdrError`]; `None` when the chain
    /// holds neither.
    #[must_use]
    pub fn cdr_in(error: &(dyn std::error::Error + 'static)) -> Option<Self> {
        if let Some(refusal) = refusal_in(error) {
            return Some(Self::onward(refusal));
        }
        std::iter::successors(Some(error), |error| error.source())
            .find_map(|error| error.downcast_ref::<CdrError>())
            .map(Self::cdr)
    }

    /// A call that reached the CDR or the store failed: the refusal
    /// [`Self::cdr_in`] gives for a CDR failure in its source chain, else
    /// [`Self::store`].
    #[must_use]
    pub fn failure(error: &(dyn std::error::Error + 'static)) -> Self {
        match Self::cdr_in(error) {
            Some(refused) => refused,
            None => Self::store(error),
        }
    }

    /// The person's token was not exchanged for the CDR (section 11.3): a
    /// token the exchange does not take is forbidden, settings the replica
    /// cannot serve are unavailable, a missing scope ceiling and a failed
    /// exchange are CDR failures, the latter with the authorization
    /// server's status.
    #[must_use]
    pub fn onward(refusal: &OnwardRefusal) -> Self {
        match refusal {
            OnwardRefusal::NoSubjectToken | OnwardRefusal::ForeignIssuer => Self::new(
                proc::FORBIDDEN,
                "the access token cannot be exchanged for the CDR",
            ),
            OnwardRefusal::CeilingUnread => Self::settings_unavailable(),
            OnwardRefusal::NoCeiling => Self::new(
                proc::CDR,
                "the cdr runtime setting names no scope ceiling for the token exchange",
            ),
            _ => {
                let refused = Self::new(
                    proc::CDR,
                    "the CDR's authorization server refused the exchange",
                );
                match refusal.status() {
                    Some(status) => refused.upstream_status(status),
                    None => refused,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_cdr::error::CdrError;
    use ferrotask_cdr::onward::OnwardRefusal;

    use super::ApiError;

    #[test]
    fn a_token_the_exchange_does_not_take_is_forbidden() {
        for refusal in [OnwardRefusal::NoSubjectToken, OnwardRefusal::ForeignIssuer] {
            let refused = ApiError::onward(&refusal);
            assert_eq!(http::StatusCode::FORBIDDEN, refused.status(), "{refusal:?}");
            assert_eq!("P-FORBIDDEN", refused.codes()[0].code());
            assert_eq!(http::StatusCode::FORBIDDEN, refused.in_cds().status());
        }
    }

    #[test]
    fn no_scope_ceiling_is_a_cdr_failure() {
        let refused = ApiError::onward(&OnwardRefusal::NoCeiling);
        assert_eq!(http::StatusCode::BAD_GATEWAY, refused.status());
        assert_eq!("P-CDR", refused.codes()[0].code());
        assert!(
            refused.message().contains("scope ceiling"),
            "{}",
            refused.message()
        );
    }

    #[test]
    fn settings_the_replica_cannot_serve_answer_unavailable_never_no_ceiling() {
        let refused = ApiError::onward(&OnwardRefusal::CeilingUnread);
        assert_eq!(http::StatusCode::SERVICE_UNAVAILABLE, refused.status());
        assert_eq!("P-UNAVAILABLE", refused.codes()[0].code());
        assert_eq!(
            ApiError::settings_unavailable().message(),
            refused.message(),
            "the answer every request that reads the settings gives"
        );
        assert!(
            !refused.message().contains("scope ceiling"),
            "{}",
            refused.message()
        );
        let in_cds = refused.in_cds();
        assert_eq!(http::StatusCode::SERVICE_UNAVAILABLE, in_cds.status());
        assert_eq!("B-UNAVAILABLE", in_cds.codes()[0].code());
    }

    #[test]
    fn a_cdr_failure_with_no_exchange_refusal_keeps_its_own_answer() {
        let refused = ApiError::cdr(&CdrError::Unset);
        assert_eq!(http::StatusCode::BAD_GATEWAY, refused.status());
        assert_eq!("the CDR refused or failed a call", refused.message());
    }
}
