// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Why a configuration is refused.
//!
//! Every variant names the key that carries the fault and never the value,
//! so a refusal on standard error or in a log shows no secret. No
//! specification governs this: our own design.

/// A configuration that does not load.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file, the environment or a `--set` pair does not read as the
    /// configuration tree: a file that cannot be read, bad TOML, an unknown
    /// key, or a value of the wrong type.
    #[error(transparent)]
    Load(#[from] ferrohealth_config::error::ConfigError),
    /// A secret is set twice, or its `_file` sibling cannot be read or is
    /// empty.
    #[error(transparent)]
    Secret(#[from] ferrohealth_secret::file::SecretError),
    /// A secret is set under its key while `profile = "production"`.
    #[error("{key} is set inline, which profile = \"production\" refuses; set {key}_file")]
    InlineSecret {
        /// The key of the secret.
        key: String,
    },
    /// A key the job needs is not set.
    #[error("{key} is not set")]
    Missing {
        /// The key.
        key: String,
    },
    /// The discovery document can describe no one issuer: several are
    /// trusted and none is named, or the one named has no metadata.
    #[error("auth.described_issuer is refused")]
    DescribedIssuer {
        /// Why, naming the issuers.
        #[source]
        source: Box<ferrohealth_smart::resource::described::DescribeError>,
    },
    /// A value is outside the rule its key has.
    #[error("{key} is refused: {rule}")]
    Value {
        /// The key.
        key: String,
        /// The rule the value breaks.
        rule: &'static str,
    },
    /// A journal key that does not read or does not unlock.
    #[error("{key} is refused: {rule}")]
    JournalKey {
        /// The key.
        key: String,
        /// The rule the value breaks.
        rule: &'static str,
        /// Why the key does not read or unlock; it carries no key material
        /// and no password.
        #[source]
        source: Box<ferrohealth_openpgp_pq::error::Error>,
    },
    /// The journal certificates of the three roles do not read.
    #[error("keys.journal_certificates_file is refused")]
    JournalCertificates(#[source] crate::config::keys::CertificatesError),
    /// A database URL that does not verify the server over TLS.
    #[error("{key} is refused")]
    Transport {
        /// The key.
        key: String,
        /// The store's transport refusal, naming the key and the `sslmode`.
        #[source]
        source: ferrotask_store::transport::TransportError,
    },
    /// A published-head sink's TLS table that does not read or build.
    #[error("{key} is refused: the TLS client does not build")]
    SinkTls {
        /// The key.
        key: String,
        /// Why, naming the key and never the material.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A published-head sink its client refuses.
    #[error("{key} is refused")]
    Sink {
        /// The key.
        key: String,
        /// Why the sink refuses its configuration.
        #[source]
        source: ferrotask_store::sink::SinkError,
    },
    /// An anchor key or anchor certificate that does not read or does not
    /// unlock.
    #[error("{key} is refused: {rule}")]
    AnchorKey {
        /// The key.
        key: String,
        /// The rule the value breaks.
        rule: &'static str,
        /// Why the key does not read or unlock; it carries no key material
        /// and no password.
        #[source]
        source: Box<ferrohealth_openpgp_pq::error::Error>,
    },
    /// A lookup key or key-encryption key that is refused: not 256 bits, no
    /// id, or an id used twice.
    #[error("{key} is refused")]
    SymmetricKey {
        /// The key.
        key: String,
        /// Why; it names the key id, never the material.
        #[source]
        source: ferrotask_store::seal::SealError,
    },
    /// The `[auth]` section that `ferrohealth-smart` refuses.
    #[error("auth is refused")]
    Auth {
        /// Why, naming the key and never a secret.
        #[source]
        source: Box<ferrohealth_smart::config::ConfigError>,
    },
    /// The `[credentials.onward]` table that `ferrohealth-smart` refuses.
    #[error("credentials.onward is refused")]
    Onward {
        /// Why, naming the key and never a secret.
        #[source]
        source: Box<ferrohealth_smart::config::ConfigError>,
    },
    /// The `[audit]` category map that `ehds-logging` refuses.
    #[error("audit.categories is refused")]
    Categories {
        /// Every defect, naming the key and never a value.
        #[source]
        source: Box<ehds_logging::map::MapErrors>,
    },
    /// A key is set that needs another key set beside it.
    #[error("{key} is set, which needs {needs}")]
    Needs {
        /// The key that is set.
        key: String,
        /// The key it needs.
        needs: String,
    },
    /// A CDR client's TLS table whose roots or client identity do not read
    /// or do not build.
    #[error("{key} is refused: the TLS client does not build")]
    Tls {
        /// The key.
        key: String,
        /// Why, naming the key and never the material.
        #[source]
        source: Box<ferrohealth_server::tls_client::TlsClientError>,
    },
    /// A CDR client's `oauth` table that `ferrohealth-smart` refuses.
    #[error("{key} is refused")]
    Oauth {
        /// The key.
        key: String,
        /// Why, naming the key and never a secret.
        #[source]
        source: Box<ferrohealth_smart::config::ConfigError>,
    },
}
