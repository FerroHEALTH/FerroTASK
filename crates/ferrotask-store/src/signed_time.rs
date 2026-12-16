// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The one form of every time in a signed record and the sink
//! (`docs/architecture.md` section 8.5).
//!
//! A journal entry, an anchor, a checkpoint, a restore epoch, a
//! lost-instance record, a fork record and a sink segment record name each
//! time as RFC 3339 in UTC with six fractional digits, the database clock's
//! resolution, and a reader refuses any other spelling of the same instant
//! and an integer. No specification governs this: our own design.

use std::fmt;

use jiff::Timestamp;

/// The `strftime` form of a [`SignedTime`].
const FORM: &str = "%Y-%m-%dT%H:%M:%S%.6fZ";

/// An instant a signed record names, to the microsecond.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignedTime(Timestamp);

impl SignedTime {
    /// Returns the instant `micros` microseconds after the Unix epoch, or
    /// `None` outside the range a [`Timestamp`] holds.
    #[must_use]
    pub fn from_microsecond(micros: i64) -> Option<Self> {
        Timestamp::from_microsecond(micros).ok().map(Self)
    }

    /// Returns the instant.
    #[must_use]
    pub const fn timestamp(self) -> Timestamp {
        self.0
    }

    /// Returns the instant as microseconds after the Unix epoch, the form
    /// the store binds a `timestamptz` from.
    #[must_use]
    pub fn as_microsecond(self) -> i64 {
        self.0.as_microsecond()
    }
}

impl TryFrom<Timestamp> for SignedTime {
    type Error = NotSignedTime;

    /// Reads `at` as a signed time, refusing an instant finer than the
    /// microsecond the form names.
    fn try_from(at: Timestamp) -> Result<Self, NotSignedTime> {
        if at.subsec_nanosecond() % 1_000 == 0 {
            Ok(Self(at))
        } else {
            Err(NotSignedTime)
        }
    }
}

impl fmt::Display for SignedTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.strftime(FORM))
    }
}

impl std::str::FromStr for SignedTime {
    type Err = NotSignedTime;

    /// Reads `text` as RFC 3339 in UTC with six fractional digits, the one
    /// form a signed record names a time in.
    fn from_str(text: &str) -> Result<Self, NotSignedTime> {
        let time = Self(text.parse::<Timestamp>().map_err(|_bad| NotSignedTime)?);
        if time.to_string() == text {
            Ok(time)
        } else {
            Err(NotSignedTime)
        }
    }
}

/// A text that is no [`SignedTime`] in its one form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a signed time is RFC 3339 in UTC with six fractional digits")]
pub struct NotSignedTime;

impl serde::Serialize for SignedTime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for SignedTime {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::{NotSignedTime, SignedTime};

    #[test]
    fn a_time_reads_back_in_its_one_form() {
        let made_at = SignedTime::from_microsecond(1_765_324_800_000_100).unwrap();
        assert_eq!("2025-12-10T00:00:00.000100Z", made_at.to_string());
        assert_eq!(Ok(made_at), made_at.to_string().parse());
        assert_eq!(
            r#""2025-12-10T00:00:00.000100Z""#,
            serde_json::to_string(&made_at).unwrap()
        );
    }

    #[test]
    fn an_instant_finer_than_the_microsecond_is_refused() {
        let at = jiff::Timestamp::from_microsecond(1_765_324_800_000_100).unwrap();
        assert_eq!(Ok(at), SignedTime::try_from(at).map(SignedTime::timestamp));
        let finer = jiff::Timestamp::new(1_765_324_800, 100_001).unwrap();
        assert_eq!(Err(NotSignedTime), SignedTime::try_from(finer));
    }

    #[test]
    fn another_spelling_of_the_instant_is_refused() {
        for other in [
            "2025-12-10T00:00:00.0001Z",
            "2025-12-10T00:00:00Z",
            "2025-12-10T01:00:00.000100+01:00",
            "2025-12-10t00:00:00.000100z",
            "2025-12-10T00:00:00.000100000Z",
            "2025-12-10 00:00:00.000100Z",
            "",
        ] {
            assert_eq!(Err(NotSignedTime), other.parse::<SignedTime>(), "{other}");
            assert!(
                serde_json::from_str::<SignedTime>(&format!("\"{other}\"")).is_err(),
                "{other}"
            );
        }
        assert!(serde_json::from_str::<SignedTime>("1765324800000100").is_err());
    }
}
