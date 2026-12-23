// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[auth]` section: `ferrohealth-smart`'s resource-server section with
//! FerroTASK's own keys beside it.
//!
//! The crate owns every key it reads (the `[auth.issuer.<name>]` tables of
//! the authorization servers whose tokens the API admits, with their
//! audiences, `realm` and `tls`) and refuses an unknown one. FerroTASK reads
//! three keys beside them: `administrator_claim`, the role that names an
//! administrator, `public_url`, the public base URL of FerroTASK's routes,
//! which is the audience of an issuer that names none and the base of each
//! CDS Hooks endpoint URL, and `post_quantum_only`, which is on unless set
//! (`docs/architecture.md` sections 11.5, 25.11 and 26). Each is bootstrap,
//! because without it no operator can sign in to make the first settings
//! change. No specification governs this: our own design.

use std::fmt;
use std::marker::PhantomData;

use ferrohealth_smart::config::{self, AuthMode, IssuerEntry, Resolved, ServerTls};
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::kind::IssuerKind;
use ferrohealth_smart::resource::described::Described;
use serde::de::value::{MapAccessDeserializer, StringDeserializer};
use serde::de::{DeserializeSeed, Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::config::error::Error;

/// The key of the administrator role.
const ADMINISTRATOR_CLAIM: &str = "administrator_claim";

/// The key of the public base URL.
const PUBLIC_URL: &str = "public_url";

/// The key of the ML-DSA-only switch.
const POST_QUANTUM_ONLY: &str = "post_quantum_only";

/// The `[auth]` section as written.
#[derive(Debug, Clone, Serialize)]
pub struct AuthSection {
    /// The role, in a token's role claims, that names an administrator.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub administrator_claim: Option<String>,
    /// The public base URL of FerroTASK's routes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    /// Every key `ferrohealth-smart` reads, `post_quantum_only` among them.
    #[serde(flatten)]
    pub smart: config::AuthSection,
}

impl Default for AuthSection {
    fn default() -> Self {
        Self {
            administrator_claim: None,
            public_url: None,
            // NOTE: docs/architecture.md section 26.4: a token verifies with ML-DSA alone unless the operator turns it off.
            smart: config::AuthSection {
                post_quantum_only: true,
                ..config::AuthSection::default()
            },
        }
    }
}

/// The `[auth]` section resolved: the crate's issuers checked, and
/// FerroTASK's keys beside them.
#[derive(Debug)]
pub struct AuthSettings {
    /// The role that names an administrator.
    pub administrator_claim: Option<String>,
    /// The public base URL, without a terminating `/`.
    pub public_url: Option<String>,
    /// What `ferrohealth-smart` resolved, or `None` when no issuer is
    /// configured and the API admits no caller.
    pub resolved: Option<Box<Resolved>>,
    /// The issuer the SMART discovery document describes, or `None` when no
    /// issuer has metadata to describe.
    pub described: Option<Described<()>>,
}

impl AuthSection {
    /// Resolves the section: the public URL checked, every table FerroTASK
    /// would never apply refused, and the crate's rules held.
    ///
    /// A section that names no issuer resolves to none: the API then admits
    /// no caller, while the health routes stay served.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for a `public_url` that is no `https` URL
    /// (or `http` on a loopback host), for `enabled = false`, `[auth.basic]`,
    /// `[auth.dpop]`, a `federation` issuer, an issuer under
    /// `mode = "introspection"` or one with a party table, and
    /// [`Error::Auth`] for every rule `ferrohealth-smart` checks, an
    /// issuer's `algorithms` naming an algorithm that is no ML-DSA
    /// parameter set under `post_quantum_only` among them, and
    /// [`Error::DescribedIssuer`] when the discovery document could describe
    /// several issuers, or the one named has no metadata.
    pub fn resolve(&self) -> Result<AuthSettings, Error> {
        let public_url = self.public_url.as_deref().map(public_url).transpose()?;
        let smart = &with_ml_dsa(&self.smart);
        // NOTE: docs/architecture.md section 11.5: every API route needs a checked token.
        if !smart.enabled {
            return Err(value(
                "auth.enabled",
                "FerroTASK always authenticates its callers",
            ));
        }
        unapplied(smart)?;
        let resolved = if smart.issuer.is_empty() {
            None
        } else {
            let bases: Vec<&str> = public_url.iter().map(String::as_str).collect();
            Some(Box::new(
                smart
                    .resolve_with_tls(&ServerTls, &bases)
                    .map_err(|source| Error::Auth {
                        source: Box::new(source),
                    })?,
            ))
        };
        let described = resolved
            .as_deref()
            .map(crate::smart::configuration::described)
            .transpose()
            .map_err(|source| Error::DescribedIssuer {
                source: Box::new(source),
            })?
            .flatten();
        Ok(AuthSettings {
            administrator_claim: self.administrator_claim.clone(),
            public_url,
            resolved,
            described,
        })
    }
}

/// Returns `section` with the three ML-DSA parameter sets added to each
/// issuer's default algorithm list when `post_quantum_only` is off, so
/// turning it off admits classical tokens beside ML-DSA ones and never in
/// their place; an explicit list stays as written.
fn with_ml_dsa(section: &config::AuthSection) -> config::AuthSection {
    let mut section = section.clone();
    if section.post_quantum_only {
        return section;
    }
    let default = IssuerEntry::default().algorithms;
    for entry in section.issuer.values_mut() {
        if entry.algorithms == default {
            // NOTE: docs/architecture.md section 26.4: the authorisation server signs FerroTASK's tokens with ML-DSA-65.
            entry
                .algorithms
                .extend([Algorithm::MlDsa44, Algorithm::MlDsa65, Algorithm::MlDsa87]);
        }
    }
    section
}

/// Returns `text` without a terminating `/` when it is an `https` URL, or
/// `http` on a loopback host, with no query and no fragment.
fn public_url(text: &str) -> Result<String, Error> {
    let refused = || {
        value(
            "auth.public_url",
            "an https URL (http only on a loopback host) with no query or fragment",
        )
    };
    let url = url::Url::parse(text.trim()).map_err(|_parse| refused())?;
    let loopback = match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    let secure = url.scheme() == "https" || (url.scheme() == "http" && loopback);
    if !secure || url.query().is_some() || url.fragment().is_some() {
        return Err(refused());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// Refuses each table of `section` FerroTASK would read and never apply.
///
/// `[auth.basic]` sends a reusable password where every person holds a
/// token of the authorization server, `[auth.dpop]` needs a proof replay
/// store FerroTASK builds none of, a party table binds a login to a party
/// FerroTASK keeps none of, a `federation` issuer names another party's
/// professionals, and an introspected token's signature is never checked
/// here, so `post_quantum_only` could not hold for it.
fn unapplied(section: &config::AuthSection) -> Result<(), Error> {
    // NOTE: no specification governs this: our own design; a key that would be read and
    // never applied is refused, so an operator never believes it is in force.
    if section.basic.is_some() {
        return Err(value(
            "auth.basic",
            "FerroTASK admits a person by an access token of the authorization server alone",
        ));
    }
    if section.dpop.is_some() {
        return Err(value(
            "auth.dpop",
            "FerroTASK checks no DPoP proof (RFC 9449), so the table would never apply",
        ));
    }
    for (name, entry) in section.issuers() {
        if entry.kind == Some(IssuerKind::Federation) {
            return Err(value(
                format!("auth.issuer.{name}.kind"),
                "FerroTASK admits the tokens of its own authorization server, never another party's",
            ));
        }
        if entry.mode == AuthMode::Introspection {
            return Err(value(
                format!("auth.issuer.{name}.mode"),
                "FerroTASK verifies every token's signature itself, so post_quantum_only holds for it",
            ));
        }
        if entry.party.is_some() {
            return Err(value(
                format!("auth.issuer.{name}.party"),
                "FerroTASK binds no login to a party, so the table would never apply",
            ));
        }
    }
    Ok(())
}

/// Returns the refusal of `key` under `rule`.
fn value(key: impl Into<String>, rule: &'static str) -> Error {
    Error::Value {
        key: key.into(),
        rule,
    }
}

impl<'de> Deserialize<'de> for AuthSection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(SectionVisitor)
    }
}

/// Reads `[auth]`, taking FerroTASK's keys out before the crate reads the
/// rest.
struct SectionVisitor;

impl<'de> Visitor<'de> for SectionVisitor {
    type Value = AuthSection;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the [auth] table")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<AuthSection, A::Error> {
        let mut own = Own::default();
        let mut smart = config::AuthSection::deserialize(MapAccessDeserializer::new(WithoutOwn {
            inner: map,
            own: &mut own,
        }))?;
        smart.post_quantum_only = own.post_quantum_only.unwrap_or(true);
        Ok(AuthSection {
            administrator_claim: own.administrator_claim,
            public_url: own.public_url,
            smart,
        })
    }
}

