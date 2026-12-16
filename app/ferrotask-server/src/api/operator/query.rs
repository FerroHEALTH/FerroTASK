// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The query parameters each operator route admits (`docs/architecture.md`
//! section 12).
//!
//! A route reads exactly the parameters `openapi-operator.json` documents
//! for it. Any other, or a documented one named twice where the route does
//! not list it as repeatable, is refused with `400` naming the parameter,
//! so a misspelt name is never answered as if it were absent. No
//! specification governs the operator API: our own design.

use std::collections::BTreeSet;

use crate::api::error::{ApiError, proc};

/// The query parameters one operator route admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Admits {
    /// The route's operation id, as its refusals name it.
    pub operation: &'static str,
    /// The parameters the route reads at most once.
    pub once: &'static [&'static str],
    /// The parameters the route reads any number of times.
    pub repeated: &'static [&'static str],
}

impl Admits {
    /// Refuses `query` when it names a parameter this route does not read,
    /// or names one of [`Admits::once`] twice.
    ///
    /// # Errors
    ///
    /// [`proc::REQUEST`] naming the first parameter refused.
    pub fn check(&self, query: Option<&str>) -> Result<(), ApiError> {
        let mut named = BTreeSet::new();
        for (name, _value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            if self.repeated.contains(&name.as_ref()) {
                continue;
            }
            if !self.once.contains(&name.as_ref()) {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("{} takes no parameter {name}", self.operation),
                ));
            }
            if !named.insert(name.clone()) {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("{} takes {name} once", self.operation),
                ));
            }
        }
        Ok(())
    }

    /// Every parameter the route admits.
    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.once.iter().chain(self.repeated).copied()
    }
}

#[cfg(test)]
mod tests {
    use http::StatusCode;

    use super::Admits;

    const ROUTE: Admits = Admits {
        operation: "list_things",
        once: &["fetch", "sort"],
        repeated: &["status"],
    };

    #[test]
    fn a_query_of_admitted_parameters_passes() {
        for query in [
            None,
            Some(""),
            Some("fetch=2&sort=created"),
            Some("status=active&status=completed&fetch=1"),
        ] {
            assert!(ROUTE.check(query).is_ok(), "{query:?}");
        }
    }

    #[test]
    fn an_unknown_parameter_is_refused_by_name() {
        let refused = ROUTE.check(Some("fetch=2&page_size=3")).unwrap_err();
        assert_eq!(StatusCode::BAD_REQUEST, refused.status());
        assert!(
            refused.message().contains("page_size"),
            "{}",
            refused.message()
        );
    }

    #[test]
    fn a_parameter_named_once_and_given_twice_is_refused_by_name() {
        let refused = ROUTE.check(Some("sort=created&sort=status")).unwrap_err();
        assert_eq!(StatusCode::BAD_REQUEST, refused.status());
        assert!(refused.message().contains("sort"), "{}", refused.message());
    }

    #[test]
    fn an_encoded_name_is_read_decoded() {
        assert!(ROUTE.check(Some("f%65tch=2")).is_ok());
        assert!(ROUTE.check(Some("f%65tch=2&fetch=3")).is_err());
    }

    #[test]
    fn a_route_that_admits_nothing_refuses_any_parameter() {
        let none = Admits {
            operation: "read_things",
            once: &[],
            repeated: &[],
        };
        assert!(none.check(Some("")).is_ok());
        assert!(none.check(Some("fetch=1")).is_err());
    }
}
