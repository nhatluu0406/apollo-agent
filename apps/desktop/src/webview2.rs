//! L2 — WebView2 Runtime presence via bundle-local `WebView2Loader.dll` only.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use apollo_client::profile::win::{
    open_file_read_validate, reject_reparse_point, verify_regular_file, HandleGuard,
};
use windows::core::{PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::error::LaunchError;

type GetVersionFn = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> i32;

/// Load only `<bundle_dir>/WebView2Loader.dll` (validated), never cwd/PATH/env overrides.
pub fn ensure_webview2_runtime(bundle_dir: &Path) -> Result<String, LaunchError> {
    let loader = bundle_webview2_loader(bundle_dir)?;
    let version = query_version(&loader)?;
    match version {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(LaunchError::typed(
            "webview2_missing",
            "WebView2 Runtime is not installed",
        )),
    }
}

fn bundle_webview2_loader(bundle_dir: &Path) -> Result<PathBuf, LaunchError> {
    let loader = bundle_dir.join("WebView2Loader.dll");
    if !loader.is_file() {
        return Err(LaunchError::typed(
            "webview2_missing",
            format!(
                "WebView2Loader.dll not found in bundle directory {}",
                bundle_dir.display()
            ),
        ));
    }
    let handle = open_file_read_validate(&loader).map_err(|e| {
        LaunchError::typed(
            "webview2_missing",
            format!("WebView2Loader.dll not usable: {}", e.message()),
        )
    })?;
    let _guard = HandleGuard(handle);
    verify_regular_file(handle).map_err(|_| {
        LaunchError::typed(
            "webview2_missing",
            "WebView2Loader.dll is not a regular file",
        )
    })?;
    reject_reparse_point(handle).map_err(|_| {
        LaunchError::typed("webview2_missing", "WebView2Loader.dll is a reparse point")
    })?;
    Ok(loader)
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
        use windows::Win32::Foundation::FreeLibrary;
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}
