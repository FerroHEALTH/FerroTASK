// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's own file.
//!
//! It holds `[server]`, the proxies in front of the console, `[site]`, what
//! the frame names, `[ferrotask]`, the FerroTASK server it is a client of, and
//! `ferrohealth-session`'s `[oidc]` and `[session]`.
//!
//! The file is the one `FERROTASK_CONSOLE_CONFIG` names, with
//! `FERROTASK_CONSOLE__<SECTION>__<KEY>` overrides and the `_file` rule for
//! every secret (`ferrohealth-config`). What Laravel for Rust owns (the
//! listener, `APP_KEY`, `APP_URL`, the log) is read from its own `APP_*`,
//! `SERVER_*` and `LOG_*` variables. No specification governs the shape:
//! our own design.
//!
//! ```toml
//! [server]
//! trusted_proxies = ["10.0.0.5"]
//!
//! [site]
//! organisation = "Acme Hospital"
//! profile_url = "https://smart.example.org/profile"
//! time_zone = "Europe/Amsterdam"
//! products = [{ id = "ferroehr", url = "https://ehr.example.org/" }]
//!
//! [ferrotask]
//! base_url = "https://task.example.org/"
//! timeout = "30s"
//!
//! [oidc]
//! issuer = "https://idp.example.org/realms/console"
//! client_id = "ferrotask-console"
//! client_secret_file = "/run/secrets/oidc-client"
//! redirect_uri = "https://console.example.org/auth/callback"
//!
//! [oidc.launch]
//! audience = "https://task.example.org/"
//!
//! [session]
//! store = "memory"
//! idle_timeout = "30min"
//! absolute_timeout = "12h"
//! ```

pub mod error;

use std::collections::BTreeMap;
use std::time::Duration;

use ferrohealth_config::loader::Loader;

use ferrohealth_server::client_address::TrustedProxy;
use ferrohealth_session::config::client::OidcSettings;
use ferrohealth_session::config::oidc::OidcSection;
use ferrohealth_session::config::session::{SessionSection, SessionSettings};
use ferrohealth_smart::jws::algorithm;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::error::Error;

/// The prefix of the console's variables: `FERROTASK_CONSOLE_CONFIG` names
/// the file and `FERROTASK_CONSOLE__` overrides a key.
pub const PREFIX: &str = "FERROTASK_CONSOLE";

/// The console's file as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// `[server]`: the proxies in front of the console.
    pub server: Server,
    /// `[site]`: the organisation, the operator's profile, the site's time
    /// zone and the products the site runs beside FerroTASK.
    pub site: Site,
    /// `[ferrotask]`: the FerroTASK server the console is a client of.
    pub ferrotask: Ferrotask,
    /// `[oidc]`: the OpenID Provider operators sign in at; without it the
    /// console offers no sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc: Option<OidcSection>,
    /// `[session]`: the store and the lifetimes of an operator's session.
    pub session: SessionSection,
}

/// `[server]`, what the console knows of the proxy that ends its TLS.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    /// The proxies whose `X-Forwarded-For` and `X-Forwarded-Proto` headers are
    /// believed, each an address or a CIDR block. Empty, the headers of every
    /// request are ignored. No other forwarded header is read.
    pub trusted_proxies: Vec<TrustedProxy>,
}

/// `[site]`, which every page's frame shows. It holds no secret and no
/// identity, so it reaches the browser as written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Site {
    /// The organisation's name, under the product in the sidebar.
    pub organisation: String,
    /// The operator's profile page at FerroSMART, the user menu's Profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_url: Option<String>,
    /// The IANA time zone dates are shown in for an operator who chose none.
    pub time_zone: String,
    /// The other FerroHEALTH products the site runs, for the switcher.
    pub products: Vec<Sibling>,
}

impl Default for Site {
    fn default() -> Self {
        Self {
            organisation: String::new(),
            profile_url: None,
            time_zone: String::from("UTC"),
            products: Vec::new(),
        }
    }
}

/// A FerroHEALTH product beside FerroTASK, named by its id alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Product {
    /// FerroBRIDGE.
    Ferrobridge,
    /// FerroEHR.
    Ferroehr,
    /// FerroFED.
    Ferrofed,
    /// FerroPIX.
    Ferropix,
    /// FerroSMART.
    Ferrosmart,
    /// FerroTERM.
    Ferroterm,
}

/// A product the site runs, with its console's address.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sibling {
    /// Which product it is.
    pub id: Product,
    /// Its console's address.
    pub url: String,
}

