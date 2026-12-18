//! WebView2 boundary: runtime presence, external overrides and the effective folder.
//!
//! The loader is the one statically linked by `webview2-com-sys`, the same copy Wry uses to create
//! the environment. Apollo therefore resolves no `WebView2Loader.dll` from the bundle, the working
//! directory or `PATH`, and the version probe and the window cannot disagree about the loader.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use apollo_client::profile::win::{
    final_path_by_handle, open_directory_reparse_aware, HandleGuard,
};
use serde_json::json;
use webview2_com::take_pwstr;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    GetAvailableCoreWebView2BrowserVersionString, ICoreWebView2Environment,
    ICoreWebView2Environment7,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::GetCurrentProcessExplicitAppUserModelID;
use windows_core::Interface;

use crate::error::LaunchError;

const POLICY_KEY: &str = r"Software\Policies\Microsoft\Edge\WebView2";

/// L2: the installed WebView2 Runtime version, or `webview2_missing`.
pub fn ensure_webview2_runtime() -> Result<String, LaunchError> {
    let mut version = windows_core::PWSTR::null();
    let found = unsafe {
        GetAvailableCoreWebView2BrowserVersionString(windows_core::PCWSTR::null(), &mut version)
    };
    let version = take_pwstr(version);
    match found {
        Ok(()) if !version.is_empty() => Ok(version),
        _ => Err(LaunchError::typed(
            "webview2_missing",
            "WebView2 Runtime is not installed",
        )),
    }
}

/// Settings WebView2 accepts from outside the application that Apollo never allows, as
/// `(environment variable, policy)`. Any configured value is refused, also an empty one.
///
/// They choose the browser executable, add browser switches or attach a debugger. The list is the
/// union of the [documented overrides] and the names compiled into the pinned loader and runtime.
///
/// [documented overrides]: https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl#createcorewebview2environmentwithoptions
const REFUSED: [(Option<&str>, Option<&str>); 9] = [
    (
        Some("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"),
        Some("AdditionalBrowserArguments"),
    ),
    (
        Some("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"),
        Some("BrowserExecutableFolder"),
    ),
    (Some("WEBVIEW2_RELEASE_CHANNELS"), Some("ReleaseChannels")),
    (
        Some("WEBVIEW2_CHANNEL_SEARCH_KIND"),
        Some("ChannelSearchKind"),
    ),
    (
        Some("WEBVIEW2_RELEASE_CHANNEL_PREFERENCE"),
        Some("ReleaseChannelPreference"),
    ),
    (None, Some("DowngradeVersion")),
    (Some("WEBVIEW2_USE_EDGE_VIEW"), None),
    (Some("WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER"), None),
    (Some("WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER"), None),
];

/// One configured setting. `value` is `None` when it exists but cannot be read as text.
struct Override {
    source: String,
    value: Option<OsString>,
}

/// Reject WebView2 settings from the environment or policy that Apollo does not control.
///
/// The user data folder may be configured when it names `expected`; everything in [`REFUSED`] may
/// not be configured at all. WebView2 looks policies up by application ID, executable name and
/// `*`, except that it ignores `*` for the folder. Every source is checked, not only the one that
/// wins, so the result does not depend on precedence.
pub fn reject_overrides(expected: &Path) -> Result<(), LaunchError> {
    let app_ids = application_ids();
    let folders = configured(
        Some("WEBVIEW2_USER_DATA_FOLDER"),
        Some("UserDataFolder"),
        &app_ids,
    );
    for found in folders {
        // An empty value is a conflict: WebView2 then falls back to a folder beside the executable.
        let same = found
            .value
            .is_some_and(|folder| same_folder(Path::new(&folder), expected));
        if !same {
            return Err(LaunchError::typed_with_details(
                "webview2_user_data_conflict",
                format!(
                    "{} sends WebView2 data outside this Apollo folder",
                    found.source
                ),
                json!({ "source": found.source, "expected": expected.display().to_string() }),
            ));
        }
    }
    let any_app = [app_ids, vec!["*".to_string()]].concat();
    for (variable, policy) in REFUSED {
        if let Some(found) = configured(variable, policy, &any_app).into_iter().next() {
            return Err(LaunchError::typed_with_details(
                "webview2_override_refused",
                format!(
                    "{} changes how WebView2 runs, which Apollo does not allow",
                    found.source
                ),
                json!({ "source": found.source }),
            ));
        }
    }
    Ok(())
}

/// The folder the running environment reports, which includes any override WebView2 applied.
pub fn effective_user_data_folder(
    environment: &ICoreWebView2Environment,
) -> Result<PathBuf, LaunchError> {
    let mut folder = windows_core::PWSTR::null();
    environment
        .cast::<ICoreWebView2Environment7>()
        .and_then(|env| unsafe { env.UserDataFolder(&mut folder) })
        .map_err(|err| {
            LaunchError::typed(
                "webview2_start_failed",
                format!("WebView2 did not report its data folder: {err}"),
            )
        })?;
    Ok(PathBuf::from(take_pwstr(folder)))
}

