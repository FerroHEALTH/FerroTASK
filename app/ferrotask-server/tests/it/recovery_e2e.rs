// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery after a restore (`docs/architecture.md` section 25.1, steps
//! 4 and 6) against the store and a stub CDR: in a safe mode whose restore
//! epoch is written, the lost-execution query is registered and run from
//! the epoch's restore point, each execution its keys name that the store
//! does not hold is recorded once, the done-task read runs once, and the
//! restore report names the lost executions. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::commit::lost;
use ferrotask_server::recovery::{find_done, find_lost, lines};
use ferrotask_store::journal::enter_safe_mode;
use ferrotask_store::journal::publish::SegmentPolicy;
use ferrotask_store::seal::Kek;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use openehr_its::rest::client::{Credentials, RetryPolicy};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::halt_e2e::SignerKey;
use crate::settings_e2e::{admitted, stores};

const LOST: Uuid = Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_1a2b);
const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";

pub(crate) fn adapter(server: &MockServer) -> ItsRestCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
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

#[tokio::test]
async fn the_lost_executions_are_read_once_from_the_restore_point_and_reported() {
    if !admitted("the_lost_executions_are_read_once_from_the_restore_point_and_reported") {
        return;
    }
    let stores = stores().await;
    let server = MockServer::start().await;
    stub(&server).await;
    let cdr = adapter(&server);
    let kek = Kek::new("kek-a", &[0x4b; 32]).unwrap();
    let mut read = None;
    let mut done = None;
    assert_eq!(
        None,
        find_lost(&stores.application, &cdr, &mut read)
            .await
            .unwrap(),
        "outside safe mode nothing is read"
    );
    assert_eq!(
        None,
        find_done(&stores.application, &cdr, &kek, &mut done)
            .await
            .unwrap(),
        "outside safe mode no task is read"
    );

    let lane = stores.lane(&stores.application);
    enter_safe_mode(
        stores.application.pool(),
        lane.signer(),
        lane.view().highest,
    )
    .await
    .unwrap();
    assert_eq!(
        None,
        find_lost(&stores.application, &cdr, &mut read)
            .await
            .unwrap(),
        "before the restore epoch nothing is read"
    );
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

    assert_eq!(
        Some(vec![LOST]),
        find_lost(&stores.application, &cdr, &mut read)
            .await
            .unwrap(),
        "each execution the keys name is recorded once"
    );
    assert_eq!(
        None,
        find_lost(&stores.application, &cdr, &mut read)
            .await
            .unwrap(),
        "a safe mode is read once"
    );
    assert_eq!(
        Some(Vec::new()),
        find_done(&stores.application, &cdr, &kek, &mut done)
            .await
            .unwrap(),
        "a key naming an execution the store does not hold completes no task"
    );
    assert_eq!(
        None,
        find_done(&stores.application, &cdr, &kek, &mut done)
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
