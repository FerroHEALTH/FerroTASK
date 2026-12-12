// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The configuration tree, read by `ferrohealth-config`.
//!
//! The defaults, one TOML file, the environment overrides and the `--set`
//! arguments make one typed [`Config`], which [`Config::resolve`] turns into
//! the [`Settings`] the run path holds. The file is the one `--config` or
//! `FERROTASK_CONFIG` names, every key can be overridden by
//! `FERROTASK__<SECTION>__<KEY>` and by `--set key=value`, and `RUST_LOG`
//! sets `telemetry.filter`. Every table refuses an unknown key, every default
//! lives inline in its own `Default` impl, and every secret is read from its
//! key or its `<key>_file` sibling. No specification governs the
//! configuration: our own design, in the family's shape.

pub mod auth;
pub mod credentials;
pub mod error;
pub mod journal;
pub mod keys;
pub mod store;

use std::collections::BTreeMap;

use ferrohealth_config::loader::{Loaded, Loader};
use ferrohealth_server::cli::ConfigArgs;
use ferrohealth_server::section::ServerSection;
use ferrohealth_telemetry::section::TelemetrySection;
use ferrohealth_usage_report::section::UsageReportSection;
use serde::{Deserialize, Serialize};

use crate::config::auth::{AuthSection, AuthSettings};
use crate::config::credentials::{CredentialsSection, CredentialsSettings};
use crate::config::error::Error;
use crate::config::journal::{JournalSection, JournalSettings};
use crate::config::keys::{KeySettings, KeysSection};
use crate::config::store::{StoreSection, StoreSettings};

/// The prefix of every environment override and of `FERROTASK_CONFIG`.
pub const PREFIX: &str = "FERROTASK";

/// Returns the loader of the server's configuration: the `FERROTASK`
/// namespace, with `RUST_LOG` as the alias of `telemetry.filter`.
///
/// # Errors
///
/// Returns [`Error::Load`] when the namespace is refused, which it never is
/// for [`PREFIX`].
pub fn loader() -> Result<Loader, Error> {
    Ok(Loader::new(PREFIX)?.alias("RUST_LOG", "telemetry.filter"))
}

/// The deployment profile.
///
/// `production` is the default and refuses a secret set inline under its
/// own key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    /// A deployment that reaches patient data.
    #[default]
    Production,
    /// A run on a developer's machine.
    Development,
}

/// The whole configuration tree, as the file and the environment state it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The deployment profile.
    pub profile: Profile,
    /// The HTTP surface (`[server]`), with its TLS (`[server.tls]`).
    pub server: ServerSection,
    /// The console, the request log and the OTLP export (`[telemetry]`).
    pub telemetry: TelemetrySection,
    /// The execution store (`[store]`).
    pub store: StoreSection,
    /// The published-head sink (`[journal]`).
    pub journal: JournalSection,
    /// Every key source (`[keys]`).
    pub keys: KeysSection,
    /// The client credentials presented to other services (`[credentials]`).
    pub credentials: CredentialsSection,
    /// The resource server and the administrator claim (`[auth]`).
    pub auth: AuthSection,
    /// The FerroPULSE installation report (`[usage_report]`).
    pub usage_report: UsageReportSection,
}

/// Every section, resolved: values checked and secret files read, so a
/// fault refuses the start before anything is bound.
#[derive(Debug)]
pub struct Settings {
    /// The deployment profile.
    pub profile: Profile,
    /// The HTTP surface.
    pub server: ServerSection,
    /// The console, the request log and the OTLP export.
    pub telemetry: TelemetrySection,
    /// The execution store.
    pub store: StoreSettings,
    /// The published-head sink.
    pub journal: JournalSettings,
    /// The keys.
    pub keys: KeySettings,
    /// The client credentials.
    pub credentials: CredentialsSettings,
    /// The resource server and the administrator claim.
    pub auth: AuthSettings,
    /// The FerroPULSE installation report.
    pub usage_report: UsageReportSection,
}

impl Config {
    /// Reads the configuration of the running process: the file `args`
    /// names (or `FERROTASK_CONFIG` does), the environment, and the `--set`
    /// pairs of `args`, last.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Load`] with every refusal of the loader.
    pub fn load(args: &ConfigArgs) -> Result<Loaded<Self>, Error> {
        Ok(loader()?.load_with(args.config.as_deref(), &args.sets)?)
    }

    /// Reads `text` as the configuration file and applies `environment`
    /// over it, for a test that states both.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Load`] with every refusal of the loader.
    pub fn from_sources(
        text: Option<&str>,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, Error> {
        let loaded = loader()?.load_sources::<Self>(text, None, environment)?;
        Ok(loaded.into_parts().0)
    }

    /// Resolves every section.
    ///
    /// # Errors
    ///
    /// Returns every [`Error`] of [`StoreSection::resolve`],
    /// [`JournalSection::resolve`], [`KeysSection::resolve`] and
    /// [`CredentialsSection::resolve`] and [`AuthSection::resolve`].
    pub fn resolve(&self) -> Result<Settings, Error> {
        Ok(Settings {
            profile: self.profile,
            server: self.server.clone(),
            telemetry: self.telemetry.clone(),
            store: self.store.resolve(self.profile)?,
            journal: self.journal.resolve(self.profile)?,
            keys: self.keys.resolve(self.profile)?,
            credentials: self.credentials.resolve()?,
            auth: self.auth.resolve()?,
            usage_report: self.usage_report.clone(),
        })
    }
}
