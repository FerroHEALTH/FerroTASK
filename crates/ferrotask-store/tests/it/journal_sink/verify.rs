// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The verify step over the sink's journal chain (`docs/architecture.md`
//! section 8.5, "Verification"): it starts at the anchor that opens the
//! oldest remaining segment and fails on a segment missing out of order, a
//! remaining chain with no covering anchor, an altered entry, an entry
//! without its time and a sink that lost the newest entries the store
//! published.

use std::path::{Path, PathBuf};

use ferrotask_store::verify::{Finding, RecordVerifier, Report};

use super::*;

/// An anchor verifier that holds no key: these stores sign no anchor or
/// head checkpoint.
struct NoAnchorKeys;

impl RecordVerifier for NoAnchorKeys {
    fn verifies(&self, _: &[u8], _: &[u8], _: &[u8]) -> bool {
        false
    }
}

/// The segment files of the sink in `directory`, oldest first.
fn segment_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    files
}

/// Rewrites `file` without the journal entries `drop` selects.
fn without_entries(file: &Path, drop: impl Fn(i64) -> bool) {
    let text = std::fs::read_to_string(file).unwrap();
    let mut kept = String::new();
    for line in text.lines() {
        let keep = match Record::from_line(line.as_bytes()).unwrap() {
            Record::Journal(journal) => !drop(journal.seq),
            Record::Head(_) | Record::Segment(_) => true,
        };
        if keep {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    std::fs::write(file, kept).unwrap();
}

/// A store and a sink of four segments: the first, and one opened by each
/// of three segment anchors, each followed by a setting.
struct Anchored {
    _postgres: ferrotask_testkit::containers::Postgres,
    signing: Store,
    directory: TempDir,
    sink: Sink,
    anchors: Vec<i64>,
}

async fn anchored() -> Anchored {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (directory, sink) = sink();
    commit(&store, application(), &setting(0), UNREAD)
        .await
        .unwrap();
    publish(store.pool(), &sink, POLICY).await.unwrap();
    let mut anchors = Vec::new();
    for n in 1..=3 {
        let view = SinkView {
            highest: highest(&sink).await,
            writable: true,
        };
        let anchored = anchor(signing.pool(), &sink, signer(), view, POLICY, None)
            .await
            .unwrap();
        anchors.push(anchored.anchor.seq);
        let view = SinkView {
            highest: highest(&sink).await,
            writable: true,
        };
        commit(&store, application(), &setting(n), view)
            .await
            .unwrap();
        publish(store.pool(), &sink, POLICY).await.unwrap();
    }
    assert_eq!(4, segment_files(directory.path()).len());
    Anchored {
        _postgres: postgres,
        signing,
        directory,
        sink,
        anchors,
    }
}

#[tokio::test]
async fn a_sink_whose_oldest_segment_expired_verifies_from_the_oldest_remaining_anchor() {
    if !admitted("a_sink_whose_oldest_segment_expired_verifies_from_the_oldest_remaining_anchor") {
        return;
    }
    let case = anchored().await;
    std::fs::remove_file(&segment_files(case.directory.path())[0]).unwrap();
    let report = verified(case.signing.pool(), &case.sink, &NoAnchorKeys).await;
    assert_eq!(Vec::<Finding>::new(), report.findings);
    let newest = highest(&case.sink).await.unwrap().seq;
    assert_eq!(
        usize::try_from(newest - case.anchors[0] + 1).unwrap(),
        report.journal,
        "every entry from the oldest remaining anchor"
    );
}

#[tokio::test]
async fn a_segment_missing_out_of_order_does_not_verify() {
    if !admitted("a_segment_missing_out_of_order_does_not_verify") {
        return;
    }
    let case = anchored().await;
    std::fs::remove_file(&segment_files(case.directory.path())[2]).unwrap();
    let report = verified(case.signing.pool(), &case.sink, &NoAnchorKeys).await;
    assert!(
        matches!(
            report.findings.as_slice(),
            [Finding::Journal(ChainError::Gap { found, .. })] if *found == case.anchors[2]
        ),
        "{:?}",
        report.findings
    );
}

#[tokio::test]
async fn a_remaining_chain_with_no_covering_anchor_does_not_verify() {
    if !admitted("a_remaining_chain_with_no_covering_anchor_does_not_verify") {
        return;
    }
    let case = anchored().await;
    let files = segment_files(case.directory.path());
    std::fs::remove_file(&files[0]).unwrap();
    let opening = case.anchors[0];
    without_entries(&files[1], |seq| seq == opening);
    let report = verified(case.signing.pool(), &case.sink, &NoAnchorKeys).await;
    assert_eq!(
        vec![Finding::Journal(ChainError::NoAnchor(opening + 1))],
        report.findings
    );
}

/// A store with one published entry and a sink that holds it and `then`.
async fn appended_to(then: impl FnOnce(&JournalRecord) -> JournalRecord) -> Report {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await.unwrap();
    let below = sink
        .records()
        .await
        .unwrap()
        .journal()
        .find(|journal| journal.seq == first.seq)
        .cloned()
        .unwrap();
    sink.append(&Record::Journal(then(&below))).await.unwrap();
    verified(signing.pool(), &sink, &NoAnchorKeys).await
}

#[tokio::test]
async fn an_altered_entry_does_not_verify() {
    if !admitted("an_altered_entry_does_not_verify") {
        return;
    }
    let report = appended_to(|below| {
        let mut altered = record(
            application(),
            "application",
            below.seq + 1,
            Some(below.entry_hash),
            &setting(2),
        );
        let text = String::from_utf8(altered.entry).unwrap();
        altered.entry = text
            .replace(r#""proposer":"a2""#, r#""proposer":"z2""#)
            .into_bytes();
        altered.entry_hash = Sha256::digest(&altered.entry).into();
        altered
    })
    .await;
    assert!(
        matches!(
            report.findings.as_slice(),
            [Finding::Journal(ChainError::Refused {
                refusal: Refusal::Signature,
                ..
            })]
        ),
        "{:?}",
        report.findings
    );
}

#[tokio::test]
async fn an_entry_without_the_time_of_its_change_does_not_verify() {
    if !admitted("an_entry_without_the_time_of_its_change_does_not_verify") {
        return;
    }
    let mut seq = 0;
    let report = appended_to(|below| {
        seq = below.seq + 1;
        timed_record(
            application(),
            "application",
            seq,
            Some(below.entry_hash),
            "",
            &setting(2),
        )
    })
    .await;
    assert_eq!(
        vec![Finding::Journal(ChainError::Refused {
            seq,
            refusal: Refusal::Frame,
        })],
        report.findings
    );
}

#[tokio::test]
async fn a_sink_without_the_newest_published_entries_does_not_verify() {
    if !admitted("a_sink_without_the_newest_published_entries_does_not_verify") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let kept = highest_after_publish(&store, &sink).await.unwrap().seq;
    let view = SinkView {
        highest: highest(&sink).await,
        writable: true,
    };
    commit(&store, application(), &setting(2), view)
        .await
        .unwrap();
    let lost = highest_after_publish(&store, &sink).await.unwrap().seq;
    for file in segment_files(directory.path()) {
        without_entries(&file, |seq| seq == lost);
    }
    let report = verified(signing.pool(), &sink, &NoAnchorKeys).await;
    assert_eq!(
        vec![Finding::JournalTruncated {
            published: lost,
            sink_last: Some(kept),
        }],
        report.findings
    );
}
