// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The clock sidecars: the instant and time zone a corpus case runs at.
//!
//! A corpus case is one test file of a vendored corpus, named by its file
//! name without the `.test.yml` suffix. Its sidecar lives in this crate's
//! conformance tree, never beside the vendored file, at
//! `conformance/<corpus>/clock/<case>.toml`:
//!
//! ```toml
//! instant = "2019-11-28T00:00:00+01:00"
//! zone = "Etc/GMT-1"
//! ```
//!
//! `instant` is an RFC 3339 date-time and `zone` an IANA time zone name,
//! read from the time zone database bundled with `jiff`, so no host setting
//! reaches a case. A numeric offset in `instant` must be the zone's offset
//! at that instant; `Z` states the instant alone. A case with no sidecar
//! runs at [`DEFAULT_INSTANT`] in [`DEFAULT_ZONE`], never at the wall clock.
//!
//! No specification governs the sidecar format: our own design
//! (`docs/architecture.md` section 14).

use std::path::{Path, PathBuf};

use ferrotask_engine::clock::{Clock, FixedClock};
use jiff::{
    Timestamp, ZonedDateTime,
    fmt::temporal::{Pieces, PiecesOffset},
    tz::TimeZone,
};

/// The instant a case with no sidecar runs at.
pub const DEFAULT_INSTANT: &str = "2020-01-01T00:00:00Z";

/// The time zone a case with no sidecar runs in.
pub const DEFAULT_ZONE: &str = "UTC";

/// The conformance tree that holds the sidecars, relative to this crate's
/// manifest.
const CONFORMANCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/conformance");

/// A vendored corpus whose cases carry sidecars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Corpus {
    /// `openEHR/gdl-guideline-models`, its `guidelines/*.test.yml` files.
    GdlGuidelineModels,
    /// The `bjornna/gdl2` test resources.
    Gdl2TestResources,
}

impl Corpus {
    /// Returns the corpus folder name, the one `docs/specs/` uses.
    #[must_use]
    pub fn folder(self) -> &'static str {
        match self {
            Self::GdlGuidelineModels => "gdl-guideline-models",
            Self::Gdl2TestResources => "gdl2-test-resources",
        }
    }

    /// Returns the folder that holds this corpus's sidecars.
    #[must_use]
    pub fn sidecar_folder(self) -> PathBuf {
        Path::new(CONFORMANCE).join(self.folder()).join("clock")
    }
}

/// A sidecar could not be read or does not name one instant.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClockError {
    /// The sidecar exists but could not be read.
    #[error("cannot read the clock sidecar at {}", path.display())]
    Read {
        /// The sidecar's path.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The sidecar is not TOML with exactly the keys `instant` and `zone`.
    #[error("the clock sidecar is not TOML with exactly the keys instant and zone")]
    Shape(#[source] toml::de::Error),
    /// `instant` is not an RFC 3339 date-time with a time and an offset.
    #[error("the sidecar instant {instant:?} is not an RFC 3339 date-time")]
    Instant {
        /// The value as written.
        instant: String,
        /// The parse error, when the parser gave one.
        #[source]
        source: Option<jiff::Error>,
    },
    /// `zone` names no zone of the bundled time zone database.
    #[error("the sidecar zone {zone:?} is no IANA time zone")]
    Zone {
        /// The value as written.
        zone: String,
        /// The lookup error.
        #[source]
        source: jiff::Error,
    },
    /// The offset written in `instant` is not the zone's offset there.
    #[error("the sidecar instant {instant:?} has an offset that {zone:?} does not have then")]
    Offset {
        /// The instant as written.
        instant: String,
        /// The zone as written.
        zone: String,
    },
}

/// The keys of a sidecar file.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidecar {
    instant: String,
    zone: String,
}

/// The fixed clock a corpus case runs at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseClock {
    now: ZonedDateTime,
}

impl CaseClock {
    /// Returns the clock of `case` in `corpus`: its sidecar's instant and
    /// zone, or the default when it has no sidecar.
    ///
    /// # Errors
    ///
    /// Returns [`ClockError`] when a sidecar exists and cannot be read or
    /// does not name one instant.
    pub fn for_case(corpus: Corpus, case: &str) -> Result<Self, ClockError> {
        let path = corpus.sidecar_folder().join(format!("{case}.toml"));
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::from_sidecar(&text),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(Self::fallback()),
            Err(source) => Err(ClockError::Read { path, source }),
        }
    }

    /// Reads a clock from the text of a sidecar file.
    ///
    /// # Errors
    ///
    /// Returns [`ClockError::Shape`] for a file that is not TOML with exactly
    /// `instant` and `zone`, [`ClockError::Instant`] for an instant that is
    /// no RFC 3339 date-time, [`ClockError::Zone`] for an unknown zone and
    /// [`ClockError::Offset`] for an offset the zone does not have then.
    pub fn from_sidecar(text: &str) -> Result<Self, ClockError> {
        let sidecar: Sidecar = toml::from_str(text).map_err(ClockError::Shape)?;
        resolve(&sidecar.instant, &sidecar.zone).map(|now| Self { now })
    }

    /// Returns the clock of a case with no sidecar: [`DEFAULT_INSTANT`] in
    /// [`DEFAULT_ZONE`].
    ///
    /// # Panics
    ///
    /// Never: the two constants resolve, which a unit test holds.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "the default instant and zone are constants a unit test resolves"
    )]
    pub fn fallback() -> Self {
        let now = resolve(DEFAULT_INSTANT, DEFAULT_ZONE)
            .expect("the default instant and zone should resolve");
        Self { now }
    }

    /// Returns the instant this clock answers.
    #[must_use]
    pub fn instant(&self) -> &ZonedDateTime {
        &self.now
    }

    /// Returns the engine clock that answers this instant.
    #[must_use]
    pub fn engine_clock(&self) -> FixedClock {
        FixedClock::new(self.now.clone())
    }
}