/// FerroTASK's own keys of `[auth]`, as read.
#[derive(Default)]
struct Own {
    /// `administrator_claim`.
    administrator_claim: Option<String>,
    /// `public_url`.
    public_url: Option<String>,
    /// `post_quantum_only`, read here so its default is FerroTASK's.
    post_quantum_only: Option<bool>,
}

impl Own {
    /// Returns the own key `key` names, when it is one.
    fn key(key: &str) -> Option<&'static str> {
        [ADMINISTRATOR_CLAIM, PUBLIC_URL, POST_QUANTUM_ONLY]
            .into_iter()
            .find(|own| *own == key)
    }

    /// Reads the value of the own key `key` from `map`.
    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        key: &'static str,
        map: &mut A,
    ) -> Result<(), A::Error> {
        match key {
            ADMINISTRATOR_CLAIM => once(map, &mut self.administrator_claim, key),
            PUBLIC_URL => once(map, &mut self.public_url, key),
            _ => once(map, &mut self.post_quantum_only, key),
        }
    }
}

/// Reads the next value of `map` into `slot`, refusing a second one.
fn once<'de, A: MapAccess<'de>, T: Deserialize<'de>>(
    map: &mut A,
    slot: &mut Option<T>,
    key: &'static str,
) -> Result<(), A::Error> {
    if slot.is_some() {
        return Err(A::Error::duplicate_field(key));
    }
    *slot = Some(map.next_value()?);
    Ok(())
}

