// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A person's identity on every CDR call (`docs/architecture.md` sections
//! 9.5 and 11.3).
//!
//! A call made for a person reaches the CDR under a token the CDR's
//! authorization server exchanges for that person, through
//! `ferrohealth-smart`'s onward client: an API caller's own access token as
//! the RFC 8693 §2.1 `subject_token`, or, for a user a CDS client asserts, a
//! JWT FerroTASK signs ([`AssertedUser`]) with no `actor_token`. The client
//! authenticates as FerroTASK by `private_key_jwt` (RFC 7523 §2.2), checks
//! every issued token and holds it in memory until a margin before its
//! `exp`, keyed by the subject and the target, whose scope is the `cdr`
//! runtime setting's ceiling read at each exchange. A failed exchange is a
//! typed refusal carrying the upstream status, and nothing here ever falls
//! back to the service identity. No specification governs these choices:
//! our own design over RFC 8693.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use ferrohealth_smart::client::TokenError;
use ferrohealth_smart::client::onward::exchange::Onward;
use ferrohealth_smart::client::onward::{AssertedUser, OnwardError, SubjectToken, Target};
use ferrohealth_smart::config::onward::OnwardLane;
use ferrohealth_smart::resource::Caller;
use ferrohealth_smart::scope::ScopeSet;
use http::{HeaderValue, StatusCode};
use openehr_its::rest::client::{Credentials, CredentialsError, CredentialsProvider};
use secrecy::SecretString;

/// The scheme of an RFC 6750 §2.1 bearer credential, with its separator.
const BEARER: &str = "Bearer ";

/// The scope ceiling of every exchange, read at each one so an approved
/// change of the `cdr` runtime setting bounds the next.
pub trait Ceiling: Send + Sync {
    /// Returns the ceiling, or `None` while none is set.
    ///
    /// # Errors
    ///
    /// Returns [`CeilingUnread`] while the settings that name the ceiling
    /// cannot be read, so whether one is set is not known.
    fn scope(&self) -> Result<Option<ScopeSet>, CeilingUnread>;
}

impl<F: Fn() -> Result<Option<ScopeSet>, CeilingUnread> + Send + Sync> Ceiling for F {
    fn scope(&self) -> Result<Option<ScopeSet>, CeilingUnread> {
        self()
    }
}

/// The scope ceiling cannot be read: the settings that name it cannot be
/// served now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the settings that name the scope ceiling cannot be read")]
pub struct CeilingUnread;

/// The onward lane to the CDR: the client of the CDR authorization server's
/// token exchange, the CDR as its target, and the scope ceiling.
///
/// Cheap to clone: clones share one token cache.
#[derive(Clone)]
pub struct CdrOnward {
    client: Onward,
    issuer: String,
    target: Target,
    ceiling: Arc<dyn Ceiling>,
    asserted: Ledger,
}

/// The tokens served for each asserted user, by subject, so a change of
/// whom a user maps to drops them ([`CdrOnward::forget`]).
type Ledger = Arc<Mutex<BTreeMap<String, Vec<(SubjectToken, Target, HeaderValue)>>>>;

/// The most tokens the ledger holds for one subject; an older one has
/// expired by then, since an asserted user's token lives at most five
/// minutes.
const LEDGER_DEPTH: usize = 16;

impl fmt::Debug for CdrOnward {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CdrOnward")
            .field("issuer", &self.issuer)
            .field("audiences", &self.target.audiences())
            .finish_non_exhaustive()
    }
}

/// Why a call for a person does not reach the CDR.
///
/// No variant carries a token, a secret or a claim value.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OnwardRefusal {
    /// The caller authenticated without a verified bearer token to
    /// exchange.
    #[error("the caller presented no verified token to exchange")]
    NoSubjectToken,
    /// The caller's token was issued by another authorization server than
    /// the CDR's, whose exchange takes only its own tokens (section 11.3).
    #[error("the caller's token is not issued by the CDR's authorization server")]
    ForeignIssuer,
    /// The `cdr` runtime setting names no scope ceiling, so nothing is
    /// asked for.
    #[error("the cdr setting names no scope ceiling for the token exchange")]
    NoCeiling,
    /// The settings that name the scope ceiling cannot be read now, so
    /// whether a ceiling is set is not known and nothing is asked for.
    #[error("the settings that name the scope ceiling cannot be read")]
    CeilingUnread,
    /// The authorization server refused the exchange, could not be reached,
    /// or issued a token that fails the onward check.
    #[error("the token exchange for the CDR failed")]
    Exchange(#[source] OnwardError),
}

