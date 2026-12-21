// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The query parameters each route of the REST API and the operator API
//! admits (`docs/architecture.md` sections 11.1 and 12).
//!
//! A route reads exactly the parameters its `OpenAPI` document lists for
//! it. Any other, or a listed one named twice where the route does not
//! read it as repeatable, is refused with `400` naming the parameter
//! before the handler runs, so a misspelt name is never answered as if it
//! were absent. The route table looks each operation up in its API's
//! table; an operation the table does not name admits no parameter. No
//! specification governs which names a route refuses: our own design.

use std::collections::BTreeSet;

use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::IntoResponse as _;
use axum::routing::MethodRouter;
use ferrotask_operator_api::sort;

use crate::api::error::{ApiError, proc};

/// The query parameters one route admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Admits {
    /// The route's operation id, as its refusals name it.
    pub operation: &'static str,
    /// The parameters the route reads at most once.
    pub once: &'static [&'static str],
    /// The parameters the route reads any number of times.
    pub repeated: &'static [&'static str],
}

impl Admits {
    /// The route `operation`, which admits no parameter.
    #[must_use]
    pub const fn none(operation: &'static str) -> Self {
        Self {
            operation,
            once: &[],
            repeated: &[],
        }
    }

    /// Returns the entry of `table` for `operation`, or none admitted.
    #[must_use]
    pub fn of(table: &[Self], operation: &'static str) -> Self {
        table
            .iter()
            .find(|admits| admits.operation == operation)
            .copied()
            .unwrap_or(Self::none(operation))
    }

    /// Refuses `query` when it names a parameter this route does not read,
    /// or names one of [`Admits::once`] twice.
    ///
    /// # Errors
    ///
    /// [`proc::REQUEST`] naming the first parameter refused, as its
    /// `openehr_cds` counterpart on a route of the CDS binding.
    pub fn check(&self, query: Option<&str>) -> Result<(), ApiError> {
        let refused = |message: String| {
            let error = ApiError::new(proc::REQUEST, message);
            if CDS_BINDING.contains(&self.operation) {
                error.in_cds()
            } else {
                error
            }
        };
        let mut named = BTreeSet::new();
        for (name, _value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            if self.repeated.contains(&name.as_ref()) {
                continue;
            }
            if !self.once.contains(&name.as_ref()) {
                return Err(refused(format!(
                    "{} takes no parameter {name}",
                    self.operation
                )));
            }
            if !named.insert(name.clone()) {
                return Err(refused(format!("{} takes {name} once", self.operation)));
            }
        }
        Ok(())
    }

    /// Every parameter the route admits.
    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.once.iter().chain(self.repeated).copied()
    }

    /// Returns `routed` with this check before its handler.
    pub fn guard<S>(self, routed: MethodRouter<S>) -> MethodRouter<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        routed.layer(middleware::from_fn(
            move |request: Request, next: Next| async move {
                match self.check(request.uri().query()) {
                    Ok(()) => next.run(request).await,
                    Err(refused) => refused.into_response(),
                }
            },
        ))
    }
}

/// The operations of the CDS binding, whose refusals take the
/// `openehr_cds` codes (CDS 3.0.0 draft, "REST binding").
pub const CDS_BINDING: [&str; 10] = [
    "get_test_report",
    "run_tests",
    "evaluate",
    "get_result",
    "get_decision_record",
    "card_feedback",
    "list_unattended_acts",
    "get_unattended_act",
    "contest",
    "review_contest",
];

/// Every page a listing of the REST API reads.
const PAGED: &[&str] = &["offset", "fetch"];

