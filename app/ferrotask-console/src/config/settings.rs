// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The checked settings the console runs on, resolved from the written
//! [`Config`] with every `_file` secret read.

use std::net::SocketAddr;
use std::time::Duration;

use ferrohealth_server::section::TlsSection;
use ferrohealth_session::config::oidc::OidcSection;
use ferrohealth_session::config::session::SessionSettings;
use ferrohealth_smart::jws::algorithm;
use ferrohealth_ui::i18n::Locale;
use url::Url;

use crate::config::Config;
use crate::config::error::Error;

/// The resolved configuration.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The socket address the console listens on.
    pub listen: SocketAddr,
    /// The TLS the listener serves, `None` for plain HTTP.
    pub tls: Option<TlsSection>,
    /// The locale a page renders in when the request names none the
    /// console's catalog holds.
    pub locale: Locale,
    /// The FerroTASK server the console is a client of.
    pub ferrotask: FerrotaskSettings,
    /// The store and the lifetimes of the sign-in sessions.
    pub session: SessionSettings,
    /// The authorisation server operators sign in at, when one is
    /// configured.
    pub oidc: Option<OidcSettings>,
}

/// The resolved `[ferrotask]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FerrotaskSettings {
    /// The root of the server, an `http` or `https` URL whose path ends in
    /// `/`.
    pub base: Url,
    /// How long one call to the server may take.
    pub timeout: Duration,
}

/// The resolved `[oidc]`.
#[derive(Debug, Clone)]
pub struct OidcSettings {
    /// The checked section, which builds the console's relying party.
    pub checked: ferrohealth_session::config::client::OidcSettings,
    /// The console's redirection endpoint, whose origin is the console's.
    redirect_uri: Url,
}

impl OidcSettings {
    /// The console's redirection endpoint.
    #[must_use]
    pub const fn redirect_uri(&self) -> &Url {
        &self.redirect_uri
    }
}

impl Config {
    /// Checks every value and reads every `_file` secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Address`] for a listen address that does not parse,
    /// [`Error::Locale`] for a `server.locale` that is no language tag,
    /// [`Error::Missing`], [`Error::Url`] and [`Error::UrlShape`] for a URL
    /// that is absent, does not parse or is not one its key admits,
    /// [`Error::Zero`] for a zero timeout, [`Error::InsecureCookie`] for
    /// `session.secure_cookie = false` on a console that is not plain HTTP
    /// on loopback, and the refusals of `[oidc]` and `[session]`.
    pub fn resolve(&self) -> Result<Settings, Error> {
        let listen: SocketAddr = self
            .server
            .listen
            .parse()
            .map_err(|source| Error::Address {
                key: String::from("server.listen"),
                source,
            })?;
        let locale = Locale::parse(&self.server.locale).map_err(|source| Error::Locale {
            key: String::from("server.locale"),
            source,
        })?;
        let base = base_url("ferrotask.base_url", &self.ferrotask.base_url)?;
        let millis = self.ferrotask.timeout.as_millis();
        if millis == 0 {
            return Err(Error::Zero {
                key: String::from("ferrotask.timeout"),
            });
        }
        let oidc = self.oidc.as_ref().map(resolve_oidc).transpose()?;
        let session = self.session.check()?;
        // NOTE: RFC 6265bis §4.1.2.5: a cookie without `Secure` travels over plain
        // HTTP, so it is admitted only where the console itself is HTTP on loopback.
        let plain_on_loopback = oidc.as_ref().map_or_else(
            || self.server.tls.is_none() && listen.ip().is_loopback(),
            |oidc| oidc.redirect_uri.scheme() == "http" && is_loopback(&oidc.redirect_uri),
        );
        if !session.secure_cookie() && !plain_on_loopback {
            return Err(Error::InsecureCookie {
                key: String::from("session.secure_cookie"),
            });
        }
        Ok(Settings {
            listen,
            tls: self.server.tls.clone(),
            locale,
            ferrotask: FerrotaskSettings {
                base,
                timeout: Duration::from_millis(millis),
            },
            session,
            oidc,
        })
    }
}

/// Resolves `[oidc]`, its `algorithms` the three ML-DSA parameter sets
/// when the section leaves them unset.
fn resolve_oidc(oidc: &OidcSection) -> Result<OidcSettings, Error> {
    let mut section = oidc.clone();
    // NOTE: docs/architecture.md section 26.4: the console's sign-in accepts an ID
    // Token signed with ML-DSA alone unless its operator names other algorithms.
    section
        .algorithms
        .get_or_insert_with(|| algorithm::ML_DSA.to_vec());
    launch(&mut section)?;
    let checked = section.check_with_tls(&ferrohealth_smart::config::ServerTls)?;
    let redirect_uri = Url::parse(oidc.redirect_uri.expose()).map_err(|source| Error::Url {
        key: String::from("oidc.redirect_uri"),
        source,
    })?;
    Ok(OidcSettings {
        checked,
        redirect_uri,
    })
}

