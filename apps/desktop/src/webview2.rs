//! WebView2 boundary: runtime presence, user data folder overrides and the effective folder.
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
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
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

/// One configured value that WebView2 applies over what Apollo passes.
struct Override {
    source: String,
    value: String,
}

/// Reject overrides that would put WebView2 data outside `expected`.
///
/// WebView2 checks the environment first and then policy, HKLM before HKCU, by application ID and
/// executable name ([overrides]). A `*` policy applies to browser arguments but not to the folder.
/// Every configured source is checked, so a masked conflict is reported as well.
///
/// [overrides]: https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl#createcorewebview2environmentwithoptions
pub fn reject_conflicting_override(expected: &Path) -> Result<(), LaunchError> {
    let app_ids = application_ids();
    let folders = configured("WEBVIEW2_USER_DATA_FOLDER", "UserDataFolder", &app_ids);
    let any_app = [app_ids, vec!["*".to_string()]].concat();
    let arguments = configured(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "AdditionalBrowserArguments",
        &any_app,
    );
    let conflict = folders
        .into_iter()
        .find(|item| !same_folder(Path::new(&item.value), expected))
        .or_else(|| {
            arguments
                .into_iter()
                .find(|item| names_a_file_location(&item.value))
        });
    match conflict {
        None => Ok(()),
        Some(found) => Err(LaunchError::typed_with_details(
            "webview2_user_data_conflict",
            format!(
                "{} sends WebView2 data outside this Apollo folder",
                found.source
            ),
            json!({ "source": found.source, "expected": expected.display().to_string() }),
        )),
    }
}

/// Browser switches such as `--disk-cache-dir` and `--log-file` write outside the user data folder.
fn names_a_file_location(arguments: &str) -> bool {
    arguments.split_whitespace().any(|argument| {
        // Chromium accepts `--`, `-` and `/` before a switch on Windows.
        let switch = argument.trim_start_matches(['"', '-', '/']);
        let Some((name, value)) = switch.split_once('=') else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        let value = value.trim_start_matches('"');
        ["-dir", "-file", "-path", "log-net-log"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
            || value.contains('\\')
            || value.chars().nth(1) == Some(':')
    })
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

/// Every non-empty value configured for one WebView2 setting, in WebView2's lookup order.
fn configured(variable: &str, policy: &str, app_ids: &[String]) -> Vec<Override> {
    let mut found = Vec::new();
    if let Some(value) = std::env::var_os(variable) {
        push_value(&mut found, variable.to_string(), value);
    }
    for (root, root_name) in [(HKEY_LOCAL_MACHINE, "HKLM"), (HKEY_CURRENT_USER, "HKCU")] {
        for app_id in app_ids {
            if let Some(value) = read_policy(root, policy, app_id) {
                let source = format!(r"{root_name}\{POLICY_KEY}\{policy} [{app_id}]");
                push_value(&mut found, source, value);
            }
        }
    }
    found
}

fn push_value(found: &mut Vec<Override>, source: String, value: OsString) {
    let value = value.to_string_lossy().trim().to_string();
    if !value.is_empty() {
        found.push(Override { source, value });
    }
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

fn read_policy(root: HKEY, policy: &str, app_id: &str) -> Option<OsString> {
    let key = wide(&format!(r"{POLICY_KEY}\{policy}"));
    let name = wide(app_id);
    unsafe {
        let mut bytes = 0u32;
        let size = RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        );
        if size != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
        let read = RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        );
        if read != ERROR_SUCCESS {
            return None;
        }
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(OsString::from_wide(&buffer[..end]))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_arguments_that_name_a_location_conflict() {
        for arguments in [
            r#"--disk-cache-dir="C:\other place\cache""#,
            "--enable-logging --log-file=relative.log",
            "-log-net-log=net.json",
            r"/trace-startup-file=C:\trace",
            "--some-new-switch=D:/elsewhere",
            r"--some-new-switch=\\server\share",
        ] {
            assert!(names_a_file_location(arguments), "{arguments}");
        }
        for arguments in [
            "--remote-debugging-port=9222 --disable-gpu",
            "--proxy-server=http://127.0.0.1:8080",
            "--lang=vi",
        ] {
            assert!(!names_a_file_location(arguments), "{arguments}");
        }
    }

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
