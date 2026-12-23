// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Why the console's file was refused, by the key it names.

/// A refusal of the console's file or of its start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The loader refused the file or an override.
    #[error("the configuration could not be read: {0}")]
    Load(#[source] Box<ferrohealth_config::error::ConfigError>),
    /// `ferrohealth-session` refused `[oidc]` or `[session]`.
    #[error("the sign-in configuration is refused: {0}")]
    Session(#[source] Box<ferrohealth_session::config::ConfigError>),
    /// A URL that does not parse.
    #[error("`{key}` is not a URL")]
    Url {
        /// The key.
        key: &'static str,
        /// The parser's refusal.
        #[source]
        source: url::ParseError,
    },
    /// A URL of the wrong shape.
    #[error("`{key}` {reason}")]
    UrlShape {
        /// The key.
        key: &'static str,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A duration that must not be zero.
    #[error("`{key}` must be more than zero")]
    Zero {
        /// The key.
        key: &'static str,
    },
    /// A time zone the bundled IANA database does not hold.
    #[error("`site.time_zone` names no time zone of the IANA database")]
    TimeZone,
    /// The framework refused the app or its `APP_*`, `SERVER_*` or `LOG_*`
    /// variables.
    #[error("the console could not be built: {0}")]
    App(#[source] Box<laravel::foundation::StartupError>),
    /// The log could not start.
    #[error("the console has no log")]
    Log(#[source] crate::log::LogError),
    /// The client of the FerroTASK server could not be built.
    #[error("the client of the FerroTASK server could not be built")]
    Client(#[source] crate::ferrotask::CallError),
    /// `[oidc]` asks for what the console never holds, or omits what it needs.
    #[error("`{key}` {reason}")]
    Launch {
        /// The key.
        key: &'static str,
        /// What the key requires.
        reason: &'static str,
    },
    /// The OpenID Provider could not be read at start.
    #[error("the OpenID Provider could not be read")]
    Provider(#[source] Box<ferrohealth_session::config::ConfigError>),
    /// The runtime the provider is read on could not start.
    #[error("the start-up runtime could not be built")]
    Runtime(#[source] std::io::Error),
}

impl From<ferrohealth_config::error::ConfigError> for Error {
    fn from(error: ferrohealth_config::error::ConfigError) -> Self {
        Self::Load(Box::new(error))
    }
}

impl From<ferrohealth_session::config::ConfigError> for Error {
    fn from(error: ferrohealth_session::config::ConfigError) -> Self {
        Self::Session(Box::new(error))
    }
}