/// `[ferrotask]` as written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ferrotask {
    /// The server's root, under which it serves the operator API and the
    /// REST API.
    pub base_url: String,
    /// How long one call to the server may take.
    pub timeout: ferrohealth_config::units::Duration,
}

impl Default for Ferrotask {
    fn default() -> Self {
        Self {
            base_url: String::from("http://127.0.0.1:8080/"),
            timeout: ferrohealth_config::units::Duration::from_secs(30),
        }
    }
}

/// The checked settings the console runs on.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The proxies in front of the console.
    pub server: Server,
    /// What the frame names.
    pub site: Site,
    /// The FerroTASK server.
    pub ferrotask: FerrotaskSettings,
    /// The session's store and lifetimes.
    pub session: SessionSettings,
    /// The provider, when one is configured.
    pub oidc: Option<OidcSettings>,
}

/// `[ferrotask]` checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FerrotaskSettings {
    /// The server's root, ending in `/`.
    pub base: Url,
    /// How long one call may take.
    pub timeout: Duration,
}

impl Config {
    /// Reads the file `FERROTASK_CONSOLE_CONFIG` names and the process
    /// environment; without the variable only the defaults and the
    /// environment stand.
    ///
    /// # Errors
    /// Returns [`Error::Load`] with every refusal of the loader.
    pub fn load() -> Result<Self, Error> {
        Ok(Loader::new(PREFIX)?.load::<Self>(None)?.into_parts().0)
    }

