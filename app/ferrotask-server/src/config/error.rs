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
    /// A value is outside the rule its key has.
    #[error("{key} is refused: {rule}")]
    Value {
        /// The key.
        key: String,
        /// The rule the value breaks.
        rule: &'static str,
    },
    /// A database URL that does not verify the server over TLS.
    #[error("{key} is refused")]
    Transport {
        /// The key.
        key: String,
        /// The store's transport refusal, naming the `sslmode`.
        #[source]
        source: ferrotask_store::transport::TransportError,
    },
}
