// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The published-head sink as files on a file system that enforces
//! append-only (`docs/architecture.md` section 8.5).
//!
//! Each segment is one file in the sink directory, named by its opening
//! time in microseconds, twenty digits, with `.jsonl`, and its first line
//! is the segment's [`SegmentRecord`]. A record is appended to the newest
//! file with one write of the line and its newline, synced before the
//! append returns. The host keeps the newest file append-only
//! (`chattr +a`) and a closed one immutable (`chattr +i`); no FerroTASK
//! role can delete a file. A final line a crash cut short is ended by the
//! next append with a newline, and the reader counts it as torn and skips
//! it. No specification governs this: our own design.

use std::path::{Path, PathBuf};

use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};

use crate::sink::record::{Record, SegmentRecord};
use crate::sink::{Records, SinkError, TornLine};

/// The extension of a segment file.
const EXTENSION: &str = "jsonl";

/// The published-head sink in a directory.
#[derive(Debug, Clone)]
pub struct FileSink {
    directory: PathBuf,
}

impl FileSink {
    /// Returns the sink in `directory`, which must exist.
    #[must_use]
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// Returns the sink's directory.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Returns the segment files, oldest first.
    async fn files(&self) -> Result<Vec<PathBuf>, SinkError> {
        let mut entries = tokio::fs::read_dir(&self.directory)
            .await
            .map_err(|source| io(&self.directory, source))?;
        let mut files = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|source| io(&self.directory, source))?
        {
            let path = entry.path();
            if segment_name(&path) {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }

    /// Opens a segment at `segment.opened_at`, which must be after the
    /// newest segment's opening.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentOrder`] for an opening not after the
    /// newest one, and [`SinkError::Io`] when the file cannot be created or
    /// synced.
    pub async fn open_segment(&self, segment: SegmentRecord) -> Result<(), SinkError> {
        if let Some(newest) = self.segments().await?.last()
            && newest.opened_at >= segment.opened_at
        {
            return Err(SinkError::SegmentOrder {
                newest: newest.opened_at,
                opened_at: segment.opened_at,
            });
        }
        let path = self.directory.join(format!(
            "{:020}.{EXTENSION}",
            segment.opened_at.as_microsecond()
        ));
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .map_err(|source| io(&path, source))?;
        let mut line = Record::Segment(segment)
            .to_line()
            .map_err(SinkError::Encode)?;
        line.push(b'\n');
        file.write_all(&line)
            .await
            .map_err(|source| io(&path, source))?;
        file.sync_all().await.map_err(|source| io(&path, source))?;
        Ok(())
    }

    /// Appends `record` to the newest segment.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::SegmentRecord`] for a segment record, which
    /// [`FileSink::open_segment`] writes, [`SinkError::NoSegment`] while no
    /// segment is open, and [`SinkError::Io`] when the file cannot be
    /// written or synced.
    pub async fn append(&self, record: &Record) -> Result<(), SinkError> {
        if matches!(record, Record::Segment(_)) {
            return Err(SinkError::SegmentRecord);
        }
        let path = self.files().await?.pop().ok_or(SinkError::NoSegment)?;
        let mut file = tokio::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(&path)
            .await
            .map_err(|source| io(&path, source))?;
        let mut line = Vec::new();
        if !ends_with_newline(&mut file)
            .await
            .map_err(|source| io(&path, source))?
        {
            line.push(b'\n');
        }
        line.extend(record.to_line().map_err(SinkError::Encode)?);
        line.push(b'\n');
        file.write_all(&line)
            .await
            .map_err(|source| io(&path, source))?;
        file.sync_data().await.map_err(|source| io(&path, source))?;
        Ok(())
    }

    /// Returns every segment's opening record, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::Io`] when a file cannot be read and
    /// [`SinkError::SegmentStart`] for a file whose first line is no
    /// segment record.
    pub async fn segments(&self) -> Result<Vec<SegmentRecord>, SinkError> {
        let mut segments = Vec::new();
        for path in self.files().await? {
            let text = tokio::fs::read(&path)
                .await
                .map_err(|source| io(&path, source))?;
            let first = text.split(|byte| *byte == b'\n').next().unwrap_or_default();
            match Record::from_line(first) {
                Ok(Record::Segment(segment)) => segments.push(segment),
                Ok(_) | Err(_) => {
                    return Err(SinkError::SegmentStart {
                        segment: path.display().to_string(),
                    });
                }
            }
        }
        Ok(segments)
    }

    /// Returns the last record of the newest segment that holds one.
    ///
    /// # Errors
    ///
    /// Returns [`SinkError::Io`] when a segment cannot be read.
    pub async fn last(&self) -> Result<Option<Record>, SinkError> {
        for path in self.files().await?.iter().rev() {
            let text = tokio::fs::read(path)
                .await
                .map_err(|source| io(path, source))?;
            let mut lines: Vec<&[u8]> = text.split(|byte| *byte == b'\n').collect();
            // NOTE: no specification governs this: our own design; the last piece is empty or a torn line, which `records` reads as no record too.
            lines.pop();
            for line in lines.iter().skip(1).rev() {
                match Record::from_line(line) {
                    Ok(record) if !matches!(record, Record::Segment(_)) => return Ok(Some(record)),
                    Ok(_) | Err(_) => {}
                }
            }
        }
        Ok(None)
    }

    /// Reads every record of every segment, oldest first.
    ///
    /// # Errors
    ///
    /// As [`FileSink::segments`].
    pub async fn records(&self) -> Result<Records, SinkError> {
        let mut read = Records::default();
        for path in self.files().await? {
            let text = tokio::fs::read(&path)
                .await
                .map_err(|source| io(&path, source))?;
            let mut lines: Vec<&[u8]> = text.split(|byte| *byte == b'\n').collect();
            // NOTE: no specification governs this: our own design; a file ends with a newline, so the last piece is empty or a torn line.
            let tail = lines.pop().unwrap_or_default();
            for (index, line) in lines.iter().enumerate() {
                match Record::from_line(line) {
                    Ok(Record::Segment(_)) if index == 0 => {}
                    Ok(record) if index > 0 && !matches!(record, Record::Segment(_)) => {
                        read.records.push(record);
                    }
                    Ok(_) if index == 0 => {
                        return Err(SinkError::SegmentStart {
                            segment: path.display().to_string(),
                        });
                    }
                    Ok(_) | Err(_) => read.torn.push(TornLine {
                        segment: path.display().to_string(),
                        line: index,
                    }),
                }
            }
            if !tail.is_empty() {
                read.torn.push(TornLine {
                    segment: path.display().to_string(),
                    line: lines.len(),
                });
            }
        }
        Ok(read)
    }
}

/// The failure of a file operation on `path`.
fn io(path: &Path, source: std::io::Error) -> SinkError {
    SinkError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Whether `path` names a segment file: twenty digits and the extension.
fn segment_name(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    path.extension().and_then(|extension| extension.to_str()) == Some(EXTENSION)
        && stem.is_some_and(|stem| stem.len() == 20 && stem.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `file` is empty or ends with a newline.
async fn ends_with_newline(file: &mut tokio::fs::File) -> std::io::Result<bool> {
    let length = file.metadata().await?.len();
    if length == 0 {
        return Ok(true);
    }
    file.seek(std::io::SeekFrom::End(-1)).await?;
    let mut last = [0_u8; 1];
    file.read_exact(&mut last).await?;
    Ok(last == *b"\n")
}
