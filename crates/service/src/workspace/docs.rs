//! Collections, documents and revisions (documents contract section 6): exact references,
//! optimistic writes, external-edit detection by digest, the pending working-file replace,
//! section authorship, restore-as-new, link edges and revocation.

use std::path::{Path, PathBuf};

use apollo_core::documents::{
    Author, Collection, CollectionKind, CollectionList, CollectionRole, CollectionScope,
    CreateDocument, Creator, Document, DocumentEvidenceRef, DocumentPage, DocumentState, EdgeKind,
    EdgeList, EdgeSource, EdgeTarget, EvidenceIdentity, EvidenceKind, LinkEdge, RestoreRevision,
    Revision, RevisionContent, RevisionEvidenceItem, RevisionHead, RevisionPage, RevisionReceipt,
    Section, Template, WriteRevision,
};
use base64::Engine as _;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use uuid::Uuid;

use super::fsops::{self, now_rfc3339, sha256_hex};
use super::markdown::{self, LinkTarget};
use super::{parse_uuid, Bound, Workspaces, WsError};

pub const MEDIA_TYPE: &str = "text/markdown; charset=utf-8";
pub const MAX_DOC_BYTES: u64 = 16 * 1024 * 1024;
const DOC_PAGE: usize = 100;
const REVISION_PAGE: usize = 50;

#[derive(Debug, Clone)]
pub(crate) struct CollectionRow {
    pub collection_id: Uuid,
    pub workspace_id: Uuid,
    pub kind: CollectionKind,
    pub role: CollectionRole,
    pub project_id: Option<String>,
    pub path: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct DocRow {
    pub document_id: Uuid,
    pub collection: CollectionRow,
    pub slug: String,
    pub path: String,
    pub aliases: Vec<String>,
    pub state: DocumentState,
    pub head_revision: u64,
    pub head_sha256: String,
    pub pending_replace: Option<u64>,
    pub pending_parent_sha256: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RevRow {
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub restored_from: Option<u64>,
    pub sha256: String,
    pub byte_length: u64,
    pub media_type: String,
    pub creator: Creator,
    pub sections: Vec<Section>,
    pub evidence: Vec<DocumentEvidenceRef>,
    pub template: Option<Template>,
    pub created_at: String,
}

fn de<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, WsError> {
    serde_json::from_str(s).map_err(|e| WsError::Internal(format!("stored json: {e}")))
}

fn ser<T: serde::Serialize>(v: &T) -> Result<String, WsError> {
    serde_json::to_string(v).map_err(|e| WsError::Internal(e.to_string()))
}

fn enum_from<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, WsError> {
    serde_json::from_value(Value::String(s.into())).map_err(|e| WsError::Internal(e.to_string()))
}

// ---------------------------------------------------------------------- collections

/// The `<segment>` rule of section 2.4.
pub fn project_segment(project_id: &str) -> String {
    const RESERVED: &[&str] = &[
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let stem = project_id
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let valid = !project_id.is_empty()
        && project_id.len() <= 128
        && !project_id.ends_with('.')
        && !project_id.ends_with(' ')
        && project_id.chars().all(|c| {
            !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        && !RESERVED.contains(&stem.as_str());
    if valid {
        project_id.to_string()
    } else {
        format!("p-{}", &sha256_hex(project_id.as_bytes())[..16])
    }
}

pub(crate) fn insert_collection(
    tx: &Connection,
    workspace_id: Uuid,
    kind: CollectionKind,
    role: CollectionRole,
    project_id: Option<&str>,
    path: &str,
) -> Result<Uuid, WsError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT collection_id FROM doc_collections WHERE workspace_id = ?1 AND path = ?2",
            params![workspace_id.to_string(), path],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return parse_uuid(&id);
    }
    let id = Uuid::new_v4();
    tx.execute(
        "INSERT INTO doc_collections (collection_id, workspace_id, kind, role, project_id, path, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id.to_string(),
            workspace_id.to_string(),
            super::enum_str(&kind),
            super::enum_str(&role),
            project_id,
            path,
            now_rfc3339(),
        ],
    )?;
    Ok(id)
}

pub(crate) fn create_personal_collections(
    tx: &Connection,
    workspace_id: Uuid,
) -> Result<(), WsError> {
    insert_collection(
        tx,
        workspace_id,
        CollectionKind::PersonalFiles,
        CollectionRole::Wiki,
        None,
        "files/wiki",
    )?;
    insert_collection(
        tx,
        workspace_id,
        CollectionKind::PersonalFiles,
        CollectionRole::Digest,
        None,
        "files/digest",
    )?;
    Ok(())
}

// Row tuples mirror the selected columns.
#[allow(clippy::type_complexity)]
fn collection_from_row(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<(
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
)> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn to_collection_row(
    t: (
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
    ),
) -> Result<CollectionRow, WsError> {
    Ok(CollectionRow {
        collection_id: parse_uuid(&t.0)?,
        workspace_id: parse_uuid(&t.1)?,
        kind: enum_from(&t.2)?,
        role: enum_from(&t.3)?,
        project_id: t.4,
        path: t.5,
        created_at: t.6,
    })
}

const COLLECTION_COLS: &str =
    "c.collection_id, c.workspace_id, c.kind, c.role, c.project_id, c.path, c.created_at";

fn load_collection(conn: &Connection, id: Uuid) -> Result<Option<CollectionRow>, WsError> {
    let row = conn
        .query_row(
            &format!("SELECT {COLLECTION_COLS} FROM doc_collections c WHERE c.collection_id = ?1"),
            params![id.to_string()],
            collection_from_row,
        )
        .optional()?;
    row.map(to_collection_row).transpose()
}

fn collection_wire(c: &CollectionRow) -> Collection {
    Collection {
        collection_id: c.collection_id,
        workspace_id: c.workspace_id,
        kind: c.kind,
        role: c.role,
        scope: match &c.project_id {
            None => CollectionScope::Personal,
            Some(p) => CollectionScope::Project {
                project_id: p.clone(),
            },
        },
        path: c.path.clone(),
        created_at: c.created_at.clone(),
        extra: Default::default(),
    }
}

/// Current authorization of the profile owner for a collection (section 6.7).
fn authorized(conn: &Connection, c: &CollectionRow) -> Result<bool, WsError> {
    let Some(project) = c.project_id.as_deref() else {
        return Ok(true);
    };
    let active: Option<i64> = conn
        .query_row(
            "SELECT grant_active FROM fixture_projects WHERE project_id = ?1",
            params![project],
            |r| r.get(0),
        )
        .optional()?;
    Ok(active == Some(1))
}

// ---------------------------------------------------------------------- documents

const DOC_COLS: &str = "d.document_id, d.slug, d.path, d.aliases_json, d.state, d.head_revision,
     d.head_sha256, d.pending_replace, d.pending_parent_sha256, d.created_at, d.updated_at";

type DocTuple = (
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    Option<i64>,
    Option<String>,
    String,
    String,
);

fn doc_tuple(r: &rusqlite::Row<'_>) -> rusqlite::Result<DocTuple> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
    ))
}

fn to_doc(t: DocTuple, collection: CollectionRow) -> Result<DocRow, WsError> {
    Ok(DocRow {
        document_id: parse_uuid(&t.0)?,
        collection,
        slug: t.1,
        path: t.2,
        aliases: de(&t.3)?,
        state: enum_from(&t.4)?,
        head_revision: t.5 as u64,
        head_sha256: t.6,
        pending_replace: t.7.map(|v| v as u64),
        pending_parent_sha256: t.8,
        created_at: t.9,
        updated_at: t.10,
    })
}

pub(crate) fn load_doc(conn: &Connection, id: Uuid) -> Result<Option<DocRow>, WsError> {
    let row: Option<(DocTuple, String)> = conn
        .query_row(
            &format!(
                "SELECT {DOC_COLS}, d.collection_id FROM doc_documents d WHERE d.document_id = ?1"
            ),
            params![id.to_string()],
            |r| Ok((doc_tuple(r)?, r.get(11)?)),
        )
        .optional()?;
    let Some((t, cid)) = row else {
        return Ok(None);
    };
    let collection = load_collection(conn, parse_uuid(&cid)?)?
        .ok_or_else(|| WsError::Internal("document without collection".into()))?;
    to_doc(t, collection).map(Some)
}

// Row tuples mirror the selected columns.
#[allow(clippy::type_complexity)]
fn rev_tuple(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<(
    i64,
    Option<i64>,
    Option<i64>,
    String,
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
)> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
    ))
}

