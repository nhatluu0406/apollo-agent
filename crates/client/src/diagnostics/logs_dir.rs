//! Validated `logs/` open (no creation).

use std::path::{Path, PathBuf};

use crate::error::ClientError;

#[cfg(windows)]
pub fn open_validated_logs_dir(root: &Path) -> Result<PathBuf, ClientError> {
    use crate::profile::win::{
        open_directory_reparse_aware, reject_reparse_point, verify_owner_and_dacl, HandleGuard,
    };

    let logs = root.join("logs");
    if !logs.exists() {
        return Err(ClientError::api("log_dir_missing", "logs directory absent"));
    }
    let handle = open_directory_reparse_aware(&logs)?;
    let _guard = HandleGuard(handle);
    reject_reparse_point(handle)?;
    verify_owner_and_dacl(handle)?;
    Ok(logs)
}

#[cfg(not(windows))]
pub fn open_validated_logs_dir(root: &Path) -> Result<PathBuf, ClientError> {
    let logs = root.join("logs");
    if !logs.is_dir() {
        return Err(ClientError::api("log_dir_missing", "logs directory absent"));
    }
    Ok(logs)
}
