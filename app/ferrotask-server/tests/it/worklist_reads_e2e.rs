// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The worklist under the CDR's own restrictions (`docs/architecture.md`
//! sections 7.7 and 11.3; EHDS Art 8): a practitioner whose token the CDR
//! refuses for an EHR never sees that EHR's tasks on any page, each EHR of
//! a request is asked about once and the answer is reused across requests,
//! a short page is refilled for at most five slices and otherwise answers
//! with its continuation, and with half the EHRs unreadable a page of 20 is
//! timed at 50,000 executions. Each case says it skipped and returns at
//! once without `FERROTASK_E2E=1`.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferrotask_engine::worklist::Viewer;
use ferrotask_server::worklist::reads::{CdrReadable, ReadAnswers};
use ferrotask_server::worklist::{self, Compartment, Page, Query, SLICES};
use ferrotask_testkit::timed::{P99_SAMPLES, p99, timed_enabled};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;

use crate::executing::kek;
use crate::settings_e2e::{admitted, stores};
use crate::worklist_e2e::{
    AT, EHRS, Reads, answers, approve, case, execute, executed, execution_of, executions,
    no_filter, nurse_role, read_by, total, work_plan,
};

/// A probe that refuses the EHRs of `refused`.
fn refusing(refused: &[&str]) -> Reads {
    Reads {
        refused: refused.iter().map(|ehr| (*ehr).to_owned()).collect(),
        asked: AtomicUsize::new(0),
    }
}

#[tokio::test]
async fn a_practitioner_never_sees_the_tasks_of_an_ehr_the_cdr_refuses_their_token() {
    if !admitted("a_practitioner_never_sees_the_tasks_of_an_ehr_the_cdr_refuses_their_token") {
        return;
    }
    let (stores, _key_ids) = case().await;
    let reads = refusing(&[EHRS[1]]);
    let recheck = answers(true);
    let roles = [nurse_role()];
    let all = read_by(
        &stores,
        &reads,
        (Compartment::Every, true),
        &recheck,
        &roles,
        (None, 10),
    )
    .await;
    assert_eq!(
        BTreeSet::from([execution_of(0).to_string(), execution_of(2).to_string()]),
        executions(&all).into_iter().collect::<BTreeSet<_>>(),
        "the refused EHR's task is not shown"
    );
    assert_eq!(
        (3, None),
        (total(&all), all.next),
        "the count is an upper bound that no CDR restriction lowers"
    );
    assert_eq!(
        3,
        reads.asked.load(Ordering::SeqCst),
        "each EHR of the request is asked about once"
    );

    let mut paged = Vec::new();
    let mut from = None;
    let mut read = 0;
    loop {
        let one = read_by(
            &stores,
            &reads,
            (Compartment::Every, false),
            &recheck,
            &roles,
            (from, 1),
        )
        .await;
        paged.extend(executions(&one));
        read += 1;
        assert!(read <= 3, "the continuation ends");
        from = one.next;
        if from.is_none() {
            break;
        }
    }
    assert_eq!(
        executions(&all),
        paged,
        "the pages are the list in its order"
    );
}

#[tokio::test]
async fn a_short_page_is_refilled_for_at_most_five_slices_then_answers_with_its_continuation() {
    if !admitted(
        "a_short_page_is_refilled_for_at_most_five_slices_then_answers_with_its_continuation",
    ) {
        return;
    }
    let (stores, _key_ids) = case().await;
    let mut ehrs: Vec<String> = EHRS.iter().map(|ehr| (*ehr).to_owned()).collect();
    for index in EHRS.len()..8 {
        let ehr = format!("3b1f6a52-2c4d-4e8f-9a1b-0c2d3e4f5b{index:02}");
        execute(&stores.application, (&work_plan(), AT), index, &ehr).await;
        ehrs.push(ehr);
    }
    let refused: Vec<&str> = ehrs.iter().map(String::as_str).collect();
    let reads = refusing(&refused);
    let recheck = answers(true);
    let roles = [nurse_role()];
    let first = read_by(
        &stores,
        &reads,
        (Compartment::Every, false),
        &recheck,
        &roles,
        (None, 1),
    )
    .await;
    assert_eq!(
        (Vec::<String>::new(), Some(SLICES)),
        (executions(&first), first.next.map(|next| next.considered)),
        "after {SLICES} slices of unreadable tasks the page answers short with its continuation"
    );
    let rest = read_by(
        &stores,
        &reads,
        (Compartment::Every, false),
        &recheck,
        &roles,
        (first.next, 1),
    )
    .await;
    assert_eq!(
        (true, SLICES, None),
        (rest.entries.is_empty(), rest.offset, rest.next),
        "the last three tasks are unreadable and the continuation ends"
    );
    let readable = refusing(&refused[1..]);
    let shown = read_by(
        &stores,
        &readable,
        (Compartment::Every, false),
        &recheck,
        &roles,
        (None, 8),
    )
    .await;
    assert_eq!(
        vec![execution_of(0).to_string()],
        executions(&shown),
        "one readable EHR among eight shows its one task"
    );
}