/// The entries of `[auth]` with FerroTASK's keys taken out into `own`.
struct WithoutOwn<'a, A> {
    /// The table's entries.
    inner: A,
    /// Where FerroTASK's keys go.
    own: &'a mut Own,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for WithoutOwn<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        let mut seed = Some(seed);
        loop {
            let key = KeyOrOwn {
                seed: &mut seed,
                marker: PhantomData,
            };
            match self.inner.next_key_seed(key)? {
                None => return Ok(None),
                Some(Key::Shared(value)) => return Ok(Some(value)),
                Some(Key::Own(key)) => self.own.read(key, &mut self.inner)?,
            }
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.inner.next_value_seed(seed)
    }
}

/// A key of `[auth]`: one the crate reads, by its seed, or one of
/// FerroTASK's.
enum Key<T> {
    /// A key the crate's section reads.
    Shared(T),
    /// A key FerroTASK reads.
    Own(&'static str),
}

/// Reads one key of `[auth]` inside the table's own key read, so a refused
/// key is reported at its path.
struct KeyOrOwn<'s, K> {
    /// The crate's key seed, until a key of the crate takes it.
    seed: &'s mut Option<K>,
    /// The seed's type.
    marker: PhantomData<fn() -> K>,
}

impl<'de, K: DeserializeSeed<'de>> DeserializeSeed<'de> for KeyOrOwn<'_, K> {
    type Value = Key<K::Value>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_identifier(self)
    }
}

impl<'de, K: DeserializeSeed<'de>> Visitor<'de> for KeyOrOwn<'_, K> {
    type Value = Key<K::Value>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a key of the [auth] table")
    }

    fn visit_str<E: serde::de::Error>(self, key: &str) -> Result<Self::Value, E> {
        if let Some(own) = Own::key(key) {
            return Ok(Key::Own(own));
        }
        let seed = self
            .seed
            .take()
            .ok_or_else(|| E::custom("an [auth] key was read twice"))?;
        seed.deserialize(StringDeserializer::<E>::new(key.to_owned()))
            .map(Key::Shared)
    }
}
