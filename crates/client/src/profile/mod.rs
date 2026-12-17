mod checks;

use std::path::{Path, PathBuf};

use apollo_core::wire::Discovery;
use serde::Deserialize;
use uuid::Uuid;

use crate::error::ClientError;

pub use checks::{validate_existing_profile_root, validate_profile_root};

#[cfg(windows)]
pub use checks::win;

pub fn resolve_data_root(explicit: Option<&Path>) -> Result<PathBuf, ClientError> {
    match explicit {
        Some(path) => {
            if !path.is_absolute() {
                return Err(ClientError::api(
                    "invalid_request",
                    "data-dir must be an absolute path",
                ));
            }
            #[cfg(windows)]
            validate_existing_profile_root(path)?;
            Ok(path.to_path_buf())
        }
        None => {
            let base = std::env::var("LOCALAPPDATA")
                .map_err(|_| ClientError::api("invalid_request", "LOCALAPPDATA missing"))?;
            Ok(PathBuf::from(base).join("Apollo").join("data"))
        }
    }
}

pub fn read_discovery(data_root: &Path) -> Result<Discovery, ClientError> {
    validate_profile_root(data_root)?;
    let runtime = data_root.join("runtime");
    validate_profile_root(&runtime)?;
    #[cfg(windows)]
    let bytes = read_file_on_opened_handle(
        &data_root.join("runtime").join("endpoint.json"),
        "discovery_unreadable",
    )?;
    #[cfg(not(windows))]
    let bytes = std::fs::read(data_root.join("runtime").join("endpoint.json"))
        .map_err(|e| ClientError::api("discovery_unreadable", e.to_string()))?;
    let discovery: Discovery = serde_json::from_slice(&bytes)?;
    validate_discovery_tuple(&discovery)?;
    validate_discovery_profile_identity(data_root, &discovery)?;
    Ok(discovery)
}

#[derive(Debug, Deserialize)]
struct StoredProfile {
    profile_id: Uuid,
}

fn validate_discovery_profile_identity(
    data_root: &Path,
    discovery: &Discovery,
) -> Result<(), ClientError> {
    let profile_path = data_root.join("profile.json");
    if !profile_path.exists() {
        return Err(ClientError::api(
            "profile_identity_missing",
            "profile.json missing for discovery",
        ));
    }
    #[cfg(windows)]
    let bytes = read_file_on_opened_handle(&profile_path, "profile_identity_missing")?;
    #[cfg(not(windows))]
    let bytes = std::fs::read(&profile_path)
        .map_err(|e| ClientError::api("profile_identity_missing", e.to_string()))?;
    let stored: StoredProfile = serde_json::from_slice(&bytes)
        .map_err(|e| ClientError::api("profile_identity_missing", e.to_string()))?;
    if stored.profile_id != discovery.profile_id {
        return Err(ClientError::api(
            "profile_mismatch",
            "discovery profile_id does not match profile.json",
        ));
    }
    Ok(())
}

pub fn validate_discovery_tuple(discovery: &Discovery) -> Result<(), ClientError> {
    if discovery.scheme != "https" {
        return Err(ClientError::api(
            "invalid_host",
            "discovery scheme must be https",
        ));
    }
    if discovery.host != "127.0.0.1" {
        return Err(ClientError::api(
            "invalid_host",
            "discovery host must be 127.0.0.1",
        ));
    }
    if discovery.port == 0 {
        return Err(ClientError::api("invalid_host", "discovery port invalid"));
    }
    Ok(())
}

#[cfg(windows)]
fn read_file_on_opened_handle(
    path: &Path,
    missing_code: &'static str,
) -> Result<Vec<u8>, ClientError> {
    use checks::win::{
        open_file_read_validate_or_missing, verify_owner_and_dacl, verify_regular_file, HandleGuard,
    };

    let handle = open_file_read_validate_or_missing(path, missing_code)?;
    let _g = HandleGuard(handle);
    verify_regular_file(handle)?;
    verify_owner_and_dacl(handle)?;
    unsafe {
        use windows::Win32::Storage::FileSystem::{GetFileSizeEx, ReadFile};
        let mut size = 0i64;
        GetFileSizeEx(handle, &mut size)
            .map_err(|e| ClientError::api("discovery_unreadable", format!("size: {e}")))?;
        let mut buf = vec![0u8; size.max(0) as usize];
        let mut read = 0u32;
        ReadFile(handle, Some(&mut buf), Some(&mut read), None)
            .map_err(|e| ClientError::api("discovery_unreadable", format!("read: {e}")))?;
        buf.truncate(read as usize);
        Ok(buf)
    }
}
