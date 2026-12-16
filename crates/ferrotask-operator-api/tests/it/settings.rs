// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The settings schemas read through the public API.

use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrotask_operator_api::settings::{Group, GroupValue, Unread, typed};

/// The `cds_clients` value of one client whose `algorithms` are `names`.
fn client(names: &[&str]) -> String {
    let list = names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"[{{"iss":"https://epd.example","jku":["https://epd.example/jwks"],"algorithms":[{list}]}}]"#
    )
}

// NOTE: RFC 7518 §3.1 and RFC 9964 §5: a client's algorithms read by their registered `alg` names.
#[test]
fn a_cds_clients_algorithms_read_by_their_registered_names() {
    let Ok(GroupValue::CdsClients(clients)) =
        typed(Group::CdsClients, &client(&["ES384", "ML-DSA-65"]))
    else {
        panic!("the client reads");
    };
    assert_eq!(
        Some(vec![Algorithm::Es384, Algorithm::MlDsa65]),
        clients[0].algorithms
    );
}

// NOTE: RFC 8725 §3.1 and §3.2: `none`, an HMAC name and a name no algorithm carries are refused,
// and a name is read as registered, case and all.
#[test]
fn a_cds_clients_algorithm_outside_the_jws_algorithm_type_does_not_read() {
    for name in ["none", "HS256", "ML-DSA-66", "es384"] {
        assert_eq!(
            Err(Unread {
                path: String::from("[0].algorithms[1]")
            }),
            typed(Group::CdsClients, &client(&["ES384", name])).map(|_| ()),
            "{name} is refused"
        );
    }
}
