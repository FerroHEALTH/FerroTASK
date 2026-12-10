// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime window: the moving stretch of a plan that is in active
//! execution (TP §8.1.2).

use jiff::{SignedDuration, Timestamp};

/// The length of a deployment's runtime window.
///
/// TP §8.1.2 asks for a window of "at least a working shift (e.g. 8-12
/// hours)". The default is 12 hours, the upper end of that example, and a
/// deployment sets its own length on the deployment record of the artefact
/// (`docs/architecture.md` section 7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WindowLength(SignedDuration);

/// The shortest window a deployment may set, the lower end of TP §8.1.2's
/// "8-12 hours" working shift.
const SHORTEST_WINDOW: SignedDuration = SignedDuration::from_hours(8);

impl WindowLength {
    /// Creates a window length.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError::ShorterThanAShift`] when `length` is under
    /// eight hours.
    pub fn new(length: SignedDuration) -> Result<Self, WindowError> {
        if length < SHORTEST_WINDOW {
            return Err(WindowError::ShorterThanAShift { length });
        }
        Ok(Self(length))
    }

    /// Returns the length as a duration.
    #[must_use]
    pub fn duration(self) -> SignedDuration {
        self.0
    }
}

impl Default for WindowLength {
    fn default() -> Self {
        Self(SignedDuration::from_hours(12))
    }
}

/// A refused window length.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum WindowError {
    /// The length is under the eight-hour working shift of TP §8.1.2.
    #[error(
        "a runtime window of {length:#} is shorter than the eight-hour working shift of TP §8.1.2"
    )]
    ShorterThanAShift {
        /// The length asked for.
        length: SignedDuration,
    },
    /// The window's end lies past the last instant the clock can name.
    #[error("the runtime window ends past the last representable instant")]
    OutOfRange(#[source] jiff::Error),
}

/// One position of the runtime window: the instants from `start`, included,
/// to `end`, excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeWindow {
    start: Timestamp,
    end: Timestamp,
}

impl RuntimeWindow {
    /// Creates the window that opens at `start` and runs for `length`.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError::OutOfRange`] when the end is past the last
    /// representable instant.
    pub fn opening_at(start: Timestamp, length: WindowLength) -> Result<Self, WindowError> {
        let end = start
            .checked_add(length.duration())
            .map_err(WindowError::OutOfRange)?;
        Ok(Self { start, end })
    }

    /// Returns the instant the window opens at.
    #[must_use]
    pub fn start(&self) -> Timestamp {
        self.start
    }

    /// Returns the first instant after the window.
    #[must_use]
    pub fn end(&self) -> Timestamp {
        self.end
    }

    /// Reports whether `instant` lies before the window's end.
    ///
    /// An instant already behind the window's start still counts: a timer
    /// whose moment has passed when the window reaches it is due at once.
    #[must_use]
    pub fn reaches(&self, instant: Timestamp) -> bool {
        instant < self.end
    }
}

#[cfg(test)]
mod tests {
    use jiff::{SignedDuration, Timestamp};

    use super::{RuntimeWindow, WindowError, WindowLength};

    #[test]
    fn the_default_window_is_twelve_hours() {
        assert_eq!(
            SignedDuration::from_hours(12),
            WindowLength::default().duration(),
            "the upper end of TP §8.1.2's working shift"
        );
    }

    #[test]
    fn a_window_under_a_shift_is_refused() {
        let short = SignedDuration::from_hours(7);
        assert!(
            matches!(
                WindowLength::new(short),
                Err(WindowError::ShorterThanAShift { length }) if length == short
            ),
            "seven hours is under the eight-hour shift"
        );
        assert!(
            WindowLength::new(SignedDuration::from_hours(8)).is_ok(),
            "eight hours is a shift"
        );
    }

    #[test]
    fn a_window_reaches_up_to_its_end_excluded() {
        let start = Timestamp::from_second(0).unwrap();
        let window = RuntimeWindow::opening_at(start, WindowLength::default()).unwrap();
        let end = Timestamp::from_second(12 * 3600).unwrap();
        assert_eq!(end, window.end(), "twelve hours on");
        assert!(window.reaches(start), "its start");
        assert!(
            window.reaches(Timestamp::from_second(-1).unwrap()),
            "a passed instant"
        );
        assert!(!window.reaches(end), "its end is excluded");
    }
}