/// The query of the nurse over `readable`, uncounted, a page of 10.
async fn over_the_cdr<C>(
    stores: &crate::settings_e2e::Stores,
    readable: &CdrReadable<'_, C>,
) -> Page
where
    C: ferrotask_engine::cdr::CdrPort + Clone + Send + Sync + 'static,
    C::Error: Send + Sync,
{
    let me = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let roles = [nurse_role()];
    worklist::query(
        stores.application.pool(),
        readable,
        &answers(true),
        Query {
            filter: &no_filter(),
            viewer: Viewer {
                party: &me,
                roles: &roles,
            },
            from: None,
            limit: 10,
            subject: "worklist-caller",
            kek: &kek(),
            compartment: Compartment::Every,
            count: false,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_cdr_is_asked_once_per_ehr_under_the_caller_s_port_and_its_answer_reused() {
    if !admitted("the_cdr_is_asked_once_per_ehr_under_the_caller_s_port_and_its_answer_reused") {
        return;
    }
    let (stores, _key_ids) = case().await;
    let server = wiremock::MockServer::start().await;
    for (index, ehr) in EHRS.iter().enumerate() {
        let status = if index == 1 { 404 } else { 200 };
        let body = format!(
            r#"{{"system_id":{{"value":"9624982A-9F42-41A5-9318-AE13D5F5031F"}},"ehr_id":{{"value":"{ehr}"}},"ehr_status":{{"id":{{"_type":"OBJECT_VERSION_ID","value":"8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1"}},"namespace":"local","type":"EHR_STATUS"}},"ehr_access":{{"id":{{"_type":"OBJECT_VERSION_ID","value":"59a8d0ac-140e-4feb-b2d6-af99f8e68af8::cdr.example::1"}},"namespace":"local","type":"EHR_ACCESS"}},"time_created":{{"value":"2026-12-11T09:00:00+01:00"}}}}"#
        );
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(format!("/ehr/{ehr}")))
            .respond_with(
                wiremock::ResponseTemplate::new(status).set_body_raw(body, "application/json"),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let config = ferrotask_cdr::adapter::Config::new(
        ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap(),
    );
    let url = url::Url::parse(&server.uri()).unwrap();
    let cdr = ferrotask_cdr::adapter::ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        openehr_its::rest::client::Credentials::bearer("caller-token"),
    )
    .unwrap();
    let answers = ReadAnswers::default();
    let readable = CdrReadable {
        cdr: &cdr,
        answers: &answers,
        subject: "worklist-caller",
    };
    for request in ["first", "second"] {
        let page = over_the_cdr(&stores, &readable).await;
        assert_eq!(
            BTreeSet::from([execution_of(0).to_string(), execution_of(2).to_string()]),
            executions(&page).into_iter().collect::<BTreeSet<_>>(),
            "{request}: an EHR the caller's token does not read answers 404 and its task is left out"
        );
    }
    server.verify().await;
}

// NOTE: docs/architecture.md section 16 (#930): with half the EHRs unreadable, a page of 20 is read from about two slices; its p99 is recorded on #917.
#[tokio::test]
async fn a_page_of_20_with_half_the_ehrs_unreadable_is_timed_at_50_000_executions() {
    if !admitted("a_page_of_20_with_half_the_ehrs_unreadable_is_timed_at_50_000_executions")
        || !timed_enabled()
    {
        return;
    }
    let stores = stores().await;
    approve(&stores, &work_plan()).await;
    executed(&stores.application, 0, 50_000).await;
    let refused: Vec<String> = (0..50_000)
        .step_by(2)
        .map(|index| format!("6d3f8c74-4e6f-4a01-9c3d-{index:012x}"))
        .collect();
    let reads = Reads {
        refused: refused.into_iter().collect(),
        asked: AtomicUsize::new(0),
    };
    let recheck = answers(true);
    let roles = [nurse_role()];
    let mut took = Vec::with_capacity(P99_SAMPLES);
    for _ in 0..P99_SAMPLES {
        let started = std::time::Instant::now();
        let found = read_by(
            &stores,
            &reads,
            (Compartment::Every, false),
            &recheck,
            &roles,
            (None, 20),
        )
        .await;
        took.push(started.elapsed());
        assert_eq!(20, found.entries.len());
    }
    eprintln!(
        "worklist half unreadable executions=50000 p99={:?}",
        p99(&took).unwrap()
    );
}