    /// Reads `text` as the file and `environment` over it, for a test that
    /// states both.
    ///
    /// # Errors
    /// Returns [`Error::Load`] with every refusal of the loader.
    pub fn from_sources(
        text: Option<&str>,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, Error> {
        Ok(Loader::new(PREFIX)?
            .load_sources::<Self>(text, None, environment)?
            .into_parts()
            .0)
    }

    /// Checks every section into the settings the console runs on.
    ///
    /// # Errors
    /// Returns [`Error::Url`] or [`Error::UrlShape`] for an address that is
    /// not an http or https root, [`Error::Zero`] for a zero timeout,
    /// [`Error::TimeZone`] for a zone the IANA database does not hold,
    /// [`Error::Launch`] for an `[oidc]` that asks for patient context or
    /// names no launch audience, and [`Error::Session`] for a refused
    /// `[oidc]` or `[session]`.
    pub fn resolve(&self) -> Result<Settings, Error> {
        let base = base_url("ferrotask.base_url", &self.ferrotask.base_url)?;
        let timeout = match self.ferrotask.timeout.as_millis() {
            0 => {
                return Err(Error::Zero {
                    key: "ferrotask.timeout",
                });
            }
            millis => Duration::from_millis(millis),
        };
        if let Some(profile) = &self.site.profile_url {
            base_url("site.profile_url", profile)?;
        }
        for sibling in &self.site.products {
            base_url("site.products.url", &sibling.url)?;
        }
        if jiff::tz::TimeZone::get(&self.site.time_zone).is_err() {
            return Err(Error::TimeZone);
        }
        let oidc = self.oidc.as_ref().map(oidc).transpose()?;
        Ok(Settings {
            server: self.server.clone(),
            site: self.site.clone(),
            ferrotask: FerrotaskSettings { base, timeout },
            session: self.session.check()?,
            oidc,
        })
    }
}

/// `[oidc]` checked as the console's SMART App Launch 2.2.0 client.
fn oidc(section: &OidcSection) -> Result<OidcSettings, Error> {
    let mut section = section.clone();
    // NOTE: docs/architecture.md section 26.4: the console's sign-in accepts an ID
    // Token signed with ML-DSA alone unless its operator names other algorithms.
    section
        .algorithms
        .get_or_insert_with(|| algorithm::ML_DSA.to_vec());
    let audience = section
        .launch
        .audience
        .clone()
        .filter(|audience| !audience.trim().is_empty())
        .ok_or(Error::Launch {
            key: "oidc.launch.audience",
            reason: "names FerroTASK's own address, the one EHR launch the console takes",
        })?;
    if !section.launch.context_scopes.is_empty() {
        return Err(Error::Launch {
            key: "oidc.launch.context_scopes",
            reason: "is set by the console, which asks for no launch context",
        });
    }
    if !section.launch.trusted_issuers.is_empty() {
        return Err(Error::Launch {
            key: "oidc.launch.trusted_issuers",
            reason: "is set by the console from oidc.launch.audience alone",
        });
    }
    // NOTE: SMART App Launch 2.2.0, Scopes and Launch Context: `launch`, `launch/<type>` and
    // `patient/` ask for patient context, which docs/architecture.md section 12 never holds.
    if section.scopes.iter().any(|scope| {
        scope == "launch" || scope.starts_with("launch/") || scope.starts_with("patient/")
    }) {
        return Err(Error::Launch {
            key: "oidc.scopes",
            reason: "must hold no launch, launch/ or patient/ scope: the console asks for no patient context",
        });
    }
    // NOTE: SMART App Launch 2.2.0, App Launch, Obtain authorization code: an EHR launch's `aud`
    // is its `iss`, so the one `iss` the console takes is FerroTASK's own address.
    section.launch.trusted_issuers = vec![audience];
    Ok(section.check_with_tls(&ferrohealth_smart::config::ServerTls)?)
}

fn base_url(key: &'static str, text: &str) -> Result<Url, Error> {
    let mut url = Url::parse(text).map_err(|source| Error::Url { key, source })?;
    let shape = |reason| Error::UrlShape { key, reason };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(text: &str) -> Result<Settings, Error> {
        Config::from_sources(Some(text), &BTreeMap::new())?.resolve()
    }

    const OIDC: &str = "[oidc]\nissuer = \"https://idp.example.org/\"\nclient_id = \"ferrotask-console\"\nclient_secret = \"invented\"\nredirect_uri = \"https://console.example.org/auth/callback\"\n";

    #[test]
    fn the_base_url_gains_its_closing_slash() {
        let settings = resolved("[ferrotask]\nbase_url = \"https://task.example.org/api\"\n")
            .expect("the file is valid");
        assert_eq!(
            "https://task.example.org/api/",
            settings.ferrotask.base.as_str()
        );
    }

    #[test]
    fn a_base_url_with_userinfo_is_refused() {
        let refused = resolved("[ferrotask]\nbase_url = \"https://a:b@task.example.org/\"\n");
        assert!(
            matches!(
                refused,
                Err(Error::UrlShape {
                    key: "ferrotask.base_url",
                    ..
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_zero_timeout_is_refused() {
        let refused = resolved("[ferrotask]\ntimeout = \"0s\"\n");
        assert!(
            matches!(
                refused,
                Err(Error::Zero {
                    key: "ferrotask.timeout"
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_time_zone_the_database_does_not_hold_is_refused() {
        let refused = resolved("[site]\ntime_zone = \"Europe/Atlantis\"\n");
        assert!(matches!(refused, Err(Error::TimeZone)), "{refused:?}");
        let held = resolved("[site]\ntime_zone = \"Europe/Amsterdam\"\n");
        assert!(held.is_ok(), "{held:?}");
    }

    #[test]
    fn the_console_itself_is_no_sibling() {
        let refused = Config::from_sources(
            Some("[site]\nproducts = [{ id = \"ferrotask\", url = \"https://x.example.org/\" }]\n"),
            &BTreeMap::new(),
        );
        assert!(matches!(refused, Err(Error::Load(_))), "{refused:?}");
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let refused = Config::from_sources(Some("[ferrotask]\nbase = \"x\"\n"), &BTreeMap::new());
        assert!(matches!(refused, Err(Error::Load(_))), "{refused:?}");
    }

    #[test]
    fn a_sign_in_without_a_launch_audience_is_refused() {
        let refused = resolved(OIDC);
        assert!(
            matches!(
                refused,
                Err(Error::Launch {
                    key: "oidc.launch.audience",
                    ..
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_patient_scope_is_refused() {
        let refused = resolved(&format!(
            "{OIDC}scopes = [\"openid\", \"patient/Task.rs\"]\n[oidc.launch]\naudience = \"https://task.example.org/\"\n"
        ));
        assert!(
            matches!(
                refused,
                Err(Error::Launch {
                    key: "oidc.scopes",
                    ..
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn trusted_issuers_are_the_consoles_to_set() {
        let refused = resolved(&format!(
            "{OIDC}[oidc.launch]\naudience = \"https://task.example.org/\"\ntrusted_issuers = [\"https://other.example.org/\"]\n"
        ));
        assert!(
            matches!(
                refused,
                Err(Error::Launch {
                    key: "oidc.launch.trusted_issuers",
                    ..
                })
            ),
            "{refused:?}"
        );
    }
}
