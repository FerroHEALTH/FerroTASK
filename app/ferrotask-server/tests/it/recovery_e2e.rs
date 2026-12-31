// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery after a restore (`docs/architecture.md` section 25.1, steps
//! 4 and 6) against the store and a stub CDR: in a safe mode whose restore
//! epoch is written, the lost-execution query is registered and run from
//! the epoch's restore point, each execution its keys name that the store
//! does not hold is recorded once, the done-task read runs once, and the
//! restore report names the lost executions. With no template to read, both
//! reads settle without a call to the CDR. Each case says it skipped
//! and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeSet;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::commit::lost;
use ferrotask_server::recovery::{find_done, find_lost, lines};
use ferrotask_store::journal::publish::SegmentPolicy;
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::seal::Kek;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use openehr_its::rest::client::Credentials;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::cdr::one_try_config;
use crate::halt_e2e::SignerKey;
use crate::settings_e2e::{Stores, admitted, stores};

const LOST: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_1a2b);
const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";

pub(crate) fn stub_adapter(server: &MockServer) -> ItsRestCdr {
    let config = one_try_config();
    let url = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )
    .unwrap()
}

/// Mounts the lost-execution query's registration and its answer, two keys
/// of one execution, run once by each read.
async fn stub(server: &MockServer) {
    let name = lost::query().query().name().to_owned();
    Mock::given(method("PUT"))
        .and(path(format!("/openehr/v1/definition/query/{name}/1.0.0")))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/openehr/v1/query/{name}/1.0.0")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"{{"meta":{{"_type":"RESULTSET","_schema_version":"1.0.0"}},"columns":[{{"name":"commit_key"}},{{"name":"version"}},{{"name":"archetype"}}],"rows":[["{LOST}::/definition/tasks/2::follow-up::1","{VERSION}","openEHR-EHR-OBSERVATION.lab.v1"],["{LOST}::/definition/tasks/3::note::1","{VERSION}","openEHR-EHR-EVALUATION.note.v1"]]}}"#
            ),
            "application/json",
        ))
        .expect(2)
        .mount(server)
        .await;
}

/// Enters safe mode on `stores`.
async fn in_safe_mode(stores: &Stores) {
    let lane = stores.lane(&stores.application);
    enter_safe_mode(
        stores.application.pool(),
        lane.signer(),
        lane.view().highest,
    )
    .await
    .unwrap();
}

/// Writes the restore epoch of the safe mode in effect on `stores`.
async fn restored(stores: &Stores) {
    let key = SignerKey(
        ferrohealth_openpgp_pq::key::Key::generate(&[
            "FerroTASK signer <signer@ferrotask.invalid>",
        ])
        .unwrap(),
    );
    let sink = Sink::File(FileSink::new(stores.sink.path()));
    let policy = SegmentPolicy {
        interval_months: 1,
        period_days: 1095,
    };
    ferrotask_store::restore::restore_anchor(stores.owner.pool(), &sink, &key, &key, policy)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_lost_executions_are_read_once_from_the_restore_point_and_reported() {
    if !admitted("the_lost_executions_are_read_once_from_the_restore_point_and_reported") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    stub(&server).await;
    let cdr = stub_adapter(&server);
    let kek = Kek::new("kek-a", &[0x4b; 32]).unwrap();
    let templates = ["lab.v1".to_owned()].into();
    let mut read = None;
    let mut done = None;
    assert_eq!(
        None,
        find_lost(&stores.application, &cdr, &templates, &mut read)
            .await
            .unwrap(),
        "outside safe mode nothing is read"
    );
    assert_eq!(
        None,
        find_done(&stores.application, &cdr, &templates, &kek, &mut done)
            .await
            .unwrap(),
        "outside safe mode no task is read"
    );

    in_safe_mode(&stores).await;
    assert_eq!(
        None,
        find_lost(&stores.application, &cdr, &templates, &mut read)
            .await
            .unwrap(),
        "before the restore epoch nothing is read"
    );
    restored(&stores).await;

    assert_eq!(
        Some(vec![LOST]),
        find_lost(&stores.application, &cdr, &templates, &mut read)
            .await
            .unwrap(),
        "each execution the keys name is recorded once"
    );
    assert_eq!(
        None,
        find_lost(&stores.application, &cdr, &templates, &mut read)
            .await
            .unwrap(),
        "a safe mode is read once"
    );
    assert_eq!(
        Some(Vec::new()),
        find_done(&stores.application, &cdr, &templates, &kek, &mut done)
            .await
            .unwrap(),
        "a key naming an execution the store does not hold completes no task"
    );
    assert_eq!(
        None,
        find_done(&stores.application, &cdr, &templates, &kek, &mut done)
            .await
            .unwrap(),
        "the done tasks of a safe mode are read once"
    );
    let report = ferrotask_store::recovery::report(stores.application.pool())
        .await
        .unwrap()
        .unwrap();
    let printed = lines(&report).join("\n");
    assert!(
        printed.contains(&format!("lost execution {LOST}")),
        "{printed}"
    );
    assert!(
        printed.contains("run restore-anchor --lost-instances"),
        "{printed}"
    );
    assert!(printed.contains("restore epoch"), "{printed}");
}

#[tokio::test]
async fn with_no_template_to_read_the_lost_window_is_settled_without_asking_the_cdr() {
    if !admitted("with_no_template_to_read_the_lost_window_is_settled_without_asking_the_cdr") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    let cdr = stub_adapter(&server);
    let kek = Kek::new("kek-a", &[0x4b; 32]).unwrap();
    in_safe_mode(&stores).await;
    restored(&stores).await;
    let none = BTreeSet::new();
    let (mut read, mut done) = (None, None);
    assert_eq!(
        Some(Vec::new()),
        find_lost(&stores.application, &cdr, &none, &mut read)
            .await
            .unwrap()
    );
    assert_eq!(
        Some(Vec::new()),
        find_done(&stores.application, &cdr, &none, &kek, &mut done)
            .await
            .unwrap()
    );
    assert!(
        read.is_some() && read == done,
        "both reads are settled for this safe mode"
    );
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "no query is registered or run"
    );
}
