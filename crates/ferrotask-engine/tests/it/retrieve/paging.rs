// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The paged read of CDS 3.0.0 draft master06, "Paging": a compiled query
//! whose result is larger than one page arrives whole, page by page from
//! offset 0 until a short page.

use ferrotask_engine::cdr::{
    Column, EhrId, PAGE_ROWS, Query, QueryRequest, Rows, StoredQuery, query_all,
};
use ferrotask_testkit::cdr::{Call, FixtureCdr};
use serde_json::value::RawValue;

const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

fn rows(count: u32) -> Rows {
    Rows {
        columns: vec![Column {
            name: "uid".to_owned(),
            path: None,
        }],
        rows: (0..count)
            .map(|n| vec![RawValue::from_string(format!("\"version-{n:05}\"")).unwrap()])
            .collect(),
    }
}

fn request(query: &Query) -> QueryRequest {
    let mut request = QueryRequest::new(query.clone());
    request.ehr = Some(EhrId::new(EHR));
    request
}

#[tokio::test]
async fn a_result_larger_than_one_page_arrives_whole() {
    let query = StoredQuery::named("SELECT e FROM EHR e -- 5a")
        .query()
        .clone();
    let total = PAGE_ROWS * 2 + 500;
    let cdr = FixtureCdr::default().with_rows(&query, Some(&EhrId::new(EHR)), rows(total));
    let read = query_all(&cdr, &request(&query)).await.unwrap();
    assert_eq!(
        usize::try_from(total).unwrap(),
        read.rows.len(),
        "every row arrives"
    );
    assert_eq!(
        "\"version-02499\"",
        read.rows.last().unwrap()[0].get(),
        "in the order the pages follow"
    );
    let pages: Vec<(Option<u32>, Option<u32>)> = cdr
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Query(request) => Some((request.offset, request.fetch)),
            _ => None,
        })
        .collect();
    assert_eq!(
        vec![
            (Some(0), Some(PAGE_ROWS)),
            (Some(PAGE_ROWS), Some(PAGE_ROWS)),
            (Some(PAGE_ROWS * 2), Some(PAGE_ROWS)),
        ],
        pages,
        "pages from offset 0, ending at the short page"
    );
}

#[tokio::test]
async fn a_result_of_exactly_one_page_reads_one_empty_page_more() {
    let query = StoredQuery::named("SELECT e FROM EHR e -- 5b")
        .query()
        .clone();
    let cdr = FixtureCdr::default().with_rows(&query, Some(&EhrId::new(EHR)), rows(PAGE_ROWS));
    let read = query_all(&cdr, &request(&query)).await.unwrap();
    assert_eq!(usize::try_from(PAGE_ROWS).unwrap(), read.rows.len());
    assert_eq!(2, cdr.calls().len(), "a full page asks for the next");
}

#[tokio::test]
async fn a_failed_page_fails_the_read() {
    let query = StoredQuery::named("SELECT e FROM EHR e -- 5c")
        .query()
        .clone();
    let cdr = FixtureCdr::default();
    assert!(
        query_all(&cdr, &request(&query)).await.is_err(),
        "an unanswered query is no empty result"
    );
}