impl OnwardRefusal {
    /// Returns the status the authorization server answered, when it
    /// answered.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Self::Exchange(error) => error.status(),
            Self::NoSubjectToken | Self::ForeignIssuer | Self::NoCeiling | Self::CeilingUnread => {
                None
            }
        }
    }

    /// Returns whether the authorization server refused the scope asked for,
    /// the ceiling, for this person (RFC 6749 §5.2, `invalid_scope`).
    #[must_use]
    pub fn scope_refused(&self) -> bool {
        matches!(
            self,
            Self::Exchange(OnwardError::Token(TokenError::Refused { error: Some(refused), .. }))
                if refused.error == "invalid_scope"
        )
    }
}

impl CdrOnward {
    /// Returns the lane over `lane`, the resolved `[credentials.onward]`
    /// table whose issuer is `issuer`, asking for the scope `ceiling` reads.
    #[must_use]
    pub fn new(
        lane: OnwardLane,
        issuer: impl Into<String>,
        ceiling: impl Ceiling + 'static,
    ) -> Self {
        Self {
            client: lane.onward,
            issuer: issuer.into(),
            target: lane.target,
            ceiling: Arc::new(ceiling),
            asserted: Ledger::default(),
        }
    }

    /// Drops every token the lane holds for the asserted user `subject`, so
    /// the next call for them exchanges again: the answer to a change of
    /// the user mapping that named them (`docs/architecture.md` section
    /// 11.2).
    pub fn forget(&self, subject: &str) {
        let served = self
            .asserted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(subject);
        for (token, target, header) in served.into_iter().flatten() {
            self.client.invalidate(&token, None, &target, &header);
        }
    }

    /// Returns the issuer whose tokens the lane exchanges.
    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Returns the target of the next exchange: the CDR under the current
    /// ceiling.
    fn target(&self) -> Result<Target, OnwardRefusal> {
        let scope = self
            .ceiling
            .scope()
            .map_err(|CeilingUnread| OnwardRefusal::CeilingUnread)?
            .filter(|scope| !scope.is_empty())
            .ok_or(OnwardRefusal::NoCeiling)?;
        let mut target = Target::new(self.target.audiences().iter().cloned());
        for indicator in self.target.indicators() {
            target = target.with_indicator(indicator.clone());
        }
        Ok(target.with_scope(scope))
    }

    /// Returns the identity an API caller's CDR calls carry: `token`, the
    /// bearer token `caller` was admitted with, exchanged once now, so a
    /// refusal is known before any CDR call.
    ///
    /// # Errors
    ///
    /// [`OnwardRefusal::NoSubjectToken`] for a caller without a verified
    /// bearer token, [`OnwardRefusal::ForeignIssuer`] for a token of
    /// another issuer, [`OnwardRefusal::NoCeiling`] with no ceiling set,
    /// [`OnwardRefusal::CeilingUnread`] while the settings cannot be read, and
    /// [`OnwardRefusal::Exchange`] with the upstream status when the
    /// exchange fails.
    pub async fn for_caller(
        &self,
        caller: &Caller,
        token: SecretString,
    ) -> Result<ActingFor, OnwardRefusal> {
        if caller.issuer() != Some(self.issuer.as_str()) {
            return Err(OnwardRefusal::ForeignIssuer);
        }
        let subject = SubjectToken::from_caller(caller, token).map_err(|error| match error {
            OnwardError::NoSubjectToken => OnwardRefusal::NoSubjectToken,
            other => OnwardRefusal::Exchange(other),
        })?;
        self.acting(Who::Caller(subject)).await
    }

    /// Returns the identity an API caller's CDR calls carry, exchanging
    /// `token`, the bearer token `caller` was admitted with, on its first
    /// call ([`Self::for_caller`]) and keeping that outcome for every later
    /// call, so a request that never reaches the CDR never exchanges.
    ///
    /// A refusal fails each call with a [`CredentialsError`] that
    /// [`refusal_in`] reads back.
    #[must_use]
    pub fn deferred(&self, caller: &Caller, token: SecretString) -> Deferred {
        Deferred {
            lane: self.clone(),
            caller: caller.clone(),
            token,
            outcome: tokio::sync::OnceCell::new(),
        }
    }

    /// Returns the identity the CDR calls for `user`, a user FerroTASK
    /// asserts itself, carry; the exchange runs once now.
    ///
    /// # Errors
    ///
    /// [`OnwardRefusal::NoCeiling`] with no ceiling set,
    /// [`OnwardRefusal::CeilingUnread`] while the settings cannot be read, and
    /// [`OnwardRefusal::Exchange`] with the upstream status when the
    /// assertion cannot be signed or the exchange fails.
    pub async fn for_user(&self, user: AssertedUser) -> Result<ActingFor, OnwardRefusal> {
        self.acting(Who::Asserted(user)).await
    }

