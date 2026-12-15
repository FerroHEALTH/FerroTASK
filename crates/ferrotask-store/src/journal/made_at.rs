// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The time a journal entry's change was made, inside its signed frame
//! (`docs/architecture.md` section 8.5).
//!
//! The time is the database clock's, read in the change's own transaction,
//! so entries every replica writes share one clock (section 25.4). A frame
//! names it in one form, RFC 3339 in UTC with six fractional digits, and a
//! reader refuses any other spelling of the same instant. No specification
//! governs this: our own design.

use std::fmt;

use jiff::Timestamp;

/// The `strftime` form of a [`MadeAt`].
const FORM: &str = "%Y-%m-%dT%H:%M:%S%.6fZ";

/// The instant a journal entry's change was made, to the microsecond.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MadeAt(Timestamp);

impl MadeAt {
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
}

impl fmt::Display for MadeAt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.strftime(FORM))
    }
}

impl std::str::FromStr for MadeAt {
    type Err = NotMadeAt;

    /// Reads `text` as RFC 3339 in UTC with six fractional digits, the one
    /// form a frame names its time in.
    fn from_str(text: &str) -> Result<Self, NotMadeAt> {
        let made_at = Self(text.parse::<Timestamp>().map_err(|_bad| NotMadeAt)?);
        if made_at.to_string() == text {
            Ok(made_at)
        } else {
            Err(NotMadeAt)
        }
    }
}

/// A text that is no [`MadeAt`] in its one form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a journal entry's time is RFC 3339 in UTC with six fractional digits")]
pub struct NotMadeAt;

impl serde::Serialize for MadeAt {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for MadeAt {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::{MadeAt, NotMadeAt};

    #[test]
    fn a_time_reads_back_in_its_one_form() {
        let made_at = MadeAt::from_microsecond(1_765_324_800_000_100).unwrap();
        assert_eq!("2025-12-10T00:00:00.000100Z", made_at.to_string());
        assert_eq!(Ok(made_at), made_at.to_string().parse());
        assert_eq!(
            r#""2025-12-10T00:00:00.000100Z""#,
            serde_json::to_string(&made_at).unwrap()
        );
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
            assert_eq!(Err(NotMadeAt), other.parse::<MadeAt>(), "{other}");
            assert!(
                serde_json::from_str::<MadeAt>(&format!("\"{other}\"")).is_err(),
                "{other}"
            );
        }
        assert!(serde_json::from_str::<MadeAt>("1765324800000100").is_err());
    }
}
