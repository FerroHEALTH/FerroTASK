// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `erasure run` as the privacy role: it journals the privacy-role request
//! under the privacy journal key and publishes it before it exits, with no
//! server running, and refuses the erasure while the sink cannot be read.

use std::os::unix::fs::PermissionsExt as _;

use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, e2e_enabled, postgres};

use crate::support::{JobUrls, Journal, file, job, job_stores, job_urls, published};

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const OTHER_EHR: &str = "1f2b2b1c-0b6e-4a43-9d9a-6f4b1c3c2e55";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

async fn keys_held(owner: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM subject_key")
        .fetch_one(owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn erasure_run_journals_its_request_and_publishes_it_before_it_exits() {
    if !e2e_enabled() {
        eprintln!(
            "skipped erasure_run_journals_its_request_and_publishes_it_before_it_exits: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers"
        );
        return;
    }
    let postgres = postgres().await.unwrap();
    let JobUrls {
        ca: _ca,
        owner: owner_url,
        application,
        privacy,
    } = job_urls(&postgres);
    let journal = Journal::new();
    let spool = crate::access::Spool::new();
    let config = file(&format!(
        "profile = \"development\"\n\
         [store]\nurl = \"{application}\"\nowner_url = \"{owner_url}\"\nprivacy_url = \"{privacy}\"\n\
         [keys]\n{}[[keys.lookup]]\nid = \"lookup-a\"\nsecret = \"{}\"\n{}{}",
        journal.key_line(),
        "6c".repeat(32),
        spool.table(),
        journal.sink_table()
    ));
    let output = job(config.path(), &["migrate"]);
    assert!(output.status.success(), "{output:?}");
    let (owner, app) = job_stores(owner_url, application).await;
    for ehr in [EHR, OTHER_EHR] {
        subject::key_for(app.pool(), ehr, &lookup(), &kek())
            .await
            .unwrap();
    }
    let before = published(&journal).len();

    let output = job(config.path(), &["erasure", "run", "--ehr", EHR]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(1, spool.waiting(), "the erasure wrote its access record");
    let after = published(&journal);
    assert_eq!(
        before + 1,
        after.len(),
        "the request reached the sink before the job exited"
    );
    let request = after.last().unwrap();
    assert!(
        !request.contains(EHR),
        "the published entry holds no EHR id"
    );
    assert_eq!(1, keys_held(&owner).await, "one subject erased");

    // A sink that cannot be read refuses the next erasure before it commits.
    let locked = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(journal.sink(), locked).unwrap();
    let output = job(config.path(), &["erasure", "run", "--ehr", OTHER_EHR]);
    std::fs::set_permissions(journal.sink(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        !output.status.success(),
        "refused while the sink cannot be read"
    );
    assert_eq!(1, keys_held(&owner).await, "the other subject's key stands");
    assert_eq!(
        after.len(),
        published(&journal).len(),
        "nothing new in the sink"
    );
    assert_eq!(2, spool.waiting(), "the refused run wrote its record too");
}