const REV_COLS: &str = "revision, parent_revision, restored_from, sha256, byte_length, media_type,
     creator_json, sections_json, evidence_json, template_json, created_at";

#[allow(clippy::type_complexity)]
fn to_rev(
    t: (
        i64,
        Option<i64>,
        Option<i64>,
        String,
        i64,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
    ),
) -> Result<RevRow, WsError> {
    Ok(RevRow {
        revision: t.0 as u64,
        parent_revision: t.1.map(|v| v as u64),
        restored_from: t.2.map(|v| v as u64),
        sha256: t.3,
        byte_length: t.4 as u64,
        media_type: t.5,
        creator: de(&t.6)?,
        sections: de(&t.7)?,
        evidence: de(&t.8)?,
        template: t.9.as_deref().map(de).transpose()?,
        created_at: t.10,
    })
}

pub(crate) fn load_rev(
    conn: &Connection,
    id: Uuid,
    revision: u64,
) -> Result<Option<RevRow>, WsError> {
    conn.query_row(
        &format!("SELECT {REV_COLS} FROM doc_revisions WHERE document_id = ?1 AND revision = ?2"),
        params![id.to_string(), revision as i64],
        rev_tuple,
    )
    .optional()?
    .map(to_rev)
    .transpose()
}

fn doc_wire(d: &DocRow, authorized: bool) -> Document {
    Document {
        document_id: d.document_id,
        collection_id: d.collection.collection_id,
        slug: authorized.then(|| d.slug.clone()),
        path: authorized.then(|| d.path.clone()),
        aliases: authorized.then(|| d.aliases.clone()),
        state: d.state,
        head: RevisionHead {
            revision: d.head_revision,
            sha256: d.head_sha256.clone(),
        },
        redacted: !authorized,
        created_at: d.created_at.clone(),
        updated_at: d.updated_at.clone(),
        extra: Default::default(),
    }
}

fn rev_wire(document_id: Uuid, collection_id: Uuid, r: &RevRow, authorized: bool) -> Revision {
    let evidence = r
        .evidence
        .iter()
        .map(|e| {
            if authorized {
                RevisionEvidenceItem::Full(e.clone())
            } else {
                let (ref_id, sha256, kind) = match e {
                    DocumentEvidenceRef::SourceSnapshot(x) => {
                        (x.ref_id, x.sha256.clone(), EvidenceKind::SourceSnapshot)
                    }
                    DocumentEvidenceRef::CheckInput(x) => {
                        (x.ref_id, x.sha256.clone(), EvidenceKind::CheckInput)
                    }
                    DocumentEvidenceRef::DocumentRevision(x) => {
                        (x.ref_id, x.sha256.clone(), EvidenceKind::DocumentRevision)
                    }
                };
                RevisionEvidenceItem::Identity(EvidenceIdentity {
                    ref_id,
                    sha256,
                    kind,
                })
            }
        })
        .collect();
    Revision {
        document_id,
        collection_id,
        revision: r.revision,
        parent_revision: r.parent_revision,
        restored_from: r.restored_from,
        sha256: r.sha256.clone(),
        byte_length: r.byte_length,
        media_type: r.media_type.clone(),
        creator: r.creator.clone(),
        redacted: !authorized,
        sections: authorized.then(|| r.sections.clone()),
        evidence,
        template: if authorized { r.template.clone() } else { None },
        created_at: r.created_at.clone(),
        extra: Default::default(),
    }
}