impl Clock for CaseClock {
    fn now(&self) -> ZonedDateTime {
        self.now.clone()
    }
}

/// Resolves a sidecar's instant and zone into one zoned instant.
fn resolve(instant: &str, zone: &str) -> Result<ZonedDateTime, ClockError> {
    let bad_instant = |source| ClockError::Instant {
        instant: instant.to_owned(),
        source,
    };
    let pieces = Pieces::parse(instant).map_err(|e| bad_instant(Some(e)))?;
    if pieces.time().is_none() || pieces.time_zone_annotation().is_some() {
        return Err(bad_instant(None));
    }
    let written = match pieces.offset() {
        Some(PiecesOffset::Numeric(offset)) => Some(offset.offset()),
        Some(PiecesOffset::Zulu) => None,
        Some(_) | None => return Err(bad_instant(None)),
    };
    let timestamp: Timestamp = instant.parse().map_err(|e| bad_instant(Some(e)))?;
    let tz = TimeZone::get(zone).map_err(|source| ClockError::Zone {
        zone: zone.to_owned(),
        source,
    })?;
    if written.is_some_and(|offset| offset != tz.to_offset(timestamp)) {
        return Err(ClockError::Offset {
            instant: instant.to_owned(),
            zone: zone.to_owned(),
        });
    }
    Ok(timestamp.to_zoned_datetime(tz))
}

#[cfg(test)]
mod tests {
    use super::{CaseClock, ClockError, DEFAULT_INSTANT, DEFAULT_ZONE};

    #[test]
    fn a_sidecar_gives_its_instant_in_its_zone() {
        let clock = CaseClock::from_sidecar(
            "instant = \"2019-11-28T00:00:00+01:00\"\nzone = \"Europe/Amsterdam\"\n",
        )
        .unwrap();
        assert_eq!(
            "2019-11-28T00:00:00+01:00[Europe/Amsterdam]",
            clock.instant().to_string(),
            "the instant keeps its zone"
        );
    }

    #[test]
    fn a_zulu_instant_takes_the_zone_offset() {
        let clock = CaseClock::from_sidecar(
            "instant = \"2019-11-27T23:00:00Z\"\nzone = \"Europe/Amsterdam\"\n",
        )
        .unwrap();
        assert_eq!(
            "2019-11-28T00:00:00+01:00[Europe/Amsterdam]",
            clock.instant().to_string(),
            "Z names the instant and the zone gives the local reading"
        );
    }

    #[test]
    fn the_default_is_the_documented_instant() {
        let clock = CaseClock::fallback();
        assert_eq!(
            format!("2020-01-01T00:00:00+00:00[{DEFAULT_ZONE}]"),
            clock.instant().to_string(),
            "a case with no sidecar runs at {DEFAULT_INSTANT}"
        );
    }

    #[test]
    fn an_offset_the_zone_does_not_have_is_refused() {
        let error = CaseClock::from_sidecar(
            "instant = \"2019-07-01T00:00:00+01:00\"\nzone = \"Europe/Amsterdam\"\n",
        )
        .unwrap_err();
        assert!(
            matches!(error, ClockError::Offset { .. }),
            "Amsterdam is on +02:00 in July: {error:?}"
        );
    }

    #[test]
    fn an_unknown_zone_is_refused() {
        let error = CaseClock::from_sidecar(
            "instant = \"2019-11-28T00:00:00Z\"\nzone = \"Mars/Olympus\"\n",
        )
        .unwrap_err();
        assert!(matches!(error, ClockError::Zone { .. }), "{error:?}");
    }

    #[test]
    fn an_instant_without_a_time_or_an_offset_is_refused() {
        for instant in [
            "2019-11-28",
            "2019-11-28T00:00:00",
            "2019-11-28T00:00:00Z[UTC]",
        ] {
            let error =
                CaseClock::from_sidecar(&format!("instant = \"{instant}\"\nzone = \"UTC\"\n"))
                    .unwrap_err();
            assert!(
                matches!(error, ClockError::Instant { .. }),
                "{instant} is no RFC 3339 date-time: {error:?}"
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let error = CaseClock::from_sidecar(
            "instant = \"2019-11-28T00:00:00Z\"\nzone = \"UTC\"\nlocale = \"sv\"\n",
        )
        .unwrap_err();
        assert!(matches!(error, ClockError::Shape(_)), "{error:?}");
    }

    #[test]
    fn a_missing_key_is_refused() {
        let error = CaseClock::from_sidecar("instant = \"2019-11-28T00:00:00Z\"\n").unwrap_err();
        assert!(matches!(error, ClockError::Shape(_)), "{error:?}");
    }
}
