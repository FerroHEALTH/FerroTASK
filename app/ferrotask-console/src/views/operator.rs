// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The signed-in operator as every page shows them: a name, never a token
//! or a scope list.

use std::future::ready;

use axum::extract::FromRequestParts;
use ferrohealth_session::record::{Credential, Held};
use http::request::Parts;
use laravel::prelude::*;
use serde::Serialize;

use crate::ferrotask::AccessToken;

/// The signed-in operator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Operator {
    /// The name the provider gave.
    pub name: Option<String>,
}

impl Operator {
    /// The operator of a live session, `None` for any other.
    #[must_use]
    pub fn of(held: &Held) -> Option<Self> {
        let Held::SignedIn(session) = held else {
            return None;
        };
        Some(Self {
            name: session.operator().map(str::to_owned),
        })
    }
}

/// The access token of a live session; `None` for any other, and for a
/// Basic sign-in, which carries no token for the FerroTASK server.
#[must_use]
pub fn token(held: &Held) -> Option<AccessToken> {
    match held {
        Held::SignedIn(session) => match session.credential() {
            Credential::Bearer(token) => Some(AccessToken::new(token.clone())),
            Credential::Basic { .. } => None,
        },
        Held::TokenExpired | Held::Ended | Held::Absent => None,
    }
}

/// The signed-in operator's access token, which every handler that calls
/// the FerroTASK server takes as an extractor; a request without one answers `401`.
#[derive(Debug)]
pub struct Signed(pub AccessToken);

impl<S: Send + Sync> FromRequestParts<S> for Signed {
    type Rejection = laravel::Error;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = laravel::Result<Self>> + Send {
        ready(
            parts
                .extensions
                .get::<Held>()
                .and_then(token)
                .map(Self)
                .or_abort(401),
        )
    }
}

/// The signed-in operator's subject, `None` without a live session or
/// when the provider named none; a page compares it, never shows it.
#[derive(Debug)]
pub struct Subject(pub Option<String>);

impl<S: Send + Sync> FromRequestParts<S> for Subject {
    type Rejection = laravel::Error;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = laravel::Result<Self>> + Send {
        let subject = match parts.extensions.get::<Held>() {
            Some(Held::SignedIn(session)) => session.subject().map(str::to_owned),
            _ => None,
        };
        ready(Ok(Self(subject)))
    }
}
