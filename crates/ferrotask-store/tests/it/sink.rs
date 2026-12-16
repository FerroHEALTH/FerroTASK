// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The published-head sink: in segments, append only, every record read
//! back in order, a torn final line skipped and never wedging the next
//! append, in a directory and in an S3 bucket with object lock in
//! compliance mode.

use std::io::Write as _;

use ferrohealth_secret::secret::Secret;
use ferrotask_store::signed_time::SignedTime;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::sink::object_lock::{ObjectLockConfig, ObjectLockSink};
use ferrotask_store::sink::record::{HeadKind, HeadRecord, JournalRecord, Record, SegmentRecord};
use ferrotask_store::sink::{Sink, SinkError, TornLine};
use ferrotask_testkit::object_store::object_store;
use jiff::Timestamp;

use crate::support::admitted;

fn at(seconds: i64) -> SignedTime {
    SignedTime::try_from(Timestamp::from_second(seconds).unwrap()).unwrap()
}

/// A segment opened `opened` seconds after a fixed instant in 2096, so an
/// object store takes its retain-until date as a future one.
fn segment(opened: i64) -> SegmentRecord {
    SegmentRecord {
        opened_at: at(EPOCH + opened),
        retain_until: at(EPOCH + opened + 86_400),
    }
}

/// A fixed instant in 2096.
const EPOCH: i64 = 4_000_000_000;

fn journal(seq: i64) -> Record {
    Record::Journal(JournalRecord {
        seq,
        prev_hash: (seq > 1).then_some([u8::try_from(seq - 1).unwrap(); 32]),
        entry_hash: [u8::try_from(seq).unwrap(); 32],
        entry: format!("{{\"seq\":{seq}}}").into_bytes(),
        signature: vec![0xc2, 0x00],
        key_id: [7; 32],
        signature_algorithm: "openpgp-v6-id30".to_owned(),
        hash_algorithm: "sha-256".to_owned(),
    })
}

fn head(root: u8) -> Record {
    Record::Head(HeadRecord {
        head_kind: HeadKind::Checkpoint,
        frame: vec![root],
        signature: vec![0xc2, 0x01],
        key_id: [8; 32],
        signature_algorithm: "openpgp-v6-id30".to_owned(),
        hash_algorithm: "sha-256".to_owned(),
        merkle_root: [root; 32],
    })
}

/// Writes two segments and reads them back, through either backend.
async fn segments_hold_their_records_in_order(sink: &Sink) {
    assert!(
        matches!(sink.append(&journal(1)).await, Err(SinkError::NoSegment)),
        "nothing is written before a segment opens"
    );
    sink.open_segment(segment(1_000)).await.unwrap();
    sink.append(&journal(1)).await.unwrap();
    sink.append(&head(1)).await.unwrap();
    assert!(
        matches!(
            sink.append(&Record::Segment(segment(1_500))).await,
            Err(SinkError::SegmentRecord)
        ),
        "a segment opens only through open_segment"
    );
    assert!(
        matches!(
            sink.open_segment(segment(1_000)).await,
            Err(SinkError::SegmentOrder { .. })
        ),
        "a segment opens after the newest"
    );
    sink.open_segment(segment(2_000)).await.unwrap();
    sink.append(&journal(2)).await.unwrap();
    sink.append(&head(2)).await.unwrap();

    assert_eq!(
        vec![segment(1_000), segment(2_000)],
        sink.segments().await.unwrap(),
        "the segments, oldest first"
    );
    let records = sink.records().await.unwrap();
    assert_eq!(
        vec![journal(1), head(1), journal(2), head(2)],
        records.records,
        "every record in order, the segment records left out"
    );
    assert!(records.torn.is_empty(), "nothing is torn");
    assert_eq!(
        Some((2, [2; 32])),
        sink.highest_journal().await.unwrap(),
        "the highest journal entry"
    );
    assert_eq!(
        Some(journal(1)),
        sink.journal_at(1).await.unwrap().map(Record::Journal)
    );
    assert_eq!(None, sink.journal_at(3).await.unwrap(), "no entry at 3");
    assert_eq!(
        Some(head(2)),
        sink.latest_head().await.unwrap().map(Record::Head),
        "the newest head"
    );
}

#[tokio::test]
async fn a_file_sink_holds_its_segments_in_order() {
    let directory = tempfile::tempdir().unwrap();
    let sink = Sink::File(FileSink::new(directory.path()));
    segments_hold_their_records_in_order(&sink).await;
    let mut files: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        vec![
            format!("{:020}.jsonl", (EPOCH + 1_000) * 1_000_000),
            format!("{:020}.jsonl", (EPOCH + 2_000) * 1_000_000)
        ],
        files,
        "one file per segment, named by its opening"
    );
}

