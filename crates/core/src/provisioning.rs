use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::admission::{parse_strict_json_object, MAX_REQUEST_BYTES};
use crate::wire::{RegisterProject, RegisterSource};

pub const MAX_OPAQUE_ID_LEN: usize = 128;
pub const MAX_PATH_LEN: usize = 4096;
pub const SEMANTIC_PROVISIONING_PAYLOAD_VERSION: i64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProvisioningError {
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("grant revoked: {0}")]
    GrantRevoked(String),
    #[error("scope escape: {0}")]
    ScopeEscape(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("idempotency conflict")]
    IdempotencyConflict,
    #[error("already exists: {0}")]
    AlreadyExists(String),
    #[error("service draining")]
    ServiceDraining,
    #[error("internal error: {0}")]
    Internal(String),
    /// Documents contract 2.6: the path equals, contains or sits inside a workspace root.
    #[error("invalid request: the path overlaps an Apollo workspace")]
    OverlapsWorkspace,
}

impl ProvisioningError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) | Self::OverlapsWorkspace => "invalid_request",
            Self::GrantRevoked(_) => "grant_revoked",
            Self::ScopeEscape(_) => "scope_escape",
            Self::NotFound(_) => "not_found",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::AlreadyExists(_) => "already_exists",
            Self::ServiceDraining => "service_draining",
            Self::Internal(_) => "internal_error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisioningCommand {
    RegisterProject,
    RegisterSource,
}

impl ProvisioningCommand {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RegisterProject => "register_project",
            Self::RegisterSource => "register_source",
        }
    }
}

pub fn validate_opaque_id(label: &str, raw: &str) -> Result<(), ProvisioningError> {
    if raw.is_empty() || raw.len() > MAX_OPAQUE_ID_LEN {
        return Err(ProvisioningError::InvalidRequest(format!(
            "{label} must be 1..={MAX_OPAQUE_ID_LEN} ASCII characters"
        )));
    }
    if raw == "." || raw == ".." {
        return Err(ProvisioningError::InvalidRequest(format!(
            "{label} must not be '.' or '..'"
        )));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(ProvisioningError::InvalidRequest(format!(
            "{label} contains invalid characters"
        )));
    }
    Ok(())
}

pub fn validate_path_string(label: &str, raw: &str) -> Result<(), ProvisioningError> {
    let len = raw.chars().count();
    if len == 0 || len > MAX_PATH_LEN {
        return Err(ProvisioningError::InvalidRequest(format!(
            "{label} must be 1..={MAX_PATH_LEN} characters"
        )));
    }
    if raw.contains('\0') {
        return Err(ProvisioningError::InvalidRequest(format!(
            "{label} must not contain NUL characters"
        )));
    }
    Ok(())
}

/// Pure lexical normalization for standard paths used in semantic idempotency payloads
/// (does not touch the filesystem so replays after revocation/removal remain deterministic).
/// Preserves verbatim (`\\?\`), device (`\\.\`), NT (`\??\`), and UNC (`\\`, `//`) prefixes
/// verbatim without rewriting or stripping their namespace meaning.
pub fn normalize_lexical_path(raw: &str) -> String {
    if raw.starts_with(r"\\") || raw.starts_with("//") || raw.starts_with(r"\??\") {
        return raw.to_string();
    }
    let mut text = raw.replace('/', "\\");
    while text.ends_with('\\') && text.len() > 3 {
        text.pop();
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticRegisterProjectPayload {
    pub version: i64,
    pub project_id: String,
    pub scope_root: String,
    pub grant_read: bool,
}

impl SemanticRegisterProjectPayload {
    pub fn from_request(req: &RegisterProject) -> Result<Self, ProvisioningError> {
        validate_register_project(req)?;
        Ok(Self {
            version: SEMANTIC_PROVISIONING_PAYLOAD_VERSION,
            project_id: req.project_id.clone(),
            scope_root: normalize_lexical_path(&req.scope_root),
            grant_read: req.grant_read,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticRegisterSourcePayload {
    pub version: i64,
    pub project_id: String,
    pub source_id: String,
    pub path: String,
    pub grant_read: bool,
}

impl SemanticRegisterSourcePayload {
    pub fn from_request(project_id: &str, req: &RegisterSource) -> Result<Self, ProvisioningError> {
        validate_opaque_id("project_id", project_id)?;
        validate_register_source(req)?;
        Ok(Self {
            version: SEMANTIC_PROVISIONING_PAYLOAD_VERSION,
            project_id: project_id.to_string(),
            source_id: req.source_id.clone(),
            path: normalize_lexical_path(&req.path),
            grant_read: req.grant_read,
        })
    }
}

pub fn validate_register_project(req: &RegisterProject) -> Result<(), ProvisioningError> {
    validate_opaque_id("project_id", &req.project_id)?;
    validate_path_string("scope_root", &req.scope_root)?;
    if !req.grant_read {
        return Err(ProvisioningError::InvalidRequest(
            "grant_read must be true to register a project".into(),
        ));
    }
    Ok(())
}

pub fn validate_register_source(req: &RegisterSource) -> Result<(), ProvisioningError> {
    validate_opaque_id("source_id", &req.source_id)?;
    validate_path_string("path", &req.path)?;
    if !req.grant_read {
        return Err(ProvisioningError::InvalidRequest(
            "grant_read must be true to register a source".into(),
        ));
    }
    Ok(())
}

pub fn parse_strict_register_project_json(
    bytes: &[u8],
) -> Result<RegisterProject, ProvisioningError> {
    let value = parse_strict_json_object(bytes, MAX_REQUEST_BYTES, "register_project")
        .map_err(ProvisioningError::InvalidRequest)?;
    let req: RegisterProject = serde_json::from_value(value).map_err(|err| {
        ProvisioningError::InvalidRequest(format!("invalid register_project payload: {err}"))
    })?;
    validate_register_project(&req)?;
    Ok(req)
}

pub fn parse_strict_register_source_json(
    bytes: &[u8],
) -> Result<RegisterSource, ProvisioningError> {
    let value = parse_strict_json_object(bytes, MAX_REQUEST_BYTES, "register_source")
        .map_err(ProvisioningError::InvalidRequest)?;
    let req: RegisterSource = serde_json::from_value(value).map_err(|err| {
        ProvisioningError::InvalidRequest(format!("invalid register_source payload: {err}"))
    })?;
    validate_register_source(&req)?;
    Ok(req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_id_rejects_dot_segments_and_allows_normal_dotted_ids() {
        assert!(validate_opaque_id("project_id", ".").is_err());
        assert!(validate_opaque_id("project_id", "..").is_err());
        assert!(validate_opaque_id("project_id", "policy.v1").is_ok());
        assert!(validate_opaque_id("source_id", "a.b.c:1-2_3").is_ok());
    }

    #[test]
    fn normalize_lexical_path_preserves_verbatim_device_and_unc_prefixes() {
        assert_eq!(
            normalize_lexical_path(r"\\?\C:\Workspace\proj"),
            r"\\?\C:\Workspace\proj"
        );
        assert_eq!(
            normalize_lexical_path(r"\\?\UNC\server\share\proj"),
            r"\\?\UNC\server\share\proj"
        );
        assert_eq!(normalize_lexical_path(r"\\.\C:\proj"), r"\\.\C:\proj");
        assert_eq!(
            normalize_lexical_path(r"\\server\share\proj"),
            r"\\server\share\proj"
        );
        assert_eq!(
            normalize_lexical_path("C:/Workspace/proj/"),
            r"C:\Workspace\proj"
        );
    }
}
