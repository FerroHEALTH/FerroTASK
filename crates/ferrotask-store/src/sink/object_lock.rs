// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The published-head sink as an S3 object store with object lock in
//! compliance mode (`docs/architecture.md` section 8.5).
//!
//! Each record is one object, `<prefix>/<segment>/<n>.json`: the segment is
//! its opening time in microseconds, twenty digits, and `n` the record's
//! place in it, twelve digits, the segment's own record at 0. Every object
//! is written once (`If-None-Match: *`) with the segment's retain-until
//! date in `COMPLIANCE` mode, so no one deletes or overwrites it before
//! that date, and the bucket's lifecycle rule deletes it after. The
//! requests are signed with AWS Signature Version 4 and sent over the TLS
//! configuration the caller built from the family's outbound TLS table:
//! TLS 1.3 over the family provider, offering X25519MLKEM768 first (section
//! 26.3), with the server verified and checked for revocation.
//! No specification governs the layout: our own design, on the Amazon S3
//! API's `PutObject`, `GetObject`, `HeadObject` and `ListObjectsV2`.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ferrohealth_secret::secret::Secret;
use http::{HeaderValue, Method, StatusCode};
use jiff::Timestamp;
use reqsign_aws_v4::{Credential, RequestSigner, StaticCredentialProvider};
use reqsign_core::{Context, Signer};
use reqsign_crypto_rustcrypto::RustCryptoProvider;
use reqwest::Url;
use sha2::{Digest as _, Sha256};

use crate::sink::record::{Record, SegmentRecord};
use crate::sink::{Records, SinkError, TornLine};

/// The lock mode every object is written in.
const LOCK_MODE: &str = "COMPLIANCE";

/// How an object-lock sink is reached.
pub struct ObjectLockConfig {
    /// The `https` endpoint of the S3 API; the bucket follows it in the
    /// path.
    pub endpoint: Url,
    /// The bucket, created with object lock enabled.
    pub bucket: String,
    /// The key prefix of the sink's objects: lower-case letters, digits
    /// and `-`, in `/`-separated parts.
    pub prefix: String,
    /// The signing region.
    pub region: String,
    /// The access key id.
    pub access_key_id: String,
    /// The secret access key.
    pub secret_access_key: Secret,
    /// The TLS of every call, the endpoint's roots and the client identity.
    pub tls: Arc<rustls::ClientConfig>,
    /// What keeps the endpoint cleared for revocation, held for as long as
    /// the sink lives.
    pub keep: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

impl std::fmt::Debug for ObjectLockConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectLockConfig")
            .field("endpoint", &self.endpoint.as_str())
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// The lock an object carries, as `HeadObject` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectRetention {
    /// The lock mode, `COMPLIANCE` for every object this sink writes.
    pub mode: String,
    /// The retain-until date.
    pub retain_until: Timestamp,
}

/// The published-head sink in an S3 bucket with object lock.
pub struct ObjectLockSink {
    client: reqwest::Client,
    _keep: Option<Arc<dyn std::any::Any + Send + Sync>>,
    signer: Signer<Credential>,
    endpoint: Url,
    bucket: String,
    prefix: String,
}

