// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[store]` section: the application role's connection, the schema
//! owner's connection `migrate` alone uses, the retention role's connection
//! `retention run` alone uses, and the pool size.
//!
//! `serve` connects as the application role and never as the schema owner
//! (`docs/architecture.md` section 8.5); only `migrate` reads the owner's
//! URL. Both URLs are held to the store's transport rule, TLS 1.3 with the
//! server verified. No specification governs this: our own design.

use std::path::{Path, PathBuf};

use ferrohealth_secret::file::read_secret;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::transport::StoreOptions;
use serde::{Deserialize, Serialize};

use crate::config::Profile;
use crate::config::error::Error;

/// The `[store]` section as written.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoreSection {
    /// The application role's connection URL; refused under production,
    /// where `url_file` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<SecretUrl>,
    /// The file holding the application role's connection URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url_file: Option<PathBuf>,
    /// The schema owner's connection URL, which only `migrate` uses;
    /// refused under production, where `owner_url_file` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_url: Option<SecretUrl>,
    /// The file holding the schema owner's connection URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_url_file: Option<PathBuf>,
    /// The retention role's connection URL, which only `retention run`
    /// uses; refused under production, where `retention_url_file` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention_url: Option<SecretUrl>,
    /// The file holding the retention role's connection URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention_url_file: Option<PathBuf>,
    /// The signer role's connection URL, which only `anchor sign` and
    /// `verify` use;
    /// refused under production, where `signer_url_file` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer_url: Option<SecretUrl>,
    /// The file holding the signer role's connection URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer_url_file: Option<PathBuf>,
    /// The privacy role's connection URL, which only `erasure run` uses;
    /// refused under production, where `privacy_url_file` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy_url: Option<SecretUrl>,
    /// The file holding the privacy role's connection URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy_url_file: Option<PathBuf>,
    /// The most sessions the application role's pool holds.
    pub pool_size: u32,
}

impl Default for StoreSection {
    fn default() -> Self {
        Self {
            url: None,
            url_file: None,
            owner_url: None,
            owner_url_file: None,
            retention_url: None,
            retention_url_file: None,
            signer_url: None,
            signer_url_file: None,
            privacy_url: None,
            privacy_url_file: None,
            pool_size: 10,
        }
    }
}

/// The `[store]` section, resolved, with its secrets read and its URLs held
/// to the transport rule.
#[derive(Debug, Clone)]
pub struct StoreSettings {
    /// The application role's connection.
    pub application: StoreOptions,
    /// The schema owner's connection, when it is configured.
    pub owner: Option<StoreOptions>,
    /// The retention role's connection, when it is configured.
    pub retention: Option<StoreOptions>,
    /// The privacy role's connection, when it is configured.
    pub privacy: Option<StoreOptions>,
    /// The signer role's connection, when it is configured.
    pub signer: Option<StoreOptions>,
    /// The most sessions the application role's pool holds.
    pub pool_size: u32,
}

impl StoreSection {
    /// Resolves the section under `profile`, reading every secret file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Missing`] for an unset application URL,
    /// [`Error::InlineSecret`] for a URL set inline under production,
    /// [`Error::Secret`] for a secret set twice or a file that does not
    /// read, [`Error::Transport`] for a URL that does not verify the server,
    /// and [`Error::Value`] for a pool of 0.
    pub fn resolve(&self, profile: Profile) -> Result<StoreSettings, Error> {
        let application = options(
            "store.url",
            self.url.clone(),
            self.url_file.as_deref(),
            profile,
        )?
        .ok_or_else(|| Error::Missing {
            key: String::from("store.url"),
        })?;
        let owner = options(
            "store.owner_url",
            self.owner_url.clone(),
            self.owner_url_file.as_deref(),
            profile,
        )?;
        let retention = options(
            "store.retention_url",
            self.retention_url.clone(),
            self.retention_url_file.as_deref(),
            profile,
        )?;
        let signer = options(
            "store.signer_url",
            self.signer_url.clone(),
            self.signer_url_file.as_deref(),
            profile,
        )?;
        let privacy = options(
            "store.privacy_url",
            self.privacy_url.clone(),
            self.privacy_url_file.as_deref(),
            profile,
        )?;
        if self.pool_size == 0 {
            return Err(Error::Value {
                key: String::from("store.pool_size"),
                rule: "it must be above 0",
            });
        }
        Ok(StoreSettings {
            application,
            owner,
            retention,
            signer,
            privacy,
            pool_size: self.pool_size,
        })
    }
}

/// Reads the URL set under `key` or in its `<key>_file` sibling and holds it
/// to the transport rule, or `None` when neither is set.
fn options(
    key: &str,
    inline: Option<SecretUrl>,
    file: Option<&Path>,
    profile: Profile,
) -> Result<Option<StoreOptions>, Error> {
    // NOTE: no specification governs this: our own design; a production secret never sits in the file or the environment.
    if inline.is_some() && file.is_none() && profile == Profile::Production {
        return Err(Error::InlineSecret {
            key: key.to_owned(),
        });
    }
    read_secret(key, inline, file)?
        .map(|url: SecretUrl| {
            StoreOptions::from_url(key, &url).map_err(|source| Error::Transport {
                key: key.to_owned(),
                source,
            })
        })
        .transpose()
}
