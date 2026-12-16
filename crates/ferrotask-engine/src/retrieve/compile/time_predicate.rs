// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A data requirement's time predicate: its window over the anchor,
//! compiled to the AQL condition on the entry time.

use super::{TimePredicate, Window, literals};
use crate::temporal::{self, Duration, OutOfRange};
use jiff::ZonedDateTime;

/// The time predicate of a requirement of `rm_class` with `window` and
/// `currency`, its rows per event when `events` names the events node, its
/// lower literal written to the year until the templates are checked.
pub(super) fn time_predicate(
    rm_class: &str,
    window: Option<&Window>,
    currency: Option<&Duration>,
    events: Option<&str>,
) -> Option<TimePredicate> {
    let lower = window.is_some_and(|window| window.start.is_some()) || currency.is_some();
    let upper = window.is_some_and(|window| window.end.is_some());
    if !lower && !upper {
        return None;
    }
    let explicit = window.and_then(Window::anchor_path);
    // NOTE: no specification governs this: our own design; a path predicate other than a node code is never compiled, so the predicate is left out.
    if explicit.is_some_and(|anchor| {
        anchor
            .split('/')
            .filter_map(|segment| segment.split_once('[').map(|(_, rest)| rest))
            .any(|predicate| {
                !predicate
                    .strip_suffix(']')
                    .is_some_and(|code| code.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
            })
    }) {
        return None;
    }
    let (root, path) = match (explicit, events) {
        (Some(anchor), Some(events)) => match anchor.strip_prefix(events) {
            Some(rest) => ("v", rest.trim_start_matches('/').to_owned()),
            None => ("e", anchor.trim_start_matches('/').to_owned()),
        },
        (Some(anchor), None) => ("e", anchor.trim_start_matches('/').to_owned()),
        (None, Some(_)) => ("v", "time".to_owned()),
        (None, None) => match rm_class {
            "OBSERVATION" => ("e", "data/origin".to_owned()),
            "ACTION" => ("e", "time".to_owned()),
            _ => ("c", "context/start_time".to_owned()),
        },
    };
    Some(TimePredicate {
        root,
        path: format!("{path}/value"),
        lower,
        upper,
        day: false,
    })
}

impl TimePredicate {
    /// Returns the variable the anchor path starts at: `c`, `e` or `v`.
    #[must_use]
    pub fn root(&self) -> &'static str {
        self.root
    }

    /// Returns the anchor's `value` path from [`Self::root`], with no
    /// leading slash.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns whether the lower bound is compared.
    #[must_use]
    pub fn lower(&self) -> bool {
        self.lower
    }

    /// Returns whether the upper bound is compared.
    #[must_use]
    pub fn upper(&self) -> bool {
        self.upper
    }

    /// Returns whether the lower literal is written to the day, the
    /// templates constraining the anchor to at least a full date.
    #[must_use]
    pub fn day(&self) -> bool {
        self.day
    }

    /// Returns the literals at `now` for a requirement with `window` and
    /// `currency`: `>= 'l'` and `< 'u'`, each `None` when it is not compared.
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] when a bound leaves the range of a date-time.
    pub fn literals_at(
        &self,
        window: Option<&Window>,
        currency: Option<&Duration>,
        now: &ZonedDateTime,
    ) -> Result<(Option<String>, Option<String>), OutOfRange> {
        let bounds = window.map(|window| window.bounds(now)).transpose()?;
        let stale = currency
            .map(|currency| temporal::minus(now, currency))
            .transpose()?;
        let lower = match (bounds.as_ref().and_then(|(lower, _)| lower.as_ref()), stale) {
            (Some(lower), Some(stale)) => Some(lower.clone().max(stale)),
            (lower, stale) => lower.cloned().or(stale),
        };
        let upper = bounds.map(|(_, upper)| upper).filter(|_| self.upper);
        literals(
            lower.filter(|_| self.lower).as_ref(),
            upper.as_ref(),
            self.day,
        )
    }
}