impl std::fmt::Debug for ObjectLockSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectLockSink")
            .field("endpoint", &self.endpoint.as_str())
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl ObjectLockSink {
    /// Builds the sink's client from `config`.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::Config`] for an endpoint that is not `https`, a
    /// bucket or prefix outside the rule, and [`SinkError::Transport`] when
    /// the client cannot be built.
    pub fn new(config: ObjectLockConfig) -> Result<Self, SinkError> {
        if config.endpoint.scheme() != "https" {
            return Err(SinkError::Config {
                rule: "the object store endpoint must be https",
            });
        }
        if !name(&config.bucket, false) {
            return Err(SinkError::Config {
                rule: "the bucket is lower-case letters, digits and -",
            });
        }
        if !name(&config.prefix, true) {
            return Err(SinkError::Config {
                rule: "the prefix is lower-case letters, digits and - in /-separated parts",
            });
        }
        let client = reqwest::Client::builder()
            .https_only(true)
            .tls_backend_preconfigured(rustls::ClientConfig::clone(&config.tls))
            .build()
            .map_err(SinkError::Transport)?;
        let signer = Signer::new(
            Context::new().with_crypto(RustCryptoProvider::new()),
            StaticCredentialProvider::new(&config.access_key_id, config.secret_access_key.expose()),
            RequestSigner::new("s3", &config.region),
        );
        Ok(Self {
            client,
            _keep: config.keep,
            signer,
            endpoint: config.endpoint,
            bucket: config.bucket,
            prefix: config.prefix,
        })
    }

    /// The URL of `key` in the bucket.
    fn url(&self, key: &str) -> Result<Url, SinkError> {
        self.endpoint
            .join(&format!("{}/{key}", self.bucket))
            .map_err(|_bad_key| SinkError::Config {
                rule: "the endpoint must take the bucket and key as a path",
            })
    }

    /// Signs and sends a request.
    async fn send(
        &self,
        method: Method,
        url: Url,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
        operation: &'static str,
    ) -> Result<reqwest::Response, SinkError> {
        let mut request = http::Request::builder()
            .method(method)
            .uri(url.as_str())
            .header("x-amz-content-sha256", hex::encode(Sha256::digest(&body)));
        for (name, value) in headers {
            let value =
                HeaderValue::from_str(&value).map_err(|_not_a_header| SinkError::Config {
                    rule: "a header value must be visible ASCII",
                })?;
            request = request.header(name, value);
        }
        let (mut parts, ()) = request
            .body(())
            .map_err(|source| SinkError::Request { operation, source })?
            .into_parts();
        self.signer
            .sign(&mut parts, None)
            .await
            .map_err(|source| SinkError::Sign { operation, source })?;
        let request = reqwest::Request::try_from(http::Request::from_parts(parts, body))
            .map_err(SinkError::Transport)?;
        self.client
            .execute(request)
            .await
            .map_err(SinkError::Transport)
    }

    /// Writes `record` as the object `key`, locked until `retain_until`.
    async fn put(
        &self,
        key: &str,
        record: &Record,
        retain_until: Timestamp,
    ) -> Result<(), SinkError> {
        let body = record.to_line().map_err(SinkError::Encode)?;
        let checksum = STANDARD.encode(Sha256::digest(&body));
        let until = retain_until.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        let response = self
            .send(
                Method::PUT,
                self.url(key)?,
                vec![
                    ("content-type", "application/json".to_owned()),
                    ("if-none-match", "*".to_owned()),
                    ("x-amz-sdk-checksum-algorithm", "SHA256".to_owned()),
                    ("x-amz-checksum-sha256", checksum),
                    ("x-amz-object-lock-mode", LOCK_MODE.to_owned()),
                    ("x-amz-object-lock-retain-until-date", until),
                ],
                body,
                "PutObject",
            )
            .await?;
        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => Err(SinkError::Exists {
                key: key.to_owned(),
            }),
            status => Err(SinkError::Status {
                operation: "PutObject",
                status,
            }),
        }
    }

    /// Reads the object `key`.
    async fn get(&self, key: &str) -> Result<Vec<u8>, SinkError> {
        let response = self
            .send(
                Method::GET,
                self.url(key)?,
                Vec::new(),
                Vec::new(),
                "GetObject",
            )
            .await?;
        if !response.status().is_success() {
            return Err(SinkError::Status {
                operation: "GetObject",
                status: response.status(),
            });
        }
        Ok(response
            .bytes()
            .await
            .map_err(SinkError::Transport)?
            .to_vec())
    }

    /// Lists every key under `prefix`, in key order.
    async fn list(&self, prefix: &str) -> Result<Vec<String>, SinkError> {
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut url = self.url("")?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("list-type", "2");
                query.append_pair("prefix", prefix);
                if let Some(token) = &token {
                    query.append_pair("continuation-token", token);
                }
            }
            let response = self
                .send(Method::GET, url, Vec::new(), Vec::new(), "ListObjectsV2")
                .await?;
            if !response.status().is_success() {
                return Err(SinkError::Status {
                    operation: "ListObjectsV2",
                    status: response.status(),
                });
            }
            let text = response.text().await.map_err(SinkError::Transport)?;
            let page: ListBucketResult = quick_xml::de::from_str(&text).map_err(SinkError::List)?;
            keys.extend(page.contents.into_iter().map(|object| object.key));
            match (page.is_truncated, page.next_continuation_token) {
                (true, Some(next)) => token = Some(next),
                (true, None) => {
                    return Err(SinkError::Config {
                        rule: "a truncated listing must name its continuation token",
                    });
                }
                (false, _) => break,
            }
        }
        keys.sort();
        Ok(keys)
    }

    /// The segment prefixes, oldest first, each with its keys.
    async fn segment_keys(&self) -> Result<Vec<Vec<String>>, SinkError> {
        let root = format!("{}/", self.prefix);
        let mut segments: Vec<Vec<String>> = Vec::new();
        let mut current: Option<String> = None;
        for key in self.list(&root).await? {
            let Some((segment, _object)) = key
                .strip_prefix(&root)
                .and_then(|rest| rest.split_once('/'))
            else {
                continue;
            };
            if current.as_deref() != Some(segment) {
                current = Some(segment.to_owned());
                segments.push(Vec::new());
            }
            if let Some(keys) = segments.last_mut() {
                keys.push(key.clone());
            }
        }
        Ok(segments)
    }

    /// Opens a segment at `segment.opened_at`, which must be after the
    /// newest segment's opening.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentOrder`] for an opening not after the
    /// newest one, and the failure of a request.
    pub async fn open_segment(&self, segment: SegmentRecord) -> Result<(), SinkError> {
        if let Some(newest) = self.segments().await?.last()
            && newest.opened_at >= segment.opened_at
        {
            return Err(SinkError::SegmentOrder {
                newest: newest.opened_at,
                opened_at: segment.opened_at,
            });
        }
        let key = format!(
            "{}/{:020}/{:012}.json",
            self.prefix,
            segment.opened_at.as_microsecond(),
            0
        );
        self.put(
            &key,
            &Record::Segment(segment),
            segment.retain_until.timestamp(),
        )
        .await
    }

    /// Appends `record` to the newest segment, locked until the segment's
    /// retain-until date.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentRecord`] for a segment record,
    /// [`SinkError::NoSegment`] while no segment is open,
    /// [`SinkError::Exists`] when another writer took the record's place,
    /// and the failure of a request.
    pub async fn append(&self, record: &Record) -> Result<(), SinkError> {
        if matches!(record, Record::Segment(_)) {
            return Err(SinkError::SegmentRecord);
        }
        let keys = self
            .segment_keys()
            .await?
            .pop()
            .ok_or(SinkError::NoSegment)?;
        let first = keys.first().ok_or(SinkError::NoSegment)?;
        let segment = self.segment_of(first).await?;
        let place = keys.len();
        let key = format!(
            "{}/{:020}/{place:012}.json",
            self.prefix,
            segment.opened_at.as_microsecond()
        );
        self.put(&key, record, segment.retain_until.timestamp())
            .await
    }

    /// Reads the segment record at `key`.
    async fn segment_of(&self, key: &str) -> Result<SegmentRecord, SinkError> {
        match Record::from_line(&self.get(key).await?) {
            Ok(Record::Segment(segment)) => Ok(segment),
            Ok(_) | Err(_) => Err(SinkError::SegmentStart {
                segment: key.into(),
            }),
        }
    }

    /// Returns every segment's opening record, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentStart`] for a segment whose first object
    /// is no segment record, and the failure of a request.
    pub async fn segments(&self) -> Result<Vec<SegmentRecord>, SinkError> {
        let mut segments = Vec::new();
        for keys in self.segment_keys().await? {
            if let Some(first) = keys.first() {
                segments.push(self.segment_of(first).await?);
            }
        }
        Ok(segments)
    }

    /// Reads every record of every segment, oldest first.
    ///
    /// # Errors
    ///
    /// As [`ObjectLockSink::segments`].
    pub async fn records(&self) -> Result<Records, SinkError> {
        let mut read = Records::default();
        for keys in self.segment_keys().await? {
            for (index, key) in keys.iter().enumerate() {
                let record = Record::from_line(&self.get(key).await?);
                match (index, record) {
                    (0, Ok(Record::Segment(_))) => {}
                    (0, _) => {
                        return Err(SinkError::SegmentStart {
                            segment: key.into(),
                        });
                    }
                    (_, Ok(record)) if !matches!(record, Record::Segment(_)) => {
                        read.records.push(record);
                    }
                    (_, Ok(_) | Err(_)) => read.torn.push(TornLine {
                        segment: key.clone(),
                        line: index,
                    }),
                }
            }
        }
        Ok(read)
    }

    /// Returns the last record of the newest segment that holds one: one
    /// listing and one read, and one read more for each torn object after it.
    ///
    /// # Errors
    ///
    /// Returns the failure of a request.
    pub async fn last(&self) -> Result<Option<Record>, SinkError> {
        last_of(self.segment_keys().await?, |key| async move {
            self.get(&key).await
        })
        .await
    }

    /// Returns the lock of every object of the newest segment, in order,
    /// for a verifier that checks the sink keeps what it holds.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::Retention`] for an object whose lock headers do
    /// not read, and the failure of a request.
    pub async fn newest_retention(&self) -> Result<Vec<ObjectRetention>, SinkError> {
        let mut retention = Vec::new();
        let keys = self.segment_keys().await?.pop().unwrap_or_default();
        for key in keys {
            let response = self
                .send(
                    Method::HEAD,
                    self.url(&key)?,
                    Vec::new(),
                    Vec::new(),
                    "HeadObject",
                )
                .await?;
            if !response.status().is_success() {
                return Err(SinkError::Status {
                    operation: "HeadObject",
                    status: response.status(),
                });
            }
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned)
            };
            let mode = header("x-amz-object-lock-mode");
            let until = header("x-amz-object-lock-retain-until-date")
                .and_then(|text| text.parse::<Timestamp>().ok());
            match (mode, until) {
                (Some(mode), Some(retain_until)) => {
                    retention.push(ObjectRetention { mode, retain_until });
                }
                _ => return Err(SinkError::Retention { key }),
            }
        }
        Ok(retention)
    }
}

