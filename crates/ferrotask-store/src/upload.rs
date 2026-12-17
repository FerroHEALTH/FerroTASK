// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact upload with its signed journal entry, and its replay after a
//! restore (`docs/architecture.md` sections 8.1, 8.5 and 25.1).
//!
//! An upload stores the artefact's canonical bytes under their SHA-256,
//! with a decision module's `authentication` beside them, and each
//! operational template it compiled against under its own, in one
//! transaction with the `artefact_upload` entry. The entry carries the
//! canonical bytes, the `authentication`, the definitions a Task Planning
//! definition's `dependencies ()` names and each template's id, format and
//! hash, and never the template itself, which the CDR serves. A replay applies the upload again
//! only when the CDR serves every template with the hash the entry names;
//! otherwise the upload is refused with the reason `changed_opt` and applied
//! nowhere, as a compile against another template would be (section 6.8),
//! so a deployment that names it serves nothing. No specification governs
//! this: FerroTASK's own design.

use std::future::Future;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::value::RawValue;
use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};
use ferrotask_operator_api::settings::schema::ArtefactKind;

/// The ADL release a template is defined in, which names the route the CDR
/// serves it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TemplateFormat {
    /// An ADL 1.4 OPT.
    #[serde(rename = "adl1.4")]
    Adl14,
    /// An ADL2 operational template.
    #[serde(rename = "adl2")]
    Adl2,
}

/// One operational template an artefact compiled against, as uploaded.
#[derive(Clone, Copy)]
pub struct UploadedTemplate<'a> {
    /// The template id.
    pub template_id: &'a str,
    /// Its format.
    pub format: TemplateFormat,
    /// The template as the CDR served it.
    pub content: &'a [u8],
}

impl std::fmt::Debug for UploadedTemplate<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadedTemplate")
            .field("template_id", &self.template_id)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

/// An artefact upload.
#[derive(Debug, Clone, Copy)]
pub struct Upload<'a> {
    /// The kind of artefact.
    pub kind: ArtefactKind,
    /// The id it declares.
    pub declared_id: &'a str,
    /// Its version label.
    pub version_label: &'a str,
    /// Its canonical bytes.
    pub canonical: &'a [u8],
    /// A decision module's `authentication` member as RFC 8785 JSON, which
    /// its canonical bytes leave out (CDS 3.0.0 draft, Canonical form).
    pub authentication: Option<&'a [u8]>,
    /// The identities it names as its authors.
    pub authors: &'a [String],
    /// Who uploads it.
    pub uploader: &'a str,
    /// Every operational template it compiled against.
    pub templates: &'a [UploadedTemplate<'a>],
    /// Every definition a Task Planning definition names in its
    /// `dependencies ()` (PROC 2.0.0 draft, "`PROC_DEFINITION` class"); none
    /// for a decision module.
    pub dependencies: &'a [String],
}

