// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR client offers X25519MLKEM768 first, then X25519, P-256 and
//! P-384, and still agrees with a peer that offers only X25519 (`docs/architecture.md` section 26.3).

use ferrohealth_server::test_peer::KxPeer;
use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_engine::cdr::{CdrPort, Subject};
use openehr_its::rest::client::Credentials;
use rustls::NamedGroup;
use rustls::crypto::aws_lc_rs::kx_group;

use crate::support::Moving;

#[tokio::test]
async fn the_cdr_client_prefers_x25519mlkem768_and_falls_back_to_x25519() {
    let peers = [
        (
            KxPeer::start_trusted(vec![kx_group::X25519, kx_group::X25519MLKEM768]).unwrap(),
            NamedGroup::X25519MLKEM768,
        ),
        (
            KxPeer::start_trusted(vec![kx_group::X25519]).unwrap(),
            NamedGroup::X25519,
        ),
    ];
    for (peer, expected) in peers {
        let moving = Moving::default();
        moving.set(Some(&format!("{}openehr/v1", peer.url())));
        let config = Config::new(client_tls(peer.roots()).unwrap());
        let cdr = ItsRestCdr::new(&config, moving.location(), Credentials::bearer("t")).unwrap();
        let answer = cdr
            .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
            .await;
        assert!(answer.is_err(), "the peer answers no ITS-REST");
        assert_eq!(
            vec![
                NamedGroup::X25519MLKEM768,
                NamedGroup::X25519,
                NamedGroup::secp256r1,
                NamedGroup::secp384r1,
            ],
            peer.offered(0).unwrap(),
            "the offered groups, in the order of ferrohealth_server::tls::provider"
        );
        assert_eq!(Some(expected), peer.first().unwrap(), "the agreed group");
    }
}