/// The query parameters of the REST API's operations that read any, by
/// operation id (`openapi.json`).
pub const REST: &[Admits] = &[
    Admits {
        operation: "list_change_requests",
        once: PAGED,
        repeated: &[],
    },
    Admits {
        operation: "list_definitions",
        once: &[
            "offset",
            "fetch",
            sort::SORT,
            sort::ORDER,
            "namespace",
            "concept",
            "class",
            "lifecycle_state",
            "dependency",
            "kind",
        ],
        repeated: &[],
    },
    Admits {
        operation: "load_definition",
        once: &["dry_run"],
        repeated: &[],
    },
    Admits {
        operation: "get_definition",
        once: &["view", "instant", "time_zone"],
        repeated: &[],
    },
    Admits {
        operation: "list_approvals",
        once: PAGED,
        repeated: &[],
    },
    Admits {
        operation: "get_result",
        once: &["view"],
        repeated: &[],
    },
    Admits {
        operation: "list_halts",
        once: PAGED,
        repeated: &[],
    },
    Admits {
        operation: "list_settings",
        once: PAGED,
        repeated: &[],
    },
    Admits {
        operation: "list_unattended_acts",
        once: &["ehr_id"],
        repeated: &[],
    },
    Admits {
        operation: "list_executions",
        once: &[
            "concept",
            "status",
            "created_after",
            "offset",
            "fetch",
            "group_by_location",
            "location",
            "ehr_id",
            "view",
        ],
        repeated: &["definition"],
    },
    Admits {
        operation: "read_history",
        once: &["from_sequence", "to_sequence", "segment", "offset", "fetch"],
        repeated: &[],
    },
    Admits {
        operation: "query_worklist",
        once: &[
            "state",
            "unowned",
            "coordination_only",
            "due_before",
            "continuation",
            "fetch",
            "count",
        ],
        repeated: &["definition"],
    },
    Admits {
        operation: "query_worklist_by_filter",
        once: &["continuation", "fetch", "count"],
        repeated: &[],
    },
];

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::sort::{DefinitionKey, Direction, Key as _, Sort};
    use http::StatusCode;

    use super::Admits;
    use crate::api::binding::sorted;
    use crate::api::error::{cds, proc};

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

    /// Serves `admits` guarding a route that answers `ok`, and returns the
    /// status and body of a `GET` with `query`.
    async fn served(admits: Admits, query: &str) -> (StatusCode, String) {
        let app =
            axum::Router::new().route("/r", admits.guard(axum::routing::get(|| async { "ok" })));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let response = reqwest::get(format!("http://{address}/r?{query}"))
            .await
            .unwrap();
        (response.status(), response.text().await.unwrap())
    }

    #[tokio::test]
    async fn the_guard_runs_the_handler_for_an_admitted_query_only() {
        assert_eq!(
            (StatusCode::OK, String::from("ok")),
            served(ROUTE, "fetch=1&status=a&status=b").await
        );
        let (status, body) = served(ROUTE, "page_size=1").await;
        assert_eq!(StatusCode::BAD_REQUEST, status);
        assert!(
            body.contains("page_size") && body.contains("P-REQUEST"),
            "{body}"
        );
        let (status, body) = served(ROUTE, "fetch=1&fetch=2").await;
        assert_eq!(StatusCode::BAD_REQUEST, status);
        assert!(!body.contains("\"ok\""), "{body}");
    }

    #[tokio::test]
    async fn a_refusal_on_the_cds_binding_takes_its_code() {
        let (status, body) = served(Admits::of(super::REST, "get_result"), "page_size=1").await;
        assert_eq!(StatusCode::BAD_REQUEST, status);
        assert!(body.contains("B-REQUEST"), "{body}");
    }

    #[test]
    fn the_guard_refuses_each_name_a_rest_listing_does_not_read() {
        for (operation, code) in [
            ("list_executions", proc::REQUEST),
            ("read_history", proc::REQUEST),
            ("query_worklist", proc::REQUEST),
            ("query_worklist_by_filter", proc::REQUEST),
            ("list_unattended_acts", cds::REQUEST),
        ] {
            let refused = Admits::of(super::REST, operation)
                .check(Some("page_size=1"))
                .unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, refused.status(), "{operation}");
            assert!(refused.codes().contains(&code), "{operation}");
            assert!(refused.message().contains("page_size"), "{operation}");
        }
    }

    // NOTE: no specification governs this: our own design; the artefact list sorts by a key of
    // its closed set, and the request refuses any other key, direction or repeat with 400.
    #[test]
    fn list_definitions_takes_a_sort_from_its_closed_set_and_refuses_any_other() {
        let admits = Admits::of(super::REST, "list_definitions");
        for key in DefinitionKey::ALL {
            for direction in Direction::ALL {
                let query = format!("sort={}&order={}", key.as_str(), direction.as_str());
                assert!(admits.check(Some(&query)).is_ok(), "{query}");
                assert_eq!(
                    Sort {
                        key: *key,
                        direction
                    },
                    sorted::<DefinitionKey>(Some(&query)).unwrap(),
                    "{query}"
                );
            }
        }
        assert_eq!(
            DefinitionKey::DEFAULT,
            sorted::<DefinitionKey>(Some("offset=0&fetch=20")).unwrap()
        );
        for query in [
            "sort=approval_state",
            "sort=status",
            "order=sideways",
            "sort=&order=asc",
            "sort=kind&sort=definition",
        ] {
            let refused = sorted::<DefinitionKey>(Some(query)).unwrap_err();
            assert_eq!(StatusCode::BAD_REQUEST, refused.status(), "{query}");
            assert!(refused.codes().contains(&proc::REQUEST), "{query}");
        }
        let repeated = admits.check(Some("order=asc&order=desc")).unwrap_err();
        assert_eq!(StatusCode::BAD_REQUEST, repeated.status());
        let unknown = admits.check(Some("sort_by=kind")).unwrap_err();
        assert!(
            unknown.message().contains("sort_by"),
            "{}",
            unknown.message()
        );
    }

    #[test]
    fn an_operation_no_table_names_admits_nothing() {
        let admits = Admits::of(super::REST, "get_task");
        assert_eq!(Admits::none("get_task"), admits);
        assert!(admits.check(Some("fetch=1")).is_err());
    }
}