/// Whether `text` is lower-case letters, digits and `-`, in `/`-separated
/// parts when `parts`.
fn name(text: &str, parts: bool) -> bool {
    let mut pieces = text.split('/');
    let valid = |piece: &str| {
        !piece.is_empty()
            && piece
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if parts {
        pieces.all(valid)
    } else {
        pieces.next().is_some_and(valid) && pieces.next().is_none()
    }
}

/// The part of a `ListObjectsV2` answer the sink reads.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ListBucketResult {
    #[serde(default)]
    contents: Vec<ListedObject>,
    #[serde(default)]
    is_truncated: bool,
    next_continuation_token: Option<String>,
}

/// Returns the last record of `segments`, each the keys of a segment in
/// order, read through `get` from the last key back to the first record.
async fn last_of<G, R>(segments: Vec<Vec<String>>, get: G) -> Result<Option<Record>, SinkError>
where
    G: Fn(String) -> R,
    R: Future<Output = Result<Vec<u8>, SinkError>>,
{
    let records = segments
        .into_iter()
        .rev()
        .flat_map(|keys| keys.into_iter().skip(1).rev());
    for key in records {
        match Record::from_line(&get(key).await?) {
            Ok(record) if !matches!(record, Record::Segment(_)) => return Ok(Some(record)),
            // NOTE: no specification governs this: our own design; `records` reads a torn object as no record too.
            Ok(_) | Err(_) => {}
        }
    }
    Ok(None)
}