/// An upload or its replay that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UploadError {
    /// A statement failed.
    #[error("an artefact upload statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal refused the upload.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The entry could not be written or read.
    #[error("an artefact upload entry could not be written or read")]
    Entry(#[source] serde_json::Error),
    /// A replayed entry's bytes or hashes do not read.
    #[error("a replayed artefact upload entry does not read: {0}")]
    Malformed(&'static str),
    /// The CDR could not be asked for a template.
    #[error("the CDR could not be asked for template {template_id}")]
    Served {
        /// The template id.
        template_id: String,
        /// What the CDR call reported.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The artefact's canonical form does not read as JSON, so its declared
    /// lifecycle state cannot be recorded.
    #[error("the artefact's canonical form does not read")]
    Canonical(#[source] serde_json::Error),
}

/// One template as the entry names it.
#[derive(serde::Serialize, serde::Deserialize)]
struct TemplateRef<'a> {
    template_id: &'a str,
    format: TemplateFormat,
    content_hash: String,
}

/// The `artefact_upload` entry of the control-plane journal.
#[derive(serde::Serialize, serde::Deserialize)]
struct UploadEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    artefact_kind: ArtefactKind,
    declared_id: &'a str,
    version_label: &'a str,
    content_hash: String,
    canonical: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authentication: Option<String>,
    authors: Vec<String>,
    uploader: &'a str,
    #[serde(borrow)]
    templates: Vec<TemplateRef<'a>>,
    dependencies: Vec<String>,
}

/// Stores `upload` with its signed journal entry inside `tx`, checked
/// against `view`, and returns the artefact's content hash.
///
/// # Errors
///
/// Returns [`UploadError::Journal`] when the journal refuses the change,
/// safe mode included, [`UploadError::Entry`] when the entry does not
/// write, and [`UploadError::Store`] when a statement fails, an artefact
/// with the same content among them; the caller's transaction then fails.
pub async fn upload(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    upload: &Upload<'_>,
) -> Result<[u8; 32], UploadError> {
    let content_hash: [u8; 32] = Sha256::digest(upload.canonical).into();
    let templates: Vec<TemplateRef<'_>> = upload
        .templates
        .iter()
        .map(|template| TemplateRef {
            template_id: template.template_id,
            format: template.format,
            content_hash: hex::encode(Sha256::digest(template.content)),
        })
        .collect();
    let entry = serde_json::value::to_raw_value(&UploadEntry {
        kind: EntryType::ArtefactUpload.name(),
        artefact_kind: upload.kind,
        declared_id: upload.declared_id,
        version_label: upload.version_label,
        content_hash: hex::encode(content_hash),
        canonical: STANDARD.encode(upload.canonical),
        authentication: upload.authentication.map(|bytes| STANDARD.encode(bytes)),
        authors: upload.authors.to_vec(),
        uploader: upload.uploader,
        templates,
        dependencies: upload.dependencies.to_vec(),
    })
    .map_err(UploadError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    for template in upload.templates {
        insert_template(tx, template.template_id, template.content).await?;
    }
    let hashes: Vec<[u8; 32]> = upload
        .templates
        .iter()
        .map(|template| <[u8; 32]>::from(Sha256::digest(template.content)))
        .collect();
    insert_artefact(
        tx,
        &Stored {
            kind: upload.kind,
            declared_id: upload.declared_id,
            version_label: upload.version_label,
            content_hash,
            canonical: upload.canonical,
            authentication: upload.authentication,
            authors: upload.authors,
            uploader: upload.uploader,
        },
        &appended,
    )
    .await?;
    link_templates(tx, &content_hash, &hashes).await?;
    link_dependencies(tx, &content_hash, upload.dependencies).await?;
    Ok(content_hash)
}

/// An artefact row to insert.
struct Stored<'a> {
    kind: ArtefactKind,
    declared_id: &'a str,
    version_label: &'a str,
    content_hash: [u8; 32],
    canonical: &'a [u8],
    authentication: Option<&'a [u8]>,
    authors: &'a [String],
    uploader: &'a str,
}

async fn insert_template(
    tx: &mut PgConnection,
    template_id: &str,
    content: &[u8],
) -> Result<(), UploadError> {
    sqlx::query(
        "INSERT INTO template (content_hash, template_id, content) VALUES ($1, $2, $3) \
         ON CONFLICT (content_hash) DO NOTHING",
    )
    .bind(Sha256::digest(content).as_slice())
    .bind(template_id)
    .bind(content)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn insert_artefact(
    tx: &mut PgConnection,
    stored: &Stored<'_>,
    appended: &Appended,
) -> Result<(), UploadError> {
    sqlx::query(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, \
         authentication, authors, uploader, journal_entry, declared_state) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(stored.content_hash.as_slice())
    .bind(stored.kind.name())
    .bind(stored.declared_id)
    .bind(stored.version_label)
    .bind(stored.canonical)
    .bind(stored.authentication)
    .bind(stored.authors)
    .bind(stored.uploader)
    .bind(appended.entry_hash.as_slice())
    .bind(crate::lifecycle::declared(stored.canonical).map_err(UploadError::Canonical)?)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Records that the artefact `artefact` compiled against each template of
/// `templates`.
async fn link_templates(
    tx: &mut PgConnection,
    artefact: &[u8; 32],
    templates: &[[u8; 32]],
) -> Result<(), UploadError> {
    for template in templates {
        sqlx::query(
            "INSERT INTO artefact_template (artefact_hash, template_hash) VALUES ($1, $2) \
             ON CONFLICT DO NOTHING",
        )
        .bind(artefact.as_slice())
        .bind(template.as_slice())
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Records that the artefact `artefact` names each definition of
/// `dependencies` in its `dependencies ()`.
async fn link_dependencies(
    tx: &mut PgConnection,
    artefact: &[u8; 32],
    dependencies: &[String],
) -> Result<(), UploadError> {
    sqlx::query(
        "INSERT INTO artefact_dependency (artefact_hash, dependency) \
         SELECT $1, dependency FROM unnest($2::text[]) AS dependency",
    )
    .bind(artefact.as_slice())
    .bind(dependencies)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The operational templates the CDR serves now, which a replayed upload is
/// checked against.
pub trait ServedTemplates {
    /// Returns the template `template_id` in `format` as the CDR serves it,
    /// `None` when the CDR serves none under that id.
    fn served(
        &self,
        template_id: &str,
        format: TemplateFormat,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, Box<dyn std::error::Error + Send + Sync>>> + Send;
}

/// What a replayed upload came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replayed {
    /// The artefact and its templates are stored again.
    Applied([u8; 32]),
    /// The CDR serves a template with another hash, or none: the upload is
    /// refused and applied nowhere.
    ChangedOpt([u8; 32]),
}

/// Checks the replayed upload `entry` against the templates `served` holds,
/// and applies it inside `tx` under `appended` when every one carries the
/// hash the entry names.
///
/// # Errors
///
/// Returns [`UploadError::Entry`] or [`UploadError::Malformed`] for an
/// entry that does not read, [`UploadError::Served`] when the CDR cannot be
/// asked, and [`UploadError::Store`] when a statement fails.
pub async fn replay<S: ServedTemplates + Sync>(
    tx: &mut PgConnection,
    entry: &RawValue,
    appended: &Appended,
    served: &S,
) -> Result<Replayed, UploadError> {
    let read: UploadEntry<'_> = serde_json::from_str(entry.get()).map_err(UploadError::Entry)?;
    let canonical = STANDARD
        .decode(&read.canonical)
        .map_err(|_unread| UploadError::Malformed("the canonical bytes are no base64"))?;
    let authentication = read
        .authentication
        .as_deref()
        .map(|encoded| STANDARD.decode(encoded))
        .transpose()
        .map_err(|_unread| UploadError::Malformed("the authentication bytes are no base64"))?;
    let content_hash: [u8; 32] = Sha256::digest(&canonical).into();
    if hex::encode(content_hash) != read.content_hash {
        return Err(UploadError::Malformed(
            "the canonical bytes do not hash to the entry's hash",
        ));
    }
    let mut fetched = Vec::with_capacity(read.templates.len());
    for template in &read.templates {
        let bytes = served
            .served(template.template_id, template.format)
            .await
            .map_err(|source| UploadError::Served {
                template_id: template.template_id.to_owned(),
                source,
            })?;
        match bytes {
            Some(bytes) if hex::encode(Sha256::digest(&bytes)) == template.content_hash => {
                fetched.push((template.template_id, bytes));
            }
            _ => return Ok(Replayed::ChangedOpt(content_hash)),
        }
    }
    for (template_id, bytes) in &fetched {
        insert_template(tx, template_id, bytes).await?;
    }
    insert_artefact(
        tx,
        &Stored {
            kind: read.artefact_kind,
            declared_id: read.declared_id,
            version_label: read.version_label,
            content_hash,
            canonical: &canonical,
            authentication: authentication.as_deref(),
            authors: &read.authors,
            uploader: read.uploader,
        },
        appended,
    )
    .await?;
    let hashes: Vec<[u8; 32]> = fetched
        .iter()
        .map(|(_, bytes)| <[u8; 32]>::from(Sha256::digest(bytes)))
        .collect();
    link_templates(tx, &content_hash, &hashes).await?;
    link_dependencies(tx, &content_hash, &read.dependencies).await?;
    Ok(Replayed::Applied(content_hash))
}
