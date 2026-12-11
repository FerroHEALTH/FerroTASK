// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR's location comes from the `cdr` runtime setting, and the CDR
//! indicator reports a deployment that names none.

use ferrohealth_health::registry::Outcome;
use ferrotask_server::cdr::base_url;
use ferrotask_server::indicator::{CDR_UNKNOWN, CDR_UNSET, cdr_outcome};
use ferrotask_server::settings::schema::Groups;
use ferrotask_server::settings::snapshot::Snapshot;

fn snapshot(url: Option<&str>) -> Snapshot {
    let mut groups = Groups::default();
    groups.cdr.base_url = url.map(str::to_owned);
    Snapshot::new(1, groups)
}

#[test]
fn the_base_url_is_the_cdr_setting_and_none_on_a_fresh_deployment() {
    assert_eq!(
        None,
        base_url(&snapshot(None)),
        "a fresh deployment names none"
    );
    let set = snapshot(Some("https://cdr.test/openehr/v1"));
    assert_eq!(
        Some("https://cdr.test/openehr/v1"),
        base_url(&set).as_ref().map(url::Url::as_str)
    );
}

#[test]
fn an_unset_cdr_is_reported_degraded_and_a_set_one_up() {
    assert_eq!(
        Outcome::degraded(CDR_UNSET),
        cdr_outcome(Some(&snapshot(None)))
    );
    assert_eq!(
        Outcome::up(),
        cdr_outcome(Some(&snapshot(Some("https://cdr.test/openehr/v1"))))
    );
    assert_eq!(Outcome::degraded(CDR_UNKNOWN), cdr_outcome(None));
}

#[test]
fn the_scope_ceiling_is_the_cdr_setting_and_none_while_empty() {
    use ferrotask_server::cdr::scope_ceiling;

    assert_eq!(None, scope_ceiling(&snapshot(None)), "nothing is asked for");
    let mut groups = Groups::default();
    groups.cdr.scope_ceiling = vec!["user/composition-*.r".to_owned(), "user/aql-*.s".to_owned()];
    let ceiling = scope_ceiling(&Snapshot::new(2, groups)).unwrap();
    assert!(ceiling.contains("user/composition-*.r"));
    assert!(ceiling.contains("user/aql-*.s"));
}