/// A document path inside its collection: a schema `RelPath`, a `.md` file name, and no Windows
/// reserved device name. `..` is `scope_escape`.
pub fn validate_doc_path(path: &str) -> Result<(), WsError> {
    if path.split(['/', '\\']).any(|c| c == "..") {
        return Err(WsError::ScopeEscape(
            "document path escapes its collection".into(),
        ));
    }
    let bad = |m: &str| {
        Err(WsError::InvalidRequest(format!(
            "invalid document path: {m}"
        )))
    };
    if path.is_empty() || path.len() > 1024 {
        return bad("length");
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            return bad("empty or dot component");
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return bad("trailing dot or space");
        }
        if part
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        {
            return bad("reserved character");
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
        let reserved = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            || ((stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit()
                && stem.as_bytes()[3] != b'0');
        if reserved {
            return bad("reserved device name");
        }
        if part.starts_with(".apollo") {
            return bad("reserved Apollo name");
        }
    }
    if !path.to_ascii_lowercase().ends_with(".md") {
        return bad("documents are Markdown files ending in .md");
    }
    Ok(())
}

fn working_path(root: &Path, collection: &CollectionRow, doc_path: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in collection.path.split('/').chain(doc_path.split('/')) {
        p.push(part);
    }
    p
}

fn decode_bytes(encoding: &str, bytes: &str, sha256: &str) -> Result<Vec<u8>, WsError> {
    if encoding != "base64" {
        return Err(WsError::InvalidRequest("encoding must be base64".into()));
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(bytes.as_bytes())
        .map_err(|_| WsError::InvalidRequest("bytes are not base64".into()))?;
    if decoded.len() as u64 > MAX_DOC_BYTES {
        return Err(WsError::InvalidRequest(
            "document exceeds the size limit".into(),
        ));
    }
    if sha256_hex(&decoded) != sha256 {
        return Err(WsError::InvalidRequest(
            "sha256 must match the decoded bytes".into(),
        ));
    }
    if std::str::from_utf8(&decoded).is_err() {
        return Err(WsError::InvalidRequest(
            "documents are UTF-8 Markdown".into(),
        ));
    }
    Ok(decoded)
}

/// Inserts a revision, its link edges and the new head. The caller commits.
#[allow(clippy::too_many_arguments)]
fn commit_revision(
    tx: &Connection,
    doc: &DocRow,
    revision: u64,
    restored_from: Option<u64>,
    bytes: &[u8],
    creator: &Creator,
    sections: &[Section],
    pending_replace: bool,
) -> Result<String, WsError> {
    let sha = sha256_hex(bytes);
    let now = now_rfc3339();
    let parent = (revision > 1).then(|| revision as i64 - 1);
    tx.execute(
        "INSERT INTO doc_revisions (document_id, revision, parent_revision, restored_from, sha256,
             byte_length, media_type, creator_json, sections_json, evidence_json, template_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '[]', NULL, ?10)",
        params![
            doc.document_id.to_string(),
            revision as i64,
            parent,
            restored_from.map(|v| v as i64),
            sha,
            bytes.len() as i64,
            MEDIA_TYPE,
            ser(creator)?,
            ser(&sections)?,
            now,
        ],
    )?;
    insert_edges(tx, doc, revision, bytes)?;
    tx.execute(
        "UPDATE doc_documents SET head_revision = ?2, head_sha256 = ?3, updated_at = ?4,
             pending_replace = ?5, pending_parent_sha256 = ?6, opened = 1
         WHERE document_id = ?1",
        params![
            doc.document_id.to_string(),
            revision as i64,
            sha,
            now,
            pending_replace.then_some(revision as i64),
            pending_replace.then(|| doc.head_sha256.clone()),
        ],
    )?;
    Ok(sha)
}

/// Derives the link edges of a committed revision (section 6.9).
fn insert_edges(tx: &Connection, doc: &DocRow, revision: u64, bytes: &[u8]) -> Result<(), WsError> {
    let mut seq = 0i64;
    for link in markdown::links(bytes) {
        let target = match link.target {
            LinkTarget::Document {
                document_id,
                revision: None,
            } => {
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM doc_documents WHERE document_id = ?1",
                        params![document_id.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    continue;
                }
                EdgeTarget::Document {
                    document_id,
                    revision: None,
                    sha256: None,
                }
            }
            LinkTarget::Document {
                document_id,
                revision: Some(rev),
            } => {
                let sha: Option<String> = tx
                    .query_row(
                        "SELECT sha256 FROM doc_revisions WHERE document_id = ?1 AND revision = ?2",
                        params![document_id.to_string(), rev as i64],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(sha) = sha else { continue };
                EdgeTarget::Document {
                    document_id,
                    revision: Some(rev),
                    sha256: Some(sha),
                }
            }
            LinkTarget::Slug(slug) => {
                let mut stmt = tx.prepare(
                    "SELECT document_id, slug, aliases_json FROM doc_documents
                     WHERE collection_id = ?1 AND state = 'active' AND document_id <> ?2",
                )?;
                let mut matches = Vec::new();
                for row in stmt.query_map(
                    params![
                        doc.collection.collection_id.to_string(),
                        doc.document_id.to_string()
                    ],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )? {
                    let (id, s, aliases) = row?;
                    let aliases: Vec<String> = de(&aliases)?;
                    if s == slug || aliases.contains(&slug) {
                        matches.push(parse_uuid(&id)?);
                    }
                }
                if matches.len() == 1 {
                    EdgeTarget::Document {
                        document_id: matches[0],
                        revision: None,
                        sha256: None,
                    }
                } else {
                    EdgeTarget::Unresolved { slug }
                }
            }
        };
        let target_doc = match &target {
            EdgeTarget::Document { document_id, .. } => Some(document_id.to_string()),
            EdgeTarget::Unresolved { .. } => None,
        };
        seq += 1;
        tx.execute(
            "INSERT INTO doc_edges (document_id, revision, seq, target_json, target_document_id, edge, anchor)
             VALUES (?1, ?2, ?3, ?4, ?5, 'link', ?6)",
            params![doc.document_id.to_string(), revision as i64, seq, ser(&target)?, target_doc, link.anchor],
        )?;
    }
    Ok(())
}

fn parent_sections(rev: &RevRow) -> Vec<(String, String, Author)> {
    rev.sections
        .iter()
        .map(|s| (s.anchor.clone(), s.sha256.clone(), s.author))
        .collect()
}

/// Reads a working file. A file that is absent, not regular, or reached through a reparse
/// point reads as `None`, so detection never imports bytes from outside the workspace.
fn read_working(
    root: &Path,
    collection: &CollectionRow,
    doc_path: &str,
) -> Result<Option<Vec<u8>>, WsError> {
    let mut rel: Vec<&str> = collection.path.split('/').collect();
    let doc_parts: Vec<&str> = doc_path.split('/').collect();
    rel.extend(&doc_parts[..doc_parts.len() - 1]);
    if !fsops::no_reparse_below(root, &rel) {
        return Ok(None);
    }
    let path = working_path(root, collection, doc_path);
    let mut file = match fsops::open_regular(&path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let len = file
        .metadata()
        .map_err(super::io_err("read working file"))?
        .len();
    if len > MAX_DOC_BYTES {
        return Err(WsError::Internal(
            "working file exceeds the document size limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    std::io::Read::read_to_end(&mut file, &mut bytes)
        .map_err(super::io_err("read working file"))?;
    Ok(Some(bytes))
}

fn write_working(
    root: &Path,
    collection: &CollectionRow,
    doc_path: &str,
    bytes: &[u8],
) -> Result<(), WsError> {
    let dest = working_path(root, collection, doc_path);
    let mut rel: Vec<&str> = collection.path.split('/').collect();
    let doc_parts: Vec<&str> = doc_path.split('/').collect();
    rel.extend(&doc_parts[..doc_parts.len() - 1]);
    if !fsops::no_reparse_below(root, &rel) {
        return Err(WsError::ScopeEscape(
            "document folder is a reparse point".into(),
        ));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(super::io_err("create document folder"))?;
    }
    if let Ok(meta) = std::fs::symlink_metadata(&dest) {
        if !meta.is_file() {
            return Err(WsError::ScopeEscape(
                "working file is not a regular file".into(),
            ));
        }
    }
    fsops::atomic_replace(&dest, bytes).map_err(super::io_err("replace working file"))
}

impl Workspaces {
    /// Settles a pending working-file replace by the working file's digest (section 6.3 table).
    /// Returns an external-edit revision when one was recorded. The caller holds the lock.
    fn settle_pending(&self, root: &Path, doc: &DocRow) -> Result<Option<u64>, WsError> {
        let Some(_pending) = doc.pending_replace else {
            return Ok(None);
        };
        let current = read_working(root, &doc.collection, &doc.path)?;
        let digest = current.as_deref().map(sha256_hex);
        let mut recorded = None;
        if digest.as_deref() == Some(doc.head_sha256.as_str()) {
            // The replace already happened.
        } else if (digest.is_some() && digest == doc.pending_parent_sha256)
            || (digest.is_none() && doc.pending_parent_sha256.as_deref() == Some(""))
        {
            // The file still holds the parent, or a new document never got its working file.
            let bytes =
                fsops::read_object(root, &doc.head_sha256).ok_or(WsError::RevisionUnavailable {
                    document_id: doc.document_id,
                    revision: doc.head_revision,
                })?;
            write_working(root, &doc.collection, &doc.path, &bytes)?;
        } else if let Some(bytes) = current {
            recorded = Some(self.record_external_edit(root, doc, &bytes)?);
        }
        let id = doc.document_id.to_string();
        self.db(|c| {
            c.execute(
                "UPDATE doc_documents SET pending_replace = NULL, pending_parent_sha256 = NULL
                 WHERE document_id = ?1",
                params![id],
            )?;
            Ok(())
        })?;
        Ok(recorded)
    }

    fn record_external_edit(
        &self,
        root: &Path,
        doc: &DocRow,
        bytes: &[u8],
    ) -> Result<u64, WsError> {
        fsops::place_object(root, bytes).map_err(super::io_err("place object"))?;
        let head = self
            .db(|c| load_rev(c, doc.document_id, doc.head_revision))?
            .ok_or_else(|| WsError::Internal("head revision missing".into()))?;
        let sections = markdown::authorship(
            &markdown::sections(bytes),
            &parent_sections(&head),
            Author::User,
        );
        let revision = doc.head_revision + 1;
        let creator = Creator::ExternalEdit {
            observed_at: now_rfc3339(),
        };
        self.tx(|tx| {
            commit_revision(tx, doc, revision, None, bytes, &creator, &sections, false)?;
            Ok(())
        })?;
        Ok(revision)
    }

    /// External-edit detection for one document (section 6.3). The caller holds the lock.
    pub(crate) fn detect(&self, root: &Path, doc: &DocRow) -> Result<Option<u64>, WsError> {
        if doc.pending_replace.is_some() {
            return self.settle_pending(root, doc);
        }
        let Some(bytes) = read_working(root, &doc.collection, &doc.path)? else {
            return Ok(None);
        };
        if sha256_hex(&bytes) == doc.head_sha256 {
            return Ok(None);
        }
        self.record_external_edit(root, doc, &bytes).map(Some)
    }

    /// Runs detection over every active document of the bound workspace (backup, relocate and
    /// explicit rescan). The caller holds the lock.
    pub(crate) fn detect_all(&self, bound: &Bound) -> Result<u64, WsError> {
        let ids = self.db(|c| doc_ids_of_workspace(c, bound.workspace_id))?;
        let root = PathBuf::from(&bound.root);
        let mut recorded = 0;
        for id in ids {
            if let Some(doc) = self.db(|c| load_doc(c, id))? {
                if doc.state == DocumentState::Active && self.detect(&root, &doc)?.is_some() {
                    recorded += 1;
                }
            }
        }
        Ok(recorded)
    }

    /// Explicit rescan of the bound workspace for external edits. Returns the edits recorded.
    pub fn rescan(&self) -> Result<u64, WsError> {
        let _g = self.guard()?;
        let bound = self.require_ready(true)?;
        self.detect_all(&bound)
    }

    fn doc_for_content(&self, document_id: Uuid) -> Result<DocRow, WsError> {
        let doc = self
            .db(|c| load_doc(c, document_id))?
            .ok_or_else(|| WsError::NotFound("document not found".into()))?;
        if !self.db(|c| authorized(c, &doc.collection))? {
            return Err(WsError::GrantRevoked("project grant revoked".into()));
        }
        Ok(doc)
    }

    fn bound_for(&self, doc: &DocRow, for_write: bool) -> Result<Bound, WsError> {
        let bound = self.require_ready(for_write)?;
        if bound.workspace_id != doc.collection.workspace_id {
            return Err(WsError::Unavailable {
                workspace_id: doc.collection.workspace_id,
                reason: apollo_core::documents::UnavailableReason::Missing,
            });
        }
        Ok(bound)
    }

    // ------------------------------------------------------------------ reads

    pub fn list_collections(&self) -> Result<CollectionList, WsError> {
        self.db(|c| {
            let Some(bound) = Self::binding(c)?.bound else {
                return Ok(CollectionList {
                    items: vec![],
                    extra: Default::default(),
                });
            };
            let mut stmt = c.prepare(&format!(
                "SELECT {COLLECTION_COLS} FROM doc_collections c WHERE c.workspace_id = ?1
                 ORDER BY c.created_at, c.path"
            ))?;
            let mut items = Vec::new();
            for row in
                stmt.query_map(params![bound.workspace_id.to_string()], collection_from_row)?
            {
                items.push(collection_wire(&to_collection_row(row?)?));
            }
            Ok(CollectionList {
                items,
                extra: Default::default(),
            })
        })
    }

    /// Path navigation and listing (section 6.2 rule 3). `path` returns the current occupant.
    pub fn list_documents(
        &self,
        collection_id: Uuid,
        dir: Option<&str>,
        path: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<DocumentPage, WsError> {
        let offset: usize = match cursor {
            None => 0,
            Some(c) => c
                .parse()
                .map_err(|_| WsError::InvalidRequest("invalid cursor".into()))?,
        };
        if let Some(p) = path {
            validate_doc_path(p)?;
        }
        if let Some(d) = dir {
            if d.split('/').any(|c| c == "..") {
                return Err(WsError::ScopeEscape(
                    "directory escapes its collection".into(),
                ));
            }
        }
        let (collection, auth, docs) = self.db(|c| {
            let collection = load_collection(c, collection_id)?
                .ok_or_else(|| WsError::NotFound("collection not found".into()))?;
            let auth = authorized(c, &collection)?;
            let mut stmt = c.prepare(&format!(
                "SELECT {DOC_COLS} FROM doc_documents d WHERE d.collection_id = ?1 AND d.state = 'active'
                 ORDER BY d.path COLLATE NOCASE, d.document_id"
            ))?;
            let mut docs = Vec::new();
            for row in stmt.query_map(params![collection_id.to_string()], doc_tuple)? {
                docs.push(to_doc(row?, collection.clone())?);
            }
            Ok((collection, auth, docs))
        })?;
        let _ = collection;
        if let Some(p) = path {
            if !auth {
                return Err(WsError::GrantRevoked("project grant revoked".into()));
            }
            let doc = docs
                .iter()
                .find(|d| d.path.eq_ignore_ascii_case(p))
                .ok_or_else(|| WsError::NotFound("no document at this path".into()))?;
            let mut wire = doc_wire(doc, true);
            wire.extra
                .insert("working_file".into(), json!(self.working_state(doc)));
            return Ok(DocumentPage {
                items: vec![wire],
                next_cursor: None,
                has_more: false,
                extra: Default::default(),
            });
        }
        let filtered: Vec<&DocRow> = docs
            .iter()
            .filter(|d| match dir {
                None | Some("") => true,
                Some(dir) => d.path.to_ascii_lowercase().starts_with(&format!(
                    "{}/",
                    dir.trim_end_matches('/').to_ascii_lowercase()
                )),
            })
            .collect();
        let page: Vec<Document> = filtered
            .iter()
            .skip(offset)
            .take(DOC_PAGE)
            .map(|d| {
                let mut w = doc_wire(d, auth);
                if auth {
                    w.extra
                        .insert("working_file".into(), json!(self.working_state(d)));
                }
                w
            })
            .collect();
        let has_more = filtered.len() > offset + page.len();
        Ok(DocumentPage {
            next_cursor: has_more.then(|| (offset + page.len()).to_string()),
            items: page,
            has_more,
            extra: Default::default(),
        })
    }

    /// `present` or `missing` for the working file of a document in the bound workspace, or
    /// `unavailable` when the workspace is not ready.
    fn working_state(&self, doc: &DocRow) -> &'static str {
        match self.bound_for(doc, false) {
            Ok(b) => {
                let p = working_path(Path::new(&b.root), &doc.collection, &doc.path);
                if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) {
                    "present"
                } else {
                    "missing"
                }
            }
            Err(_) => "unavailable",
        }
    }

    pub fn get_document(&self, document_id: Uuid) -> Result<Document, WsError> {
        self.db(|c| {
            let doc = load_doc(c, document_id)?
                .ok_or_else(|| WsError::NotFound("document not found".into()))?;
            let auth = authorized(c, &doc.collection)?;
            Ok(doc_wire(&doc, auth))
        })
    }

    pub fn history(
        &self,
        document_id: Uuid,
        cursor: Option<&str>,
    ) -> Result<RevisionPage, WsError> {
        let below: Option<u64> = match cursor {
            None => None,
            Some(c) => Some(
                c.parse()
                    .map_err(|_| WsError::InvalidRequest("invalid cursor".into()))?,
            ),
        };
        self.db(|c| {
            let doc = load_doc(c, document_id)?
                .ok_or_else(|| WsError::NotFound("document not found".into()))?;
            let auth = authorized(c, &doc.collection)?;
            let start = below.unwrap_or(doc.head_revision + 1);
            let mut stmt = c.prepare(&format!(
                "SELECT {REV_COLS} FROM doc_revisions WHERE document_id = ?1 AND revision < ?2
                 ORDER BY revision DESC LIMIT ?3"
            ))?;
            let mut items = Vec::new();
            for row in stmt.query_map(
                params![
                    document_id.to_string(),
                    start as i64,
                    REVISION_PAGE as i64 + 1
                ],
                rev_tuple,
            )? {
                items.push(to_rev(row?)?);
            }
            let has_more = items.len() > REVISION_PAGE;
            items.truncate(REVISION_PAGE);
            let next = has_more
                .then(|| items.last().map(|r| r.revision.to_string()))
                .flatten();
            Ok(RevisionPage {
                items: items
                    .iter()
                    .map(|r| rev_wire(document_id, doc.collection.collection_id, r, auth))
                    .collect(),
                next_cursor: next,
                has_more,
                extra: Default::default(),
            })
        })
    }

    pub fn get_revision(&self, document_id: Uuid, revision: u64) -> Result<Revision, WsError> {
        self.db(|c| {
            let doc = load_doc(c, document_id)?
                .ok_or_else(|| WsError::NotFound("document not found".into()))?;
            let rev = load_rev(c, document_id, revision)?
                .ok_or_else(|| WsError::NotFound("revision not found".into()))?;
            let auth = authorized(c, &doc.collection)?;
            Ok(rev_wire(
                document_id,
                doc.collection.collection_id,
                &rev,
                auth,
            ))
        })
    }

    /// Exact content read (section 6.2 rules 1, 2 and 4; section 8.1 `?sha256=`).
    pub fn content(
        &self,
        document_id: Uuid,
        revision: u64,
        expected_sha256: Option<&str>,
    ) -> Result<RevisionContent, WsError> {
        let doc = self.doc_for_content(document_id)?;
        let rev = self
            .db(|c| load_rev(c, document_id, revision))?
            .ok_or_else(|| WsError::NotFound("revision not found".into()))?;
        if let Some(expected) = expected_sha256 {
            if expected != rev.sha256 {
                return Err(WsError::RevisionMismatch {
                    document_id,
                    revision,
                    expected: expected.to_string(),
                    recorded: rev.sha256.clone(),
                });
            }
        }
        let bound = self.bound_for(&doc, false)?;
        let root = PathBuf::from(&bound.root);
        {
            let _g = self.guard()?;
            // While a relocate or restore copies the workspace, reads never add revisions.
            let busy = self.db(Self::running_move)?.is_some();
            if let Some(current) = self.db(|c| load_doc(c, document_id))? {
                if current.state == DocumentState::Active && !busy {
                    self.detect(&root, &current)?;
                }
            }
            let id = document_id.to_string();
            self.db(|c| {
                c.execute(
                    "UPDATE doc_documents SET opened = 1 WHERE document_id = ?1",
                    params![id],
                )?;
                Ok(())
            })?;
        }
        let bytes = fsops::read_object(&root, &rev.sha256).ok_or(WsError::RevisionUnavailable {
            document_id,
            revision,
        })?;
        Ok(RevisionContent {
            document_id,
            revision,
            sha256: rev.sha256,
            media_type: rev.media_type,
            encoding: "base64".into(),
            bytes: base64::engine::general_purpose::STANDARD.encode(bytes),
            extra: Default::default(),
        })
    }

    pub fn edges(&self, document_id: Uuid, inbound: bool) -> Result<EdgeList, WsError> {
        self.db(|c| {
            let doc = load_doc(c, document_id)?.ok_or_else(|| WsError::NotFound("document not found".into()))?;
            let mut out = Vec::new();
            let rows: Vec<(String, i64, String, Option<String>)> = if inbound {
                let mut stmt = c.prepare(
                    "SELECT e.document_id, e.revision, e.target_json, e.anchor FROM doc_edges e
                     JOIN doc_documents d ON d.document_id = e.document_id AND d.head_revision = e.revision
                     WHERE e.target_document_id = ?1 ORDER BY e.document_id, e.seq",
                )?;
                let r = stmt
                    .query_map(params![document_id.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                r
            } else {
                let mut stmt = c.prepare(
                    "SELECT document_id, revision, target_json, anchor FROM doc_edges
                     WHERE document_id = ?1 AND revision = ?2 ORDER BY seq",
                )?;
                let r = stmt
                    .query_map(params![document_id.to_string(), doc.head_revision as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                r
            };
            for (from, rev, target, anchor) in rows {
                let from_id = parse_uuid(&from)?;
                let from_doc = load_doc(c, from_id)?.ok_or_else(|| WsError::Internal("edge source missing".into()))?;
                if !authorized(c, &from_doc.collection)? {
                    continue;
                }
                let to: EdgeTarget = de(&target)?;
                if let EdgeTarget::Document { document_id: t, .. } = &to {
                    match load_doc(c, *t)? {
                        Some(td) if authorized(c, &td.collection)? => {}
                        _ => continue,
                    }
                }
                out.push(LinkEdge {
                    from: EdgeSource { document_id: from_id, revision: rev as u64 },
                    to,
                    edge: EdgeKind::Link,
                    anchor,
                    extra: Default::default(),
                });
            }
            Ok(EdgeList { items: out, extra: Default::default() })
        })
    }

    // ------------------------------------------------------------------ writes

    /// Creates (or returns) a project collection. F1 and W1 create these on first use; FD1.2
    /// exposes it to tests and later slices, not over HTTP.
    pub fn ensure_project_collection(
        &self,
        project_id: &str,
        role: CollectionRole,
    ) -> Result<Collection, WsError> {
        let _g = self.guard()?;
        let bound = self.require_ready(true)?;
        let segment = project_segment(project_id);
        let (kind, path) = match role {
            CollectionRole::Reports => (
                CollectionKind::ProjectFiles,
                format!("files/projects/{segment}/reports"),
            ),
            CollectionRole::Documents => (
                CollectionKind::ProjectFiles,
                format!("files/projects/{segment}/documents"),
            ),
            CollectionRole::Knowledge => {
                (CollectionKind::Knowledge, format!("knowledge/{segment}"))
            }
            _ => {
                return Err(WsError::InvalidRequest(
                    "not a project collection role".into(),
                ))
            }
        };
        let id = self.tx(|tx| {
            insert_collection(tx, bound.workspace_id, kind, role, Some(project_id), &path)
        })?;
        self.db(|c| load_collection(c, id))?
            .map(|c| collection_wire(&c))
            .ok_or_else(|| WsError::Internal("collection missing".into()))
    }

    /// `POST /v1/collections/{collection_id}/documents`.
    pub fn create_document(
        &self,
        collection_id: Uuid,
        key: &str,
        req: &CreateDocument,
    ) -> Result<RevisionReceipt, WsError> {
        let bytes = decode_bytes(&req.encoding, &req.bytes, &req.sha256)?;
        validate_doc_path(&req.path)?;
        let slug = match &req.slug {
            Some(s) if markdown::is_slug(s) => s.clone(),
            Some(_) => return Err(WsError::InvalidRequest("invalid slug".into())),
            None => {
                let stem = req
                    .path
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(".md")
                    .trim_end_matches(".MD");
                let s = markdown::slugify(stem);
                if s.is_empty() {
                    "document".into()
                } else {
                    s
                }
            }
        };
        let payload = json!({ "collection_id": collection_id, "path": req.path, "slug": req.slug, "sha256": req.sha256 });
        let _g = self.guard()?;
        if let Some(r) = self.db(|c| Self::replay(c, "doc_create", key, &payload))? {
            return Ok(r);
        }
        let collection = self
            .db(|c| load_collection(c, collection_id))?
            .ok_or_else(|| WsError::NotFound("collection not found".into()))?;
        if !self.db(|c| authorized(c, &collection))? {
            return Err(WsError::GrantRevoked("project grant revoked".into()));
        }
        let bound = self.require_ready(true)?;
        if bound.workspace_id != collection.workspace_id {
            return Err(WsError::Unavailable {
                workspace_id: collection.workspace_id,
                reason: apollo_core::documents::UnavailableReason::Missing,
            });
        }
        let occupant: Option<String> = self.db(|c| {
            Ok(c.query_row(
                "SELECT document_id FROM doc_documents WHERE collection_id = ?1 AND state = 'active'
                     AND path = ?2 COLLATE NOCASE",
                params![collection_id.to_string(), req.path],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        if let Some(id) = occupant {
            return Err(WsError::PathOccupied {
                collection_id,
                path: req.path.clone(),
                document_id: parse_uuid(&id)?,
            });
        }
        let root = PathBuf::from(&bound.root);
        if std::fs::symlink_metadata(working_path(&root, &collection, &req.path)).is_ok() {
            return Err(WsError::InvalidRequest(
                "a file that Apollo does not manage already exists at this path".into(),
            ));
        }
        fsops::place_object(&root, &bytes).map_err(super::io_err("place object"))?;
        let document_id = Uuid::new_v4();
        let sections = markdown::authorship(&markdown::sections(&bytes), &[], Author::User);
        let now = now_rfc3339();
        let doc = DocRow {
            document_id,
            collection: collection.clone(),
            slug,
            path: req.path.clone(),
            aliases: vec![],
            state: DocumentState::Active,
            head_revision: 1,
            head_sha256: String::new(),
            pending_replace: None,
            pending_parent_sha256: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let receipt = self.tx(|tx| {
            tx.execute(
                "INSERT INTO doc_documents (document_id, collection_id, slug, path, aliases_json, state,
                     head_revision, head_sha256, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, '[]', 'active', 1, '', ?5, ?5)",
                params![document_id.to_string(), collection_id.to_string(), doc.slug, doc.path, now],
            )?;
            let sha = commit_revision(tx, &doc, 1, None, &bytes, &Creator::User, &sections, true)?;
            let receipt = RevisionReceipt {
                document_id,
                collection_id,
                revision: 1,
                parent_revision: None,
                sha256: sha,
                restored_from: None,
                external_edit_recorded: None,
                replayed: false,
                extra: Default::default(),
            };
            Self::save_receipt(tx, "doc_create", key, &payload, &receipt)?;
            Ok(receipt)
        })?;
        self.finish_replace(&root, &collection, &req.path, &bytes, document_id)?;
        Ok(receipt)
    }

    /// Publishes a reviewed report as revision 1 of a new document (workflows contract
    /// section 7). The document, its revision and the run's success receipt commit in one
    /// profile transaction: `run_side` confirms the run's authority, commits its outcome and
    /// returns the revision evidence, or a refusal reason that rolls everything back.
    pub fn publish_reviewed_report(
        &self,
        run_id: Uuid,
        collection_id: Uuid,
        path: &str,
        slug: Option<&str>,
        bytes: &[u8],
        run_side: impl FnOnce(
            &rusqlite::Transaction<'_>,
            &apollo_core::documents::RevisionRef,
        ) -> Result<
            Result<Vec<apollo_core::documents::DocumentEvidenceRef>, &'static str>,
            WsError,
        >,
    ) -> Result<Result<apollo_core::documents::RevisionRef, &'static str>, WsError> {
        validate_doc_path(path)?;
        let slug = match slug {
            Some(s) if markdown::is_slug(s) => s.to_string(),
            Some(_) => return Err(WsError::InvalidRequest("invalid slug".into())),
            None => {
                let stem = path
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(".md");
                let s = markdown::slugify(stem);
                if s.is_empty() {
                    "report".into()
                } else {
                    s
                }
            }
        };
        let _g = self.guard()?;
        let collection = self
            .db(|c| load_collection(c, collection_id))?
            .ok_or_else(|| WsError::NotFound("collection not found".into()))?;
        let bound = match self.require_ready(true) {
            Ok(bound) => bound,
            Err(WsError::Unselected(_)) => return Ok(Err("workspace_unselected")),
            Err(WsError::Unavailable { .. } | WsError::Busy { .. }) => {
                return Ok(Err("workspace_unavailable"))
            }
            Err(other) => return Err(other),
        };
        if bound.workspace_id != collection.workspace_id {
            return Ok(Err("workspace_unavailable"));
        }
        let root = PathBuf::from(&bound.root);
        let occupied: Option<String> = self.db(|c| {
            Ok(c.query_row(
                "SELECT document_id FROM doc_documents WHERE collection_id = ?1 AND state = 'active'
                     AND path = ?2 COLLATE NOCASE",
                params![collection_id.to_string(), path],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        if occupied.is_some()
            || std::fs::symlink_metadata(working_path(&root, &collection, path)).is_ok()
        {
            return Ok(Err("path_occupied"));
        }
        fsops::place_object(&root, bytes).map_err(super::io_err("place object"))?;
        let document_id = Uuid::new_v4();
        let sections = markdown::authorship(&markdown::sections(bytes), &[], Author::Agent);
        let now = now_rfc3339();
        let doc = DocRow {
            document_id,
            collection: collection.clone(),
            slug,
            path: path.to_string(),
            aliases: vec![],
            state: DocumentState::Active,
            head_revision: 1,
            head_sha256: String::new(),
            pending_replace: None,
            pending_parent_sha256: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let refused: std::cell::Cell<Option<&'static str>> = std::cell::Cell::new(None);
        let outcome = self.tx(|tx| {
            tx.execute(
                "INSERT INTO doc_documents (document_id, collection_id, slug, path, aliases_json, state,
                     head_revision, head_sha256, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, '[]', 'active', 1, '', ?5, ?5)",
                params![document_id.to_string(), collection_id.to_string(), doc.slug, doc.path, now],
            )?;
            let creator = Creator::Attempt { run_id };
            let sha = commit_revision(tx, &doc, 1, None, bytes, &creator, &sections, true)?;
            let revision = apollo_core::documents::RevisionRef {
                collection_id,
                document_id,
                revision: 1,
                sha256: sha,
            };
            match run_side(tx, &revision)? {
                Ok(evidence) => {
                    tx.execute(
                        "UPDATE doc_revisions SET evidence_json = ?1
                         WHERE document_id = ?2 AND revision = 1",
                        params![ser(&evidence)?, document_id.to_string()],
                    )?;
                    Ok(revision)
                }
                Err(reason) => {
                    refused.set(Some(reason));
                    Err(WsError::Internal("publication refused".into()))
                }
            }
        });
        match outcome {
            Ok(revision) => {
                self.finish_replace(&root, &collection, path, bytes, document_id)?;
                Ok(Ok(revision))
            }
            Err(err) => match refused.get() {
                Some(reason) => Ok(Err(reason)),
                None => Err(err),
            },
        }
    }

    fn finish_replace(
        &self,
        root: &Path,
        collection: &CollectionRow,
        path: &str,
        bytes: &[u8],
        document_id: Uuid,
    ) -> Result<(), WsError> {
        // A failed replace leaves the pending marker for start-up or next-access settlement.
        if write_working(root, collection, path, bytes).is_ok() {
            let id = document_id.to_string();
            self.db(|c| {
                c.execute(
                    "UPDATE doc_documents SET pending_replace = NULL, pending_parent_sha256 = NULL
                     WHERE document_id = ?1",
                    params![id],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// `POST /v1/documents/{document_id}/revisions` (section 6.3 optimistic write).
    pub fn write_revision(
        &self,
        document_id: Uuid,
        key: &str,
        req: &WriteRevision,
    ) -> Result<RevisionReceipt, WsError> {
        let bytes = decode_bytes(&req.encoding, &req.bytes, &req.sha256)?;
        let payload = json!({ "document_id": document_id, "expected_parent": req.expected_parent, "sha256": req.sha256 });
        self.revise(
            document_id,
            key,
            "doc_write",
            &payload,
            req.expected_parent,
            bytes,
            None,
        )
    }

    /// `POST /v1/documents/{document_id}/restore` (section 6.6 restore-as-new).
    pub fn restore_revision(
        &self,
        document_id: Uuid,
        key: &str,
        req: &RestoreRevision,
    ) -> Result<RevisionReceipt, WsError> {
        if req.revision >= req.expected_parent {
            return Err(WsError::InvalidRequest(
                "restore must name an earlier revision than the head".into(),
            ));
        }
        let payload = json!({ "document_id": document_id, "revision": req.revision, "expected_parent": req.expected_parent });
        let source = self
            .db(|c| {
                if load_doc(c, document_id)?.is_none() {
                    return Err(WsError::NotFound("document not found".into()));
                }
                load_rev(c, document_id, req.revision)
            })?
            .ok_or_else(|| WsError::NotFound("revision not found".into()))?;
        self.revise(
            document_id,
            key,
            "doc_restore",
            &payload,
            req.expected_parent,
            Vec::new(),
            Some(source),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn revise(
        &self,
        document_id: Uuid,
        key: &str,
        command: &str,
        payload: &Value,
        expected_parent: u64,
        bytes: Vec<u8>,
        restore: Option<RevRow>,
    ) -> Result<RevisionReceipt, WsError> {
        let _g = self.guard()?;
        if let Some(r) = self.db(|c| Self::replay(c, command, key, payload))? {
            return Ok(r);
        }
        let doc = self.doc_for_content(document_id)?;
        let bound = self.bound_for(&doc, true)?;
        let root = PathBuf::from(&bound.root);
        if let Some(edit) = self.detect(&root, &doc)? {
            let current = self
                .db(|c| load_doc(c, document_id))?
                .ok_or_else(|| WsError::Internal("document vanished".into()))?;
            return Err(WsError::RevisionConflict {
                document_id,
                expected_parent,
                current_revision: current.head_revision,
                current_sha256: current.head_sha256,
                external_edit_recorded: Some(edit),
            });
        }
        let doc = self
            .db(|c| load_doc(c, document_id))?
            .ok_or_else(|| WsError::Internal("document vanished".into()))?;
        if doc.head_revision != expected_parent {
            return Err(WsError::RevisionConflict {
                document_id,
                expected_parent,
                current_revision: doc.head_revision,
                current_sha256: doc.head_sha256,
                external_edit_recorded: None,
            });
        }
        let (bytes, sections, restored_from) = match restore {
            None => {
                let head = self
                    .db(|c| load_rev(c, document_id, doc.head_revision))?
                    .ok_or_else(|| WsError::Internal("head revision missing".into()))?;
                let sections = markdown::authorship(
                    &markdown::sections(&bytes),
                    &parent_sections(&head),
                    Author::User,
                );
                (bytes, sections, None)
            }
            Some(src) => {
                let bytes =
                    fsops::read_object(&root, &src.sha256).ok_or(WsError::RevisionUnavailable {
                        document_id,
                        revision: src.revision,
                    })?;
                (bytes, src.sections.clone(), Some(src.revision))
            }
        };
        fsops::place_object(&root, &bytes).map_err(super::io_err("place object"))?;
        let revision = doc.head_revision + 1;
        let receipt = self.tx(|tx| {
            let sha = commit_revision(
                tx,
                &doc,
                revision,
                restored_from,
                &bytes,
                &Creator::User,
                &sections,
                true,
            )?;
            let receipt = RevisionReceipt {
                document_id,
                collection_id: doc.collection.collection_id,
                revision,
                parent_revision: Some(revision - 1),
                sha256: sha,
                restored_from,
                external_edit_recorded: None,
                replayed: false,
                extra: Default::default(),
            };
            Self::save_receipt(tx, command, key, payload, &receipt)?;
            Ok(receipt)
        })?;
        self.finish_replace(&root, &doc.collection, &doc.path, &bytes, document_id)?;
        Ok(receipt)
    }
}

pub(crate) fn doc_ids_of_workspace(
    c: &Connection,
    workspace_id: Uuid,
) -> Result<Vec<Uuid>, WsError> {
    let mut stmt = c.prepare(
        "SELECT d.document_id FROM doc_documents d JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 ORDER BY d.document_id",
    )?;
    let mut out = Vec::new();
    for row in stmt.query_map(params![workspace_id.to_string()], |r| r.get::<_, String>(0))? {
        out.push(parse_uuid(&row?)?);
    }
    Ok(out)
}

/// Every revision object digest recorded for a workspace, with its byte length.
pub(crate) fn objects_of_workspace(
    c: &Connection,
    workspace_id: Uuid,
) -> Result<Vec<(String, u64)>, WsError> {
    let mut stmt = c.prepare(
        "SELECT DISTINCT r.sha256, r.byte_length FROM doc_revisions r
         JOIN doc_documents d ON d.document_id = r.document_id
         JOIN doc_collections c ON c.collection_id = d.collection_id
         WHERE c.workspace_id = ?1 ORDER BY r.sha256",
    )?;
    let mut out = Vec::new();
    for row in stmt.query_map(params![workspace_id.to_string()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (sha, len) = row?;
        out.push((sha, len as u64));
    }
    Ok(out)
}

/// Revisions of a workspace whose object is missing or fails its digest under `root`.
pub(crate) fn count_unavailable_objects(
    ws: &Workspaces,
    workspace_id: Uuid,
    root: &Path,
) -> Result<u64, WsError> {
    let revisions: Vec<String> = ws.db(|c| {
        let mut stmt = c.prepare(
            "SELECT r.sha256 FROM doc_revisions r JOIN doc_documents d ON d.document_id = r.document_id
             JOIN doc_collections c ON c.collection_id = d.collection_id WHERE c.workspace_id = ?1",
        )?;
        let r = stmt
            .query_map(params![workspace_id.to_string()], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(r)
    })?;
    let mut ok = std::collections::HashMap::new();
    let mut missing = 0;
    for sha in revisions {
        let good = *ok
            .entry(sha.clone())
            .or_insert_with(|| fsops::object_ok(root, &sha));
        if !good {
            missing += 1;
        }
    }
    Ok(missing)
}

/// Start-up settlement: pending replaces, then detection for documents opened since the last
/// start (section 6.3, policy P5).
pub(crate) fn startup_settle(ws: &Workspaces, bound: &Bound) -> Result<(), WsError> {
    let root = PathBuf::from(&bound.root);
    let ids: Vec<Uuid> = ws.db(|c| {
        let mut stmt = c.prepare(
            "SELECT d.document_id FROM doc_documents d JOIN doc_collections c ON c.collection_id = d.collection_id
             WHERE c.workspace_id = ?1 AND d.state = 'active' AND (d.opened = 1 OR d.pending_replace IS NOT NULL)",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![bound.workspace_id.to_string()], |r| r.get::<_, String>(0))? {
            out.push(parse_uuid(&row?)?);
        }
        Ok(out)
    })?;
    for id in ids {
        if let Some(doc) = ws.db(|c| load_doc(c, id))? {
            ws.detect(&root, &doc)?;
        }
        let s = id.to_string();
        ws.db(|c| {
            c.execute(
                "UPDATE doc_documents SET opened = 0 WHERE document_id = ?1",
                params![s],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}
