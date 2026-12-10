// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[journal]` section: where the published-head sink lives
//! (`docs/architecture.md` sections 8.5 and 25.11).
//!
//! The sink is bootstrap: a restore checks the store against it, so it
//! cannot live in the store it checks. `[journal.sink]` names a directory
//! on a file system that enforces append-only (`kind = "file"`) or an S3
//! bucket with object lock in compliance mode (`kind = "object_lock"`),
//! reached over TLS 1.3 with the server verified. No specification governs
//! this: our own design.

use std::path::PathBuf;

use ferrohealth_secret::file::require_secret;
use ferrohealth_secret::secret::Secret;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::sink::object_lock::{ObjectLockConfig, ObjectLockSink};
use serde::{Deserialize, Serialize};

use crate::config::Profile;
use crate::config::error::Error;

/// The `[journal]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct JournalSection {
    /// The published-head sink.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sink: Option<SinkSection>,
}

/// The `[journal.sink]` table as written.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SinkSection {
    /// A directory on a file system that enforces append-only.
    File {
        /// The directory, which must exist.
        directory: PathBuf,
    },
    /// An S3 bucket with object lock in compliance mode.
    ObjectLock(ObjectLockSection),
}

/// The `[journal.sink]` table of an object-lock sink.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectLockSection {
    /// The `https` endpoint of the S3 API.
    pub endpoint: String,
    /// The bucket, created with object lock enabled.
    pub bucket: String,
    /// The key prefix of the sink's objects.
    pub prefix: String,
    /// The signing region.
    pub region: String,
    /// The access key id.
    pub access_key_id: String,
    /// The secret access key; refused under production, where
    /// `secret_access_key_file` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_access_key: Option<Secret>,
    /// The file holding the secret access key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_access_key_file: Option<PathBuf>,
    /// The PEM certificate authority of the endpoint, in place of the
    /// platform's roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<PathBuf>,
}

/// The `[journal]` section, resolved.
#[derive(Debug, Default)]
pub struct JournalSettings {
    /// The published-head sink, when one is configured.
    pub sink: Option<Sink>,
}

impl JournalSection {
    /// Resolves the section under `profile`, reading its secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for a file sink's directory that is not a
    /// directory, an endpoint that is no URL or a certificate file that does
    /// not read, [`Error::InlineSecret`] for
    /// a secret access key set inline under production, [`Error::Secret`]
    /// for a secret file that does not read, and
    /// [`Error::Sink`] for an object-lock sink its client refuses.
    pub fn resolve(&self, profile: Profile) -> Result<JournalSettings, Error> {
        let sink = match &self.sink {
            None => None,
            Some(SinkSection::File { directory }) => {
                if !directory.is_dir() {
                    return Err(Error::Value {
                        key: "journal.sink.directory".to_owned(),
                        rule: "it must name an existing directory",
                    });
                }
                Some(Sink::File(FileSink::new(directory)))
            }
            Some(SinkSection::ObjectLock(section)) => {
                Some(Sink::ObjectLock(Box::new(object_lock(section, profile)?)))
            }
        };
        Ok(JournalSettings { sink })
    }
}

/// Builds the object-lock sink `section` names.
fn object_lock(section: &ObjectLockSection, profile: Profile) -> Result<ObjectLockSink, Error> {
    let key = "journal.sink.secret_access_key";
    if section.secret_access_key.is_some()
        && section.secret_access_key_file.is_none()
        && profile == Profile::Production
    {
        return Err(Error::InlineSecret {
            key: key.to_owned(),
        });
    }
    let secret_access_key: Secret = require_secret(
        key,
        section.secret_access_key.clone(),
        section.secret_access_key_file.as_deref(),
    )?;
    let endpoint = section
        .endpoint
        .parse()
        .map_err(|_not_a_url| Error::Value {
            key: "journal.sink.endpoint".to_owned(),
            rule: "it must be an https URL",
        })?;
    let root_certificate = section
        .ca_file
        .as_deref()
        .map(|path| {
            std::fs::read(path).map_err(|_unreadable| Error::Value {
                key: "journal.sink.ca_file".to_owned(),
                rule: "it must name a readable PEM certificate",
            })
        })
        .transpose()?;
    ObjectLockSink::new(ObjectLockConfig {
        endpoint,
        bucket: section.bucket.clone(),
        prefix: section.prefix.clone(),
        region: section.region.clone(),
        access_key_id: section.access_key_id.clone(),
        secret_access_key,
        root_certificate,
    })
    .map_err(|source| Error::Sink {
        key: "journal.sink".to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::config::Config;
    use crate::config::error::Error;

    fn resolve(text: &str) -> Result<(), Error> {
        Config::from_sources(Some(text), &BTreeMap::new())?
            .journal
            .resolve(crate::config::Profile::Development)
            .map(|_| ())
    }

    #[test]
    fn a_file_sink_names_an_existing_directory() {
        let directory = tempfile::tempdir().unwrap();
        resolve(&format!(
            "[journal.sink]\nkind = \"file\"\ndirectory = \"{}\"\n",
            directory.path().display()
        ))
        .unwrap();
        let error =
            resolve("[journal.sink]\nkind = \"file\"\ndirectory = \"/no/such/dir\"\n").unwrap_err();
        assert!(
            matches!(error, Error::Value { ref key, .. } if key == "journal.sink.directory"),
            "a missing directory is refused: {error:?}"
        );
    }

    #[test]
    fn an_object_lock_sink_is_reached_over_https_with_a_file_secret_in_production() {
        let sink = "[journal.sink]\nkind = \"object_lock\"\nendpoint = \"http://s3.invalid/\"\n\
                    bucket = \"sink\"\nprefix = \"heads\"\nregion = \"eu-west-1\"\n\
                    access_key_id = \"id\"\nsecret_access_key = \"secret\"\n";
        let error = resolve(sink).unwrap_err();
        assert!(
            matches!(error, Error::Sink { .. }),
            "plain HTTP is refused: {error:?}"
        );
        let production =
            Config::from_sources(Some(&sink.replace("http://", "https://")), &BTreeMap::new())
                .unwrap()
                .journal
                .resolve(crate::config::Profile::Production)
                .unwrap_err();
        assert!(
            matches!(production, Error::InlineSecret { .. }),
            "production takes the secret from its file: {production:?}"
        );
        resolve(&sink.replace("http://", "https://")).unwrap();
    }

    #[test]
    fn an_unknown_sink_kind_or_key_is_refused() {
        assert!(resolve("[journal.sink]\nkind = \"database\"\n").is_err());
        assert!(
            resolve("[journal.sink]\nkind = \"file\"\ndirectory = \"/\"\ndelete = true\n").is_err()
        );
    }
}
