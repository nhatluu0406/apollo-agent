use std::path::{Path, PathBuf};

use apollo_client::profile;
use apollo_client::ClientError;

use crate::error::LaunchError;

/// Bundle layout resolved from the launcher image (contract 2.1).
#[derive(Debug, Clone)]
pub struct BundlePaths {
    pub exe: PathBuf,
    pub bundle_dir: PathBuf,
    pub runner: PathBuf,
    pub default_data_root: PathBuf,
}

impl BundlePaths {
    /// Resolve every path from the opened launcher image, never from cwd/PATH/registry.
    pub fn resolve() -> Result<Self, LaunchError> {
        let exe = std::env::current_exe().map_err(|e| {
            LaunchError::typed("invalid_request", format!("current_exe failed: {e}"))
        })?;
        Self::resolve_from_exe(&exe)
    }

    /// Test/helper entry that resolves as if `exe` were the launcher image.
    pub fn resolve_from_exe(exe: &Path) -> Result<Self, LaunchError> {
        let exe = canonicalize_exe(exe)?;
        let bundle_dir = exe
            .parent()
            .ok_or_else(|| {
                LaunchError::typed("invalid_request", "launcher image has no parent directory")
            })?
            .to_path_buf();
        let runner = bundle_dir.join("apollo-runner.exe");
        validate_runner(&runner)?;
        let default_data_root = profile::portable_data_root(&bundle_dir);
        Ok(Self {
            exe,
            bundle_dir,
            runner,
            default_data_root,
        })
    }
}

/// Portable root is the sibling `data/`; `--data-dir` must be absolute with no LOCALAPPDATA fallback.
pub fn resolve_profile_root(
    bundle: &BundlePaths,
    explicit: Option<&Path>,
) -> Result<PathBuf, LaunchError> {
    match explicit {
        None => Ok(bundle.default_data_root.clone()),
        Some(path) => {
            if !path.is_absolute() {
                return Err(LaunchError::typed(
                    "invalid_request",
                    "data-dir must be an absolute path",
                ));
            }
            match profile::validate_existing_profile_root(path) {
                Ok(_) => Ok(path.to_path_buf()),
                Err(err) => Err(LaunchError::from_client(&err)),
            }
        }
    }
}

/// L3: when the root exists, run client profile checks.
pub fn validate_root_if_present(root: &Path) -> Result<(), LaunchError> {
    match profile::validate_existing_profile_root(root) {
        Ok(true) => profile::validate_profile_root(root).map_err(|e| LaunchError::from_client(&e)),
        Ok(false) => Ok(()),
        Err(err) => Err(LaunchError::from_client(&err)),
    }
}

/// L6 precondition: the runner has created the root and it passes the client profile checks.
pub fn validate_root(root: &Path) -> Result<(), LaunchError> {
    profile::validate_profile_root(root).map_err(|err| LaunchError::from_client(&err))
}

fn canonicalize_exe(exe: &Path) -> Result<PathBuf, LaunchError> {
    #[cfg(windows)]
    {
        use apollo_client::profile::win::{
            final_path_by_handle, open_file_read_validate, reject_reparse_point,
            verify_regular_file, HandleGuard,
        };

        let handle = open_file_read_validate(exe).map_err(map_exe_open_error)?;
        let _guard = HandleGuard(handle);
        verify_regular_file(handle).map_err(|e| LaunchError::from_client(&e))?;
        reject_reparse_point(handle).map_err(|e| LaunchError::from_client(&e))?;
        final_path_by_handle(handle).map_err(|e| LaunchError::from_client(&e))
    }
    #[cfg(not(windows))]
    {
        std::fs::canonicalize(exe)
            .map_err(|e| LaunchError::typed("invalid_request", format!("canonicalize: {e}")))
    }
}

fn validate_runner(runner: &Path) -> Result<(), LaunchError> {
    if !runner.exists() {
        return Err(LaunchError::typed(
            "runner_missing",
            format!("runner not found: {}", runner.display()),
        ));
    }
    #[cfg(windows)]
    {
        use apollo_client::profile::win::{
            open_file_read_validate, reject_reparse_point, verify_regular_file, HandleGuard,
        };

        let handle = open_file_read_validate(runner).map_err(|e| {
            LaunchError::typed(
                "runner_missing",
                format!("runner not usable: {}", e.message()),
            )
        })?;
        let _guard = HandleGuard(handle);
        verify_regular_file(handle)
            .map_err(|_| LaunchError::typed("runner_missing", "runner is not a regular file"))?;
        reject_reparse_point(handle)
            .map_err(|_| LaunchError::typed("runner_missing", "runner path is a reparse point"))?;
    }
    #[cfg(not(windows))]
    {
        let meta = std::fs::symlink_metadata(runner)
            .map_err(|e| LaunchError::typed("runner_missing", format!("runner metadata: {e}")))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(LaunchError::typed(
                "runner_missing",
                "runner is not a regular file",
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn map_exe_open_error(err: ClientError) -> LaunchError {
    LaunchError::typed(
        "invalid_request",
        format!("launcher image: {}", err.message()),
    )
}