/// One object of a listing.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ListedObject {
    key: String,
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::last_of;
    use crate::sink::record::{JournalRecord, Record};

    /// A journal record at `seq` as its line.
    fn line(seq: i64) -> Vec<u8> {
        Record::Journal(JournalRecord {
            seq,
            prev_hash: None,
            entry_hash: [0x11; 32],
            entry: Vec::new(),
            signature: Vec::new(),
            key_id: [0x22; 32],
            signature_algorithm: "openpgp-v6-id30".to_owned(),
            hash_algorithm: "sha-256".to_owned(),
        })
        .to_line()
        .unwrap()
    }

    #[tokio::test]
    async fn the_last_record_of_a_sink_of_many_entries_takes_one_read() {
        let segments: Vec<Vec<String>> = (0..12)
            .map(|segment| {
                (0..5_000)
                    .map(|place| format!("{}", segment * 5_000 + place))
                    .collect()
            })
            .collect();
        let read = RefCell::new(Vec::new());
        let last = last_of(segments, |key| {
            let bytes = line(key.parse().unwrap());
            read.borrow_mut().push(key);
            std::future::ready(Ok(bytes))
        })
        .await
        .unwrap();
        assert_eq!(vec!["59999".to_owned()], read.into_inner());
        assert!(matches!(last, Some(Record::Journal(entry)) if entry.seq == 59_999));
    }
}