#[tokio::test]
async fn a_torn_final_line_is_skipped_and_the_next_append_goes_on() {
    let directory = tempfile::tempdir().unwrap();
    let sink = Sink::File(FileSink::new(directory.path()));
    sink.open_segment(segment(1_000)).await.unwrap();
    sink.append(&journal(1)).await.unwrap();
    let path = directory
        .path()
        .join(format!("{:020}.jsonl", (EPOCH + 1_000) * 1_000_000));
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(br#"{"kind":"journal","seq":2,"prev"#)
        .unwrap();
    drop(file);

    let records = sink.records().await.unwrap();
    assert_eq!(
        vec![journal(1)],
        records.records,
        "the torn line is skipped"
    );
    assert_eq!(
        vec![TornLine {
            segment: path.display().to_string(),
            line: 2
        }],
        records.torn,
        "and counted"
    );

    sink.append(&journal(2)).await.unwrap();
    let records = sink.records().await.unwrap();
    assert_eq!(
        vec![journal(1), journal(2)],
        records.records,
        "the next append is read after the torn line"
    );
    assert_eq!(1, records.torn.len(), "the torn line stays counted");
    assert_eq!(Some((2, [2; 32])), sink.highest_journal().await.unwrap());
}

#[tokio::test]
async fn a_file_that_does_not_open_with_its_segment_record_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("00000000001000000000.jsonl"),
        [journal(1).to_line().unwrap(), b"\n".to_vec()].concat(),
    )
    .unwrap();
    let sink = Sink::File(FileSink::new(directory.path()));
    assert!(
        matches!(sink.records().await, Err(SinkError::SegmentStart { .. })),
        "a segment starts with its segment record"
    );
}

/// TLS 1.3 over the family provider, trusting the PEM roots of `ca`.
fn tls(ca: Option<&str>) -> std::sync::Arc<rustls::ClientConfig> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject as _;

    let mut roots = rustls::RootCertStore::empty();
    for certificate in ca
        .map(|pem| CertificateDer::pem_slice_iter(pem.as_bytes()))
        .into_iter()
        .flatten()
    {
        roots.add(certificate.unwrap()).unwrap();
    }
    std::sync::Arc::new(
        rustls::ClientConfig::builder_with_provider(ferrohealth_server::tls::provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

#[test]
fn an_object_lock_sink_is_reached_over_https_only() {
    let config = |endpoint: &str, prefix: &str| ObjectLockConfig {
        endpoint: endpoint.parse().unwrap(),
        bucket: "ferrotask-sink".to_owned(),
        prefix: prefix.to_owned(),
        region: "us-east-1".to_owned(),
        access_key_id: "access".to_owned(),
        secret_access_key: Secret::new("secret"),
        tls: tls(None),
        keep: None,
    };
    assert!(
        matches!(
            ObjectLockSink::new(config("http://localhost:9000/", "heads")),
            Err(SinkError::Config { .. })
        ),
        "plain HTTP is refused"
    );
    assert!(
        matches!(
            ObjectLockSink::new(config("https://localhost:9000/", "Heads/../x")),
            Err(SinkError::Config { .. })
        ),
        "a prefix outside the rule is refused"
    );
    ObjectLockSink::new(config("https://localhost:9000/", "tenant-a/heads")).unwrap();
}

#[tokio::test]
async fn an_object_lock_sink_holds_its_segments_locked_in_compliance_mode() {
    if !admitted("an_object_lock_sink_holds_its_segments_locked_in_compliance_mode") {
        return;
    }
    let store = object_store().await.unwrap();
    let sink = ObjectLockSink::new(ObjectLockConfig {
        endpoint: store.endpoint().parse().unwrap(),
        bucket: store.bucket().to_owned(),
        prefix: "heads".to_owned(),
        region: store.region().to_owned(),
        access_key_id: store.access_key_id().to_owned(),
        secret_access_key: Secret::new(store.secret_access_key()),
        tls: tls(Some(store.ca())),
        keep: None,
    })
    .unwrap();
    let sink = Sink::ObjectLock(Box::new(sink));
    segments_hold_their_records_in_order(&sink).await;
    let Sink::ObjectLock(object_lock) = &sink else {
        panic!("the sink was built as an object-lock sink")
    };
    let retention = object_lock.newest_retention().await.unwrap();
    assert_eq!(3, retention.len(), "the segment record and two records");
    for lock in retention {
        assert_eq!(
            "COMPLIANCE", lock.mode,
            "every object is locked in compliance mode"
        );
        assert_eq!(
            segment(2_000).retain_until.timestamp(),
            lock.retain_until,
            "until its segment's retain-until date"
        );
    }
}
