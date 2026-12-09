// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How the store reaches PostgreSQL: TLS 1.3 with the server verified, on
//! every connection and in every configuration.
//!
//! A URL is accepted only with `sslmode=verify-full`, which makes the client
//! verify the server's certificate chain and its host name
//! (<https://www.postgresql.org/docs/current/libpq-ssl.html>, table 32.1),
//! whatever the host, so no loopback or socket exception exists. The client
//! library negotiates the TLS version itself, so each new session is asked
//! for the version it runs over (`pg_stat_ssl`,
//! <https://www.postgresql.org/docs/current/monitoring-stats.html>) and
//! refused unless it is TLS 1.3. No specification governs this: our own
//! design, the family's transport rule.

use std::str::FromStr as _;

use ferrohealth_secret::secret_url::SecretUrl;
use sqlx::postgres::{PgConnectOptions, PgSslMode};

/// The only TLS version a session may run over, as `pg_stat_ssl` names it.
pub const TLS_VERSION: &str = "TLSv1.3";

/// A connection URL the store refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The URL is not one the PostgreSQL driver reads. The driver's own
    /// message may quote the URL, password included, so it is not kept.
    #[error("the database URL is not one the PostgreSQL driver reads")]
    Unreadable,
    /// The URL's `sslmode` does not verify the server's certificate and host
    /// name.
    #[error(
        "the database URL has sslmode={mode}; the store connects only with sslmode=verify-full"
    )]
    Unverified {
        /// The `sslmode` the URL names, or `prefer`, the driver's default.
        mode: &'static str,
    },
}

/// A session the server reports as running over anything but TLS 1.3.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SessionRefusal {
    /// The server reports no TLS on the session.
    #[error("the database session runs without TLS")]
    Plaintext,
    /// The server reports a TLS version other than TLS 1.3.
    #[error("the database session runs over {version}; the store requires TLSv1.3")]
    Version {
        /// The version the server reports.
        version: String,
    },
}

/// The connection options of one database role, verified to require TLS
/// with the server's certificate and host name checked.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    connect: PgConnectOptions,
}

impl StoreOptions {
    /// Reads `url`, refusing every `sslmode` but `verify-full`.
    ///
    /// The authority the server's certificate chains to is the URL's
    /// `sslrootcert`, or the platform's root set without one.
    ///
    /// # Errors
    ///
    /// [`TransportError::Unreadable`] when the driver cannot read `url`, and
    /// [`TransportError::Unverified`] when its `sslmode` is anything but
    /// `verify-full`, the driver's default `prefer` included.
    pub fn from_url(url: &SecretUrl) -> Result<Self, TransportError> {
        // TODO(#179): judge the URL through ferrohealth-config's strict rule once FerroSYS#623 ships.
        // NOTE: the driver's parse error may quote the URL, password included, so it is dropped.
        let connect = PgConnectOptions::from_str(url.expose())
            .map_err(|_unreadable| TransportError::Unreadable)?;
        match connect.get_ssl_mode() {
            PgSslMode::VerifyFull => Ok(Self { connect }),
            other => Err(TransportError::Unverified {
                mode: spelled(other),
            }),
        }
    }

    /// Sets the PEM certificate of the authority the server's certificate
    /// must chain to, in place of the URL's `sslrootcert`.
    #[must_use]
    pub fn with_root_certificate(self, pem: Vec<u8>) -> Self {
        Self {
            connect: self.connect.ssl_root_cert_from_pem(pem),
        }
    }

    /// Returns the driver's connection options.
    pub(crate) fn connect(&self) -> &PgConnectOptions {
        &self.connect
    }
}

/// Judges what the server reports for a session: whether it runs over TLS,
/// and over which version.
///
/// # Errors
///
/// [`SessionRefusal::Plaintext`] when `ssl` is false, and
/// [`SessionRefusal::Version`] when `version` is anything but TLS 1.3.
pub fn judge_session(ssl: bool, version: Option<&str>) -> Result<(), SessionRefusal> {
    if !ssl {
        return Err(SessionRefusal::Plaintext);
    }
    match version {
        Some(TLS_VERSION) => Ok(()),
        other => Err(SessionRefusal::Version {
            version: other.unwrap_or("an unreported version").to_owned(),
        }),
    }
}

/// The `sslmode` as libpq spells it.
fn spelled(mode: PgSslMode) -> &'static str {
    match mode {
        PgSslMode::Disable => "disable",
        PgSslMode::Allow => "allow",
        PgSslMode::Prefer => "prefer",
        PgSslMode::Require => "require",
        PgSslMode::VerifyCa => "verify-ca",
        PgSslMode::VerifyFull => "verify-full",
    }
}

#[cfg(test)]
mod tests {
    use ferrohealth_secret::secret_url::SecretUrl;

    use super::{SessionRefusal, StoreOptions, TransportError, judge_session};

    fn options(url: &str) -> Result<StoreOptions, TransportError> {
        StoreOptions::from_url(&SecretUrl::new(url))
    }

    #[test]
    fn verify_full_is_accepted() {
        assert!(options("postgres://app:pw@db.example/ferrotask?sslmode=verify-full").is_ok());
    }

    #[test]
    fn every_other_mode_is_refused_loopback_included() {
        for (query, mode) in [
            ("?sslmode=disable", "disable"),
            ("?sslmode=allow", "allow"),
            ("?sslmode=prefer", "prefer"),
            ("?sslmode=require", "require"),
            ("?sslmode=verify-ca", "verify-ca"),
            ("", "prefer"),
        ] {
            for host in ["db.example", "localhost", "127.0.0.1"] {
                let url = format!("postgres://app:pw@{host}/ferrotask{query}");
                assert_eq!(
                    Err(TransportError::Unverified { mode }),
                    options(&url).map(|_| ()),
                    "{url} is refused"
                );
            }
        }
    }

    #[test]
    fn an_unreadable_url_is_refused_without_quoting_it() {
        let refused = options("postgres://app:secret@db.example:notaport/x").map(|_| ());
        assert_eq!(Err(TransportError::Unreadable), refused);
        let message = TransportError::Unreadable.to_string();
        assert!(
            !message.contains("secret"),
            "the message quotes no password"
        );
    }

    #[test]
    fn only_a_tls_1_3_session_passes() {
        assert_eq!(Ok(()), judge_session(true, Some("TLSv1.3")));
        assert_eq!(Err(SessionRefusal::Plaintext), judge_session(false, None));
        assert_eq!(
            Err(SessionRefusal::Version {
                version: "TLSv1.2".to_owned()
            }),
            judge_session(true, Some("TLSv1.2"))
        );
        assert_eq!(
            Err(SessionRefusal::Version {
                version: "an unreported version".to_owned()
            }),
            judge_session(true, None)
        );
    }
}
