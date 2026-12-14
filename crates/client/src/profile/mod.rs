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
            let abs = path.canonicalize().or_else(|_| {
                if path.is_absolute() {
                    Ok(path.to_path_buf())
                } else {
                    std::env::current_dir()
                        .map(|cwd| cwd.join(path))
                        .and_then(|p| p.canonicalize())
                }
            });
            abs.map_err(|e| ClientError::Message(format!("data root inaccessible: {e}")))
        }
        None => {
            let base = std::env::var("LOCALAPPDATA")
                .map_err(|_| ClientError::Message("LOCALAPPDATA missing".into()))?;
            Ok(PathBuf::from(base).join("Apollo").join("data"))
        }
    }
}

pub fn read_discovery(data_root: &Path) -> Result<Discovery, ClientError> {
    let path = data_root.join("runtime").join("endpoint.json");
    let bytes = std::fs::read(&path)
        .map_err(|e| ClientError::Message(format!("discovery unreadable: {e}")))?;
    let discovery: Discovery = serde_json::from_slice(&bytes)?;
    Ok(discovery)
}
