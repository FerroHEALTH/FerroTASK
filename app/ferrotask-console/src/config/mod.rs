// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's configuration, read by `ferrohealth-config`.
//!
//! The layers are the defaults, a TOML file, the `FERROTASK_CONSOLE__`
//! environment overrides and the `--set` arguments, and every secret is
//! reachable through a `<key>_file` sibling read at start. [`Config`] is
//! the tree as written, every default in its struct's `Default` impl;
//! [`Config::resolve`] turns it into the checked [`settings::Settings`] the
//! console runs on. No specification governs the configuration: our own
//! design.
//!
//! ```toml
//! [server]
//! listen = "0.0.0.0:3000"
//!
//! [ferrotask]
//! base_url = "https://ferrotask.example.org/"
//!
//! [oidc]
//! issuer = "https://idp.example.org/"
//! client_id = "ferrotask-console"
//! client_secret_file = "/run/secrets/console-client-secret"
//! redirect_uri = "https://console.example.org/auth/callback"
//!
//! [oidc.launch]
//! audience = "https://ferrotask.example.org"
//! ```
//!
//! `[oidc]` and `[session]` are the sections of `ferrohealth-session`. Its
//! `algorithms`, unset, are the three ML-DSA parameter sets
//! (`docs/architecture.md` section 26.4), and `[oidc.launch]` names
//! FerroTASK's `[auth] public_url` as `audience`, the `aud` of every
//! launch and the one `iss` an EHR launch is taken from (section 12).

pub mod error;
pub mod settings;

use std::collections::BTreeMap;

use ferrohealth_config::loader::{Loaded, Loader};
use ferrohealth_config::units::Duration;
use ferrohealth_server::cli::ConfigArgs;
use ferrohealth_server::section::TlsSection;
use ferrohealth_session::config::oidc::OidcSection;
use ferrohealth_session::config::session::SessionSection;
use ferrohealth_telemetry::section::TelemetrySection;
use serde::{Deserialize, Serialize};

use crate::config::error::Error;
use crate::config::settings::Settings;

/// The prefix of every environment override and of
/// `FERROTASK_CONSOLE_CONFIG`.
pub const PREFIX: &str = "FERROTASK_CONSOLE";

impl Config {
    /// The loader of the console's configuration, with `RUST_LOG` as the
    /// alias of `telemetry.filter`.
    fn loader() -> Result<Loader, Error> {
        Ok(Loader::new(PREFIX)?.alias("RUST_LOG", "telemetry.filter"))
    }

    /// Reads and resolves the configuration of the running process: the
    /// file `args` names (or `FERROTASK_CONSOLE_CONFIG` does), the
    /// environment, and the `--set` pairs of `args`, last.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Load`] with every refusal of the loader, and the
    /// refusals of [`Config::resolve`].
    pub fn resolved(args: &ConfigArgs) -> Result<(Loaded<Self>, Settings), Error> {
        let loaded: Loaded<Self> = Self::loader()?.load_with(args.config.as_deref(), &args.sets)?;
        let settings = loaded.settings().resolve()?;
        Ok((loaded, settings))
    }

    /// Reads `text` as the configuration file with `environment` applied
    /// over it, for a test that states both.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Load`] with every refusal of the loader.
    pub fn from_sources(
        text: Option<&str>,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, Error> {
        let (config, _) = Self::loader()?
            .load_sources::<Self>(text, None, environment)?
            .into_parts();
        Ok(config)
    }
}

/// The configuration tree as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// `[server]`: where the console listens and the language a page falls
    /// back to.
    pub server: Server,
    /// `[ferrotask]`: the FerroTASK server the console is a client of.
    pub ferrotask: Ferrotask,
    /// `[session]`: the store and the lifetimes of the sign-in sessions.
    pub session: SessionSection,
    /// `[telemetry]`: the console log of `ferrohealth-telemetry`.
    pub telemetry: TelemetrySection,
    /// `[oidc]`: the authorisation server operators sign in at; without it
    /// the console offers no sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc: Option<OidcSection>,
}

/// `[server]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    /// The socket address the console listens on.
    pub listen: String,
    /// The BCP 47 tag of the locale a page renders in when the request's
    /// `Accept-Language` names no language the console's catalog holds.
    pub locale: String,
    /// The certificate and key the listener serves TLS with; unset, the
    /// console serves plain HTTP.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsSection>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            listen: String::from("127.0.0.1:3000"),
            locale: String::from("en"),
            tls: None,
        }
    }
}

/// `[ferrotask]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ferrotask {
    /// The root of the FerroTASK server, under which it serves the REST API
    /// and the operator API.
    pub base_url: String,
    /// How long one call to the server may take.
    pub timeout: Duration,
}

impl Default for Ferrotask {
    fn default() -> Self {
        Self {
            base_url: String::from("http://127.0.0.1:8080/"),
            timeout: Duration::from_secs(30),
        }
    }
}
