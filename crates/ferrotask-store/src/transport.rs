// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How the store reaches PostgreSQL: TLS 1.3 with the server verified, on
//! every connection and in every configuration.
//!
//! A URL is judged by `ferrohealth-config`'s strict transport rule, which
//! passes it only with `sslmode=verify-full`, whatever the host, so no
//! loopback or socket exception exists
//! (<https://www.postgresql.org/docs/current/libpq-ssl.html>, table 32.1).
//! The client library negotiates the TLS version itself, so each new session
//! is asked for the version it runs over (`pg_stat_ssl`,
//! <https://www.postgresql.org/docs/current/monitoring-stats.html>) and
//! refused unless it is TLS 1.3. No specification governs this: our own
//! design, the family's transport rule.

use std::str::FromStr as _;

use ferrohealth_config::libpq;
use ferrohealth_secret::secret_url::SecretUrl;
use sqlx::postgres::PgConnectOptions;

/// The only TLS version a session may run over, as `pg_stat_ssl` names it.
pub const TLS_VERSION: &str = "TLSv1.3";

/// A connection URL the store refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The transport rule refuses the URL: it names an `sslmode` other than
    /// `verify-full`, or libpq would not read it.
    #[error("the database URL fails the transport rule")]
    Refused(#[from] libpq::TransportError),
    /// The URL passes the transport rule but is not one the PostgreSQL
    /// driver reads. The driver's own message may quote the URL, password
    /// included, so it is not kept.
    #[error("the database URL is not one the PostgreSQL driver reads")]
    Unreadable,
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
    /// Reads the URL configured under `key`, refusing every `sslmode` but
    /// `verify-full`.
    ///
    /// The authority the server's certificate chains to is the URL's
    /// `sslrootcert`, or the platform's root set without one.
    ///
    /// # Errors
    ///
    /// [`TransportError::Refused`] when `ferrohealth-config`'s strict rule
    /// refuses `url`, naming `key` and the `sslmode`, and
    /// [`TransportError::Unreadable`] when the driver cannot read it.
    pub fn from_url(key: &str, url: &SecretUrl) -> Result<Self, TransportError> {
        libpq::judge_transport_strict(key, url)?;
        // NOTE: the driver's parse error may quote the URL, password included, so it is dropped.
        let connect = PgConnectOptions::from_str(url.expose())
            .map_err(|_unreadable| TransportError::Unreadable)?;
        Ok(Self { connect })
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

#[cfg(test)]
mod tests {
    use ferrohealth_config::libpq::{self, SslMode};
    use ferrohealth_secret::secret_url::SecretUrl;

    use super::{SessionRefusal, StoreOptions, TransportError, judge_session};

    const KEY: &str = "store.url";

    fn options(url: &str) -> Result<StoreOptions, TransportError> {
        StoreOptions::from_url(KEY, &SecretUrl::new(url))
    }

    #[test]
    fn verify_full_is_accepted() {
        assert!(options("postgres://app:pw@db.example/ferrotask?sslmode=verify-full").is_ok());
    }

    #[test]
    fn every_other_mode_is_refused_loopback_included() {
        for (query, mode) in [
            ("?sslmode=disable", Some(SslMode::Disable)),
            ("?sslmode=allow", Some(SslMode::Allow)),
            ("?sslmode=prefer", Some(SslMode::Prefer)),
            ("?sslmode=require", Some(SslMode::Require)),
            ("?sslmode=verify-ca", Some(SslMode::VerifyCa)),
            ("", None),
        ] {
            for host in ["db.example", "localhost", "127.0.0.1", "[::1]"] {
                let url = format!("postgres://app:pw@{host}/ferrotask{query}");
                assert_eq!(
                    Err(TransportError::Refused(
                        libpq::TransportError::NotVerifyFull {
                            key: KEY.to_owned(),
                            mode,
                        }
                    )),
                    options(&url).map(|_| ()),
                    "{url} is refused"
                );
            }
        }
    }

    #[test]
    fn a_unix_socket_is_held_to_verify_full() {
        let refused =
            options("postgres://app:pw@%2Fvar%2Frun%2Fpostgresql/ferrotask?sslmode=require");
        assert_eq!(
            Err(TransportError::Refused(
                libpq::TransportError::NotVerifyFull {
                    key: KEY.to_owned(),
                    mode: Some(SslMode::Require),
                }
            )),
            refused.map(|_| ())
        );
    }

    #[test]
    fn an_unreadable_url_is_refused_without_quoting_it() {
        let refused =
            options("postgres://app:secret@db.example:notaport/x?sslmode=verify-full").map(|_| ());
        assert_eq!(Err(TransportError::Unreadable), refused);
        let message = TransportError::Unreadable.to_string();
        assert!(
            !message.contains("secret"),
            "the message quotes no password"
        );
    }

    #[test]
    fn a_url_libpq_would_not_read_is_refused_by_the_rule() {
        let refused = options("postgres://app:secret@db.example/x?sslmode=verify-everything");
        assert!(
            matches!(
                refused,
                Err(TransportError::Refused(
                    libpq::TransportError::Unreadable { .. }
                ))
            ),
            "an unknown sslmode is refused"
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