/// Whether both paths name one folder. Relative paths never match: WebView2 resolves them against
/// the executable.
pub fn same_folder(left: &Path, right: &Path) -> bool {
    if !left.is_absolute() || !right.is_absolute() {
        return false;
    }
    folder_identity(left) == folder_identity(right)
}

/// Resolved through the closest existing ancestor, since the folder may not exist yet.
fn folder_identity(path: &Path) -> String {
    let resolved = path
        .ancestors()
        .find_map(|ancestor| {
            let handle = HandleGuard(open_directory_reparse_aware(ancestor).ok()?);
            let base = final_path_by_handle(handle.0).ok()?;
            Some(base.join(path.strip_prefix(ancestor).ok()?))
        })
        .unwrap_or_else(|| path.to_path_buf());
    resolved
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Every value configured for one WebView2 setting: environment, then HKLM and HKCU policy.
fn configured(variable: Option<&str>, policy: Option<&str>, app_ids: &[String]) -> Vec<Override> {
    let mut found = Vec::new();
    if let Some((name, value)) = variable.and_then(|name| Some((name, std::env::var_os(name)?))) {
        found.push(Override {
            source: name.to_string(),
            value: Some(value),
        });
    }
    let Some(policy) = policy else {
        return found;
    };
    for (root, root_name) in [(HKEY_LOCAL_MACHINE, "HKLM"), (HKEY_CURRENT_USER, "HKCU")] {
        for app_id in app_ids {
            if let Some(value) = read_policy(root, policy, app_id) {
                found.push(Override {
                    source: format!(r"{root_name}\{POLICY_KEY}\{policy} [{app_id}]"),
                    value,
                });
            }
        }
    }
    found
}

fn application_ids() -> Vec<String> {
    let mut ids = Vec::new();
    unsafe {
        if let Ok(id) = GetCurrentProcessExplicitAppUserModelID() {
            if let Ok(text) = id.to_string() {
                ids.push(text);
            }
            CoTaskMemFree(Some(id.0 as *const _));
        }
    }
    if let Some(name) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_name().map(|name| name.to_string_lossy().into()))
    {
        ids.push(name);
    }
    ids
}

/// `None` when the value does not exist, `Some(None)` when it exists but is not readable text.
///
/// `RRF_RT_REG_SZ` also returns an expanded `REG_EXPAND_SZ`, which WebView2 accepts as well.
fn read_policy(root: HKEY, policy: &str, app_id: &str) -> Option<Option<OsString>> {
    let key = wide(&format!(r"{POLICY_KEY}\{policy}"));
    let name = wide(app_id);
    let read = |buffer: Option<*mut core::ffi::c_void>, bytes: &mut u32| unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            buffer,
            Some(bytes),
        )
    };
    let mut bytes = 0u32;
    match read(None, &mut bytes) {
        ERROR_SUCCESS => {}
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return None,
        _ => return Some(None),
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    if read(Some(buffer.as_mut_ptr().cast()), &mut bytes) != ERROR_SUCCESS {
        return Some(None);
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(Some(OsString::from_wide(&buffer[..end])))
}

/// The Windows build and update revision, such as `26100.4061`, for diagnostics.
pub fn windows_build() -> Option<String> {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let read = |name: &str, kind, buffer: *mut core::ffi::c_void, bytes: &mut u32| {
        let name = wide(name);
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                kind,
                None,
                Some(buffer),
                Some(bytes),
            )
        };
        status == ERROR_SUCCESS
    };
    let mut build = [0u16; 32];
    let mut bytes = std::mem::size_of_val(&build) as u32;
    if !read(
        "CurrentBuild",
        RRF_RT_REG_SZ,
        build.as_mut_ptr().cast(),
        &mut bytes,
    ) {
        return None;
    }
    let end = build.iter().position(|c| *c == 0).unwrap_or(build.len());
    let build = String::from_utf16_lossy(&build[..end]);
    let mut revision = 0u32;
    let mut bytes = std::mem::size_of_val(&revision) as u32;
    let revision_read = read(
        "UBR",
        RRF_RT_REG_DWORD,
        (&mut revision as *mut u32).cast(),
        &mut bytes,
    );
    Some(match revision_read {
        true => format!("{build}.{revision}"),
        false => build,
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_compare_by_location_before_they_exist() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = dir.path().join("data").join("webview");
        let long = std::fs::canonicalize(dir.path()).unwrap();
        assert!(same_folder(&long.join("DATA/webview/"), &folder));
        assert!(!same_folder(&long.join("data"), &folder));
        assert!(!same_folder(Path::new("webview"), &folder));
    }
}
