mod checks;

use std::path::{Path, PathBuf};

use apollo_core::wire::Discovery;

use crate::error::ClientError;

pub use checks::validate_profile_root;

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
            {
                if path.exists() {
                    validate_profile_root(path)?;
                }
            }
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
    let bytes = read_file_on_opened_handle(&data_root.join("runtime").join("endpoint.json"))?;
    #[cfg(not(windows))]
    let bytes = std::fs::read(data_root.join("runtime").join("endpoint.json"))
        .map_err(|e| ClientError::api("discovery_unreadable", e.to_string()))?;
    let discovery: Discovery = serde_json::from_slice(&bytes)?;
    validate_discovery_tuple(&discovery)?;
    Ok(discovery)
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
fn read_file_on_opened_handle(path: &Path) -> Result<Vec<u8>, ClientError> {
    use checks::win::{
        open_file_read_validate, verify_owner_and_dacl, verify_regular_file, HandleGuard,
    };

    let handle = open_file_read_validate(path)?;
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
