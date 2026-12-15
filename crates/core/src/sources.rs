use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

/// Maximum accepted Markdown source size (256 KiB).
pub const MAX_SOURCE_BYTES: usize = 256 * 1024;

/// Frozen media type for Markdown reports and source snapshots.
pub const MEDIA_TYPE_MARKDOWN: &str = "text/markdown; charset=utf-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsFileIdentity {
    pub volume_serial: u32,
    pub file_index_high: u32,
    pub file_index_low: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedSource {
    pub ref_id: Uuid,
    pub source_id: String,
    pub source_order: i64,
    pub sha256: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub file_identity: Option<WindowsFileIdentity>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SourceResolutionError {
    #[error("grant revoked: {0}")]
    GrantRevoked(String),
    #[error("cross-project source denied: {0}")]
    CrossProjectDenied(String),
    #[error("source not found: {0}")]
    NotFound(String),
    #[error("scope escape rejected: {0}")]
    ScopeEscape(String),
    #[error("source replaced during resolution: {0}")]
    SourceReplaced(String),
    #[error("invalid markdown input: {0}")]
    InvalidInput(String),
    #[error("run not active: {0}")]
    RunNotActive(String),
    #[error("service draining")]
    ServiceDraining,
    #[error("internal source resolution error: {0}")]
    Internal(String),
}

impl SourceResolutionError {
    pub fn outcome_reason(&self) -> &'static str {
        match self {
            Self::GrantRevoked(_) => "grant_revoked",
            Self::CrossProjectDenied(_) => "grant_revoked",
            Self::NotFound(_) => "input_unavailable",
            Self::ScopeEscape(_) => "scope_escape",
            Self::SourceReplaced(_) => "source_replaced",
            Self::InvalidInput(_) => "input_unavailable",
            Self::RunNotActive(_) => "stop_requested",
            Self::ServiceDraining => "service_draining",
            Self::Internal(_) => "internal_error",
        }
    }
}

/// Computes a lowercase 64-character hexadecimal SHA-256 digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Validates that the registered or resolved file has an accepted Markdown extension.
pub fn validate_markdown_extension(path: &Path) -> Result<(), SourceResolutionError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("md" | "markdown") => Ok(()),
        _ => Err(SourceResolutionError::InvalidInput(
            "source file must have .md or .markdown extension".into(),
        )),
    }
}

/// Validates bounded, non-empty, NUL-free UTF-8 Markdown input bytes.
pub fn validate_markdown_bytes(bytes: &[u8]) -> Result<&str, SourceResolutionError> {
    if bytes.is_empty() {
        return Err(SourceResolutionError::InvalidInput(
            "markdown source must not be empty".into(),
        ));
    }
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(SourceResolutionError::InvalidInput(format!(
            "markdown source exceeds maximum size of {MAX_SOURCE_BYTES} bytes"
        )));
    }
    if bytes.contains(&0) {
        return Err(SourceResolutionError::InvalidInput(
            "markdown source must not contain NUL bytes".into(),
        ));
    }
    std::str::from_utf8(bytes).map_err(|_| {
        SourceResolutionError::InvalidInput("markdown source must be valid UTF-8".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vector() {
        // Matches examples.json "exact-content" ("hello\n")
        assert_eq!(
            sha256_hex(b"hello\n"),
            "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03"
        );
    }

    #[test]
    fn validates_markdown_bounds_and_encoding() {
        assert!(validate_markdown_bytes(b"# Policy\nContent\n").is_ok());
        assert!(matches!(
            validate_markdown_bytes(b""),
            Err(SourceResolutionError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_markdown_bytes(&vec![b'a'; MAX_SOURCE_BYTES + 1]),
            Err(SourceResolutionError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_markdown_bytes(b"hello\0world"),
            Err(SourceResolutionError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_markdown_bytes(&[0xff, 0xfe]),
            Err(SourceResolutionError::InvalidInput(_))
        ));
    }

    #[test]
    fn validates_markdown_extension_case_insensitively() {
        assert!(validate_markdown_extension(Path::new("doc.md")).is_ok());
        assert!(validate_markdown_extension(Path::new("doc.MARKDOWN")).is_ok());
        assert!(matches!(
            validate_markdown_extension(Path::new("doc.txt")),
            Err(SourceResolutionError::InvalidInput(_))
        ));
    }
}
