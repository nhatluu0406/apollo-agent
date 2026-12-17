//! L2 — WebView2 Runtime presence via GetAvailableCoreWebView2BrowserVersionString.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use windows::core::{PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::error::LaunchError;

type GetVersionFn = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> i32;

/// Returns the runtime version string, or `webview2_missing` when the version is null.
pub fn ensure_webview2_runtime() -> Result<String, LaunchError> {
    let loader = locate_webview2_loader().ok_or_else(|| {
        LaunchError::typed(
            "webview2_missing",
            "WebView2Loader.dll not found beside the launcher or on PATH",
        )
    })?;
    let version = query_version(&loader)?;
    match version {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(LaunchError::typed(
            "webview2_missing",
            "WebView2 Runtime is not installed",
        )),
    }
}

fn locate_webview2_loader() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("WebView2Loader.dll"));
        }
    }
    if let Ok(extra) = std::env::var("APOLLO_WEBVIEW2_LOADER") {
        candidates.push(PathBuf::from(extra));
    }
    // Common SDK / WPT redistributable location on developer machines.
    candidates.push(PathBuf::from(
        r"C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\WebView2Loader.dll",
    ));
    candidates.push(PathBuf::from("WebView2Loader.dll"));
    candidates.into_iter().find(|p| p.is_file())
}

fn query_version(loader: &Path) -> Result<Option<String>, LaunchError> {
    let wide: Vec<u16> = OsStr::new(loader)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let module = LoadLibraryW(PCWSTR(wide.as_ptr())).map_err(|e| {
            LaunchError::typed(
                "webview2_missing",
                format!("failed to load WebView2Loader.dll: {e}"),
            )
        })?;
        let module = LibraryGuard(module);
        let proc = GetProcAddress(
            module.0,
            PCSTR(c"GetAvailableCoreWebView2BrowserVersionString".as_ptr() as *const u8),
        )
        .ok_or_else(|| {
            LaunchError::typed(
                "webview2_missing",
                "GetAvailableCoreWebView2BrowserVersionString export missing",
            )
        })?;
        let func: GetVersionFn = std::mem::transmute(proc);
        let mut version = PWSTR(ptr::null_mut());
        let hr = func(PCWSTR::null(), &mut version);
        if hr < 0 {
            // ERROR_FILE_NOT_FOUND → runtime missing (null version semantics).
            return Ok(None);
        }
        if version.is_null() {
            return Ok(None);
        }
        let text = pwstr_to_string(version);
        CoTaskMemFree(Some(version.0 as *const _));
        Ok(Some(text))
    }
}

unsafe fn pwstr_to_string(pwstr: PWSTR) -> String {
    if pwstr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *pwstr.0.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(pwstr.0, len))
}

struct LibraryGuard(HMODULE);

impl Drop for LibraryGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}
