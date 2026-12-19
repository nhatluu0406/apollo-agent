//! L6 — Desktop-owned entries beneath the validated profile root (contract 2.2 and 2.4).

use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use apollo_client::profile::win::{
    create_protected_directory, final_path_by_handle, open_protected_owner_lock,
    reject_reparse_point, verify_owner_and_dacl, HandleGuard,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

use crate::error::LaunchError;
use crate::paths::validate_root;

/// Holds the profile root for one Desktop process. Keep it alive until the window is gone.
pub struct DesktopProfile {
    _diagnostics: crate::diagnostics::DesktopDiagnostics,
    user_data_folder: PathBuf,
    // Opened without delete sharing, so the validated folder cannot be renamed or replaced between
    // this check and WebView2 opening it by path. Drops before the lock.
    _user_data_pin: HandleGuard,
    _lock: File,
}

impl DesktopProfile {
    /// Validate the root, take `desktop.lock`, then create or validate `webview/`.
    pub fn acquire(root: &Path) -> Result<Self, LaunchError> {
        validate_root(root)?;
        let lock = open_protected_owner_lock(&root.join("desktop.lock")).map_err(lock_error)?;
        let folder = root.join("webview");
        create_protected_directory(&folder).map_err(|err| LaunchError::from_client(&err))?;
        let pin = pin_directory(&folder)?;
        verify_owner_and_dacl(pin.0).map_err(|err| LaunchError::from_client(&err))?;
        let user_data_folder =
            final_path_by_handle(pin.0).map_err(|err| LaunchError::from_client(&err))?;
        // WebView2 writes through this child, so a redirected one would also leave the root.
        let browser_data = folder.join("EBWebView");
        if browser_data.symlink_metadata().is_ok() {
            pin_directory(&browser_data)?;
        }
        Ok(Self {
            _diagnostics: crate::diagnostics::DesktopDiagnostics::start(root),
            user_data_folder,
            _user_data_pin: pin,
            _lock: lock,
        })
    }

    /// Final path of the validated `webview/` folder.
    pub fn user_data_folder(&self) -> &Path {
        &self.user_data_folder
    }

    pub fn emit_diag_attach(&self, attach_gen: u64) {
        self._diagnostics.emit_attach(attach_gen);
    }

    /// For the bridge: Settings and later attach generations (O1.3).
    pub fn diagnostics(&self) -> crate::diagnostics::DiagnosticsHandle {
        self._diagnostics.handle()
    }
}

/// Refuse a second Desktop before it attaches or starts a runner. The window that holds the lock may
/// show a runner its owner stopped, and only that owner starts it again. Without `desktop.lock` no
/// Desktop has opened the validated root yet, and L6 settles concurrent first launches.
pub fn ensure_desktop_unlocked(root: &Path) -> Result<(), LaunchError> {
    let path = root.join("desktop.lock");
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    open_protected_owner_lock(&path)
        .map(drop)
        .map_err(lock_error)
}

fn lock_error(err: apollo_client::ClientError) -> LaunchError {
    if err.code() == "profile_locked" {
        LaunchError::typed(
            "desktop_already_open",
            "Apollo is already open for this data folder.",
        )
    } else {
        LaunchError::from_client(&err)
    }
}

fn pin_directory(path: &Path) -> Result<HandleGuard, LaunchError> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map(HandleGuard)
    .map_err(|err| {
        LaunchError::typed(
            "profile_acl_unsafe",
            format!("cannot open {}: {err}", path.display()),
        )
    })?;
    reject_reparse_point(handle.0).map_err(|err| LaunchError::from_client(&err))?;
    if !is_directory(handle.0)? {
        return Err(LaunchError::typed(
            "profile_acl_unsafe",
            format!("not a directory: {}", path.display()),
        ));
    }
    Ok(handle)
}

fn is_directory(handle: HANDLE) -> Result<bool, LaunchError> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }
        .map_err(|err| LaunchError::typed("profile_acl_unsafe", format!("folder info: {err}")))?;
    Ok(info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0)
}