    /// Exchanges for `who` once and returns the identity that keeps doing
    /// so.
    async fn acting(&self, who: Who) -> Result<ActingFor, OnwardRefusal> {
        let acting = ActingFor {
            client: self.client.clone(),
            asserted: Arc::clone(&self.asserted),
            who,
            target: self.target()?,
            served: Arc::new(Mutex::new(None)),
        };
        acting.token().await.map_err(OnwardRefusal::Exchange)?;
        Ok(acting)
    }
}

/// Whom an identity's token is exchanged for.
#[derive(Clone)]
enum Who {
    /// An API caller, by its own access token.
    Caller(SubjectToken),
    /// A user FerroTASK asserts; each exchange signs a fresh assertion,
    /// since the authorization server accepts each `jti` once.
    Asserted(AssertedUser),
}

/// The identity of one person's CDR calls: every call carries a token
/// exchanged for that person, from the lane's cache while one is held.
///
/// Its `Debug` rendering names no token, subject or claim.
#[derive(Clone)]
pub struct ActingFor {
    client: Onward,
    asserted: Ledger,
    who: Who,
    target: Target,
    // The subject and `Authorization` value last handed out, so a refusal
    // drops exactly that token.
    served: Arc<Mutex<Option<(SubjectToken, HeaderValue)>>>,
}

impl fmt::Debug for ActingFor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActingFor").finish_non_exhaustive()
    }
}

impl ActingFor {
    /// Returns the bare bearer token for the next call, exchanging when the
    /// cache holds none.
    async fn token(&self) -> Result<String, OnwardError> {
        let subject = match &self.who {
            Who::Caller(subject) => subject.clone(),
            Who::Asserted(user) => self.client.assert_user(user).await?,
        };
        let issued = self.client.token(&subject, None, &self.target).await?;
        let header = issued.header().clone();
        let bare = header
            .to_str()
            .ok()
            .and_then(|value| value.strip_prefix(BEARER))
            .map(str::to_owned)
            .ok_or(OnwardError::Token(TokenError::Unusable))?;
        if let Who::Asserted(user) = &self.who {
            let mut ledger = self.asserted.lock().unwrap_or_else(PoisonError::into_inner);
            let served = ledger.entry(user.subject().to_owned()).or_default();
            if !served.iter().any(|(_, _, held)| *held == header) {
                if served.len() == LEDGER_DEPTH {
                    served.remove(0);
                }
                served.push((subject.clone(), self.target.clone(), header.clone()));
            }
        }
        *self.served.lock().unwrap_or_else(PoisonError::into_inner) = Some((subject, header));
        Ok(bare)
    }
}

/// The identity of one API request's CDR calls, exchanged on the first of
/// them ([`CdrOnward::deferred`]).
///
/// The outcome of that exchange, an identity or a refusal, is kept for the
/// identity's life, which is one request's, so the request exchanges at
/// most once. Its `Debug` rendering names no token, subject or claim.
pub struct Deferred {
    lane: CdrOnward,
    caller: Caller,
    token: SecretString,
    outcome: tokio::sync::OnceCell<Result<ActingFor, Arc<OnwardRefusal>>>,
}

impl fmt::Debug for Deferred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deferred")
            .field("exchanged", &self.outcome.initialized())
            .finish_non_exhaustive()
    }
}

impl Deferred {
    /// Returns the identity the exchange gave, exchanging on the first
    /// call.
    async fn acting(&self) -> Result<&ActingFor, Arc<OnwardRefusal>> {
        self.outcome
            .get_or_init(|| async {
                self.lane
                    .for_caller(&self.caller, self.token.clone())
                    .await
                    .map_err(Arc::new)
            })
            .await
            .as_ref()
            .map_err(Arc::clone)
    }
}

#[async_trait::async_trait]
impl CredentialsProvider for Deferred {
    async fn credentials(&self) -> Result<Credentials, CredentialsError> {
        self.acting()
            .await
            .map_err(CredentialsError::new)?
            .credentials()
            .await
    }

    fn refused(&self) {
        if let Some(Ok(acting)) = self.outcome.get() {
            acting.refused();
        }
    }
}

/// Returns the exchange refusal that stopped a call of a [`Deferred`]
/// identity, wherever it sits in `error`'s chain of sources.
#[must_use]
pub fn refusal_in<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a OnwardRefusal> {
    std::iter::successors(Some(error), |error| error.source())
        .find_map(|error| error.downcast_ref::<Arc<OnwardRefusal>>())
        .map(|refusal| &**refusal)
}

#[async_trait::async_trait]
impl CredentialsProvider for ActingFor {
    async fn credentials(&self) -> Result<Credentials, CredentialsError> {
        self.token()
            .await
            .map(Credentials::bearer)
            .map_err(CredentialsError::new)
    }

    fn refused(&self) {
        let served = self
            .served
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((subject, stale)) = served {
            self.client.invalidate(&subject, None, &self.target, &stale);
        }
    }
}