/// Holds `[oidc]` to the console's SMART App Launch 2.2.0 sign-in, and
/// trusts an EHR launch from `oidc.launch.audience` alone.
///
/// The console signs in by standalone or EHR launch only, with the token's
/// `aud` FerroTASK's `[auth] public_url`, which `oidc.launch.audience`
/// names. It asks for no patient context: `oidc.scopes` holds no `launch`,
/// `launch/` or `patient/` scope and `oidc.launch.context_scopes` stays
/// empty, so a session keeps no context member a token answer carries.
fn launch(section: &mut OidcSection) -> Result<(), Error> {
    let audience = section
        .launch
        .audience
        .clone()
        .filter(|audience| !audience.trim().is_empty())
        .ok_or_else(|| Error::Missing {
            key: String::from("oidc.launch.audience"),
        })?;
    if !section.launch.context_scopes.is_empty() {
        return Err(Error::Fixed {
            key: String::from("oidc.launch.context_scopes"),
            reason: "the console asks for no launch context",
        });
    }
    if !section.launch.trusted_issuers.is_empty() {
        return Err(Error::Fixed {
            key: String::from("oidc.launch.trusted_issuers"),
            reason: "the console takes an EHR launch from oidc.launch.audience alone",
        });
    }
    // NOTE: SMART App Launch 2.2.0, Scopes and Launch Context: `launch`, `launch/<type>` and
    // `patient/` ask for patient context, which docs/architecture.md section 12 never holds.
    if section.scopes.iter().any(|scope| {
        scope == "launch" || scope.starts_with("launch/") || scope.starts_with("patient/")
    }) {
        return Err(Error::Scope {
            key: String::from("oidc.scopes"),
            reason: "must hold no launch, launch/ or patient/ scope: the console asks for no patient context",
        });
    }
    // NOTE: SMART App Launch 2.2.0, App Launch, Obtain authorization code: an EHR launch's `aud`
    // is its `iss`, so the one `iss` the console takes is FerroTASK's own address.
    section.launch.trusted_issuers = vec![audience];
    Ok(())
}

/// Parses an `http` or `https` URL with a host, no userinfo, no query and
/// no fragment, and ends its path in `/`.
fn base_url(key: &str, text: &str) -> Result<Url, Error> {
    if text.trim().is_empty() {
        return Err(Error::Missing {
            key: key.to_owned(),
        });
    }
    let mut url = Url::parse(text).map_err(|source| Error::Url {
        key: key.to_owned(),
        source,
    })?;
    let shape = |reason| Error::UrlShape {
        key: key.to_owned(),
        reason,
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(shape("must be an http or https URL"));
    }
    if url.host().is_none() {
        return Err(shape("must name a host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(shape("must not carry userinfo"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(shape("must not carry a query or a fragment"));
    }
    // NOTE: RFC 3986 §5.2.3: a reference merges with the base path up to its
    // last `/`, so the base ends in one or its last segment would be dropped.
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// Whether `url` names a loopback host: `localhost`, `127.0.0.0/8` or `::1`.
fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::config::Config;

    #[test]
    fn the_sign_in_takes_ml_dsa_alone_unless_the_operator_names_algorithms() {
        let text = r#"
[oidc]
issuer = "https://idp.example.org/"
authorization_endpoint = "https://idp.example.org/authorize"
token_endpoint = "https://idp.example.org/token"
jwks_uri = "https://idp.example.org/jwks"
client_id = "ferrotask-console"
client_secret = "invented-secret"
redirect_uri = "https://console.example.org/auth/callback"

[oidc.launch]
audience = "https://ferrotask.example.org"
"#;
        let settings = Config::from_sources(Some(text), &BTreeMap::new())
            .unwrap()
            .resolve()
            .unwrap();
        let algorithms = settings
            .oidc
            .unwrap()
            .checked
            .algorithms()
            .unwrap()
            .to_vec();
        assert_eq!(
            ferrohealth_smart::jws::algorithm::ML_DSA.to_vec(),
            algorithms
        );
    }

    #[test]
    fn a_base_url_with_a_query_is_refused() {
        let text = "[ferrotask]\nbase_url = \"https://ferrotask.example.org/?x=1\"\n";
        let refused = Config::from_sources(Some(text), &BTreeMap::new())
            .unwrap()
            .resolve()
            .unwrap_err();
        assert!(
            refused.to_string().contains("ferrotask.base_url"),
            "{refused}"
        );
    }

    #[test]
    fn a_zero_timeout_is_refused() {
        let text = "[ferrotask]\ntimeout = \"0s\"\n";
        let refused = Config::from_sources(Some(text), &BTreeMap::new())
            .unwrap()
            .resolve()
            .unwrap_err();
        assert!(
            refused.to_string().contains("ferrotask.timeout"),
            "{refused}"
        );
    }
}
