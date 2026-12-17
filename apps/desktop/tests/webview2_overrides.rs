#![cfg(windows)]

//! Compares the override check with what the pinned WebView2 loader and runtime really do.
//!
//! Policy values live in a private registry hive that only this process sees.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use apollo_desktop::webview2::{
    effective_user_data_folder, reject_conflicting_override, same_folder,
};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Controller, ICoreWebView2Environment,
    ICoreWebView2EnvironmentOptions,
};
use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler,
};
use windows_core::{HSTRING, PCWSTR};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteKeyValueW, RegLoadAppKeyW, RegOverridePredefKey, RegSetKeyValueW, HKEY,
    HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_SZ,
};

const FOLDER: &str = "WEBVIEW2_USER_DATA_FOLDER";
const ARGUMENTS: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

struct PrivateCurrentUser(HKEY);

impl PrivateCurrentUser {
    fn new(dir: &Path) -> Self {
        let mut hive = std::ptr::null_mut();
        unsafe {
            let file = wide(dir.join("user.hive"));
            assert_eq!(
                RegLoadAppKeyW(file.as_ptr(), &mut hive, KEY_ALL_ACCESS, 0, 0),
                0
            );
            assert_eq!(RegOverridePredefKey(HKEY_CURRENT_USER, hive), 0);
        }
        Self(hive)
    }

    fn with_policy(&self, policy: &str, app_id: &str, value: &OsStr, check: impl FnOnce()) {
        let key = wide(format!(
            r"Software\Policies\Microsoft\Edge\WebView2\{policy}"
        ));
        let name = wide(app_id);
        let data = wide(value);
        unsafe {
            let set = RegSetKeyValueW(
                self.0,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                std::mem::size_of_val(data.as_slice()) as u32,
            );
            assert_eq!(set, 0);
            check();
            assert_eq!(RegDeleteKeyValueW(self.0, key.as_ptr(), name.as_ptr()), 0);
        }
    }
}

impl Drop for PrivateCurrentUser {
    fn drop(&mut self) {
        unsafe {
            RegOverridePredefKey(HKEY_CURRENT_USER, std::ptr::null_mut());
            RegCloseKey(self.0);
        }
    }
}

/// Create the environment as Wry does: no browser folder, an explicit user data folder.
fn environment(folder: &Path) -> ICoreWebView2Environment {
    let (sender, receiver) = mpsc::channel();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, environment| {
            let _ = sender.send(result.map(|()| environment.unwrap()));
            Ok(())
        },
    ));
    let options = ICoreWebView2EnvironmentOptions::from(CoreWebView2EnvironmentOptions::default());
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(folder),
            &options,
            &handler,
        )
        .unwrap();
    }
    webview2_com::wait_with_pump(receiver).unwrap().unwrap()
}

/// Start the browser process on a message-only window, which creates the folder on disk.
// The bindings use a `windows` version whose `HWND` this package cannot name.
#[allow(clippy::missing_transmute_annotations)]
fn start_browser(environment: &ICoreWebView2Environment) -> ICoreWebView2Controller {
    let (sender, receiver) = mpsc::channel();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |result, controller| {
            let _ = sender.send(result.map(|()| controller.unwrap()));
            Ok(())
        },
    ));
    const HWND_MESSAGE: isize = -3;
    unsafe {
        environment
            .CreateCoreWebView2Controller(std::mem::transmute(HWND_MESSAGE), &handler)
            .unwrap();
    }
    webview2_com::wait_with_pump(receiver).unwrap().unwrap()
}

fn effective(folder: &Path) -> PathBuf {
    effective_user_data_folder(&environment(folder)).unwrap()
}

fn rejected_source(folder: &Path) -> Option<String> {
    let error = reject_conflicting_override(folder).err()?;
    assert_eq!(error.code(), "webview2_user_data_conflict");
    Some(error.details()["source"].as_str().unwrap().to_string())
}

#[test]
fn the_check_agrees_with_webview2() {
    let dir = tempfile::TempDir::new().unwrap();
    std::env::remove_var(FOLDER);
    std::env::remove_var(ARGUMENTS);
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .unwrap();
    }
    let user = PrivateCurrentUser::new(dir.path());
    let exe = std::env::current_exe().unwrap();
    let exe = exe.file_name().unwrap().to_str().unwrap();
    let expected = dir.path().join("expected");
    let outside = dir.path().join("bên ngoài");

    assert_eq!(rejected_source(&expected), None);
    assert!(same_folder(&effective(&expected), &expected));

    std::env::set_var(FOLDER, &outside);
    assert!(same_folder(&effective(&expected), &outside));
    assert_eq!(rejected_source(&expected).as_deref(), Some(FOLDER));
    std::env::set_var(FOLDER, &expected);
    assert_eq!(rejected_source(&expected), None);
    std::env::set_var(FOLDER, "relative");
    assert_eq!(rejected_source(&expected).as_deref(), Some(FOLDER));
    std::env::remove_var(FOLDER);

    user.with_policy("UserDataFolder", exe, outside.as_os_str(), || {
        assert!(same_folder(&effective(&expected), &outside));
        assert!(rejected_source(&expected).unwrap().contains(exe));
    });
    // WebView2 ignores a wildcard folder policy, so it must not block Apollo.
    user.with_policy("UserDataFolder", "*", outside.as_os_str(), || {
        assert!(same_folder(&effective(&expected), &expected));
        assert_eq!(rejected_source(&expected), None);
    });

    let cache = dir.path().join("cache");
    let argument = format!("--disk-cache-dir=\"{}\"", cache.display());
    for app_id in [exe, "*"] {
        user.with_policy(
            "AdditionalBrowserArguments",
            app_id,
            argument.as_ref(),
            || {
                let source = rejected_source(&expected).unwrap();
                assert!(source.contains("Arguments") && source.contains(app_id));
            },
        );
    }
    std::env::set_var(ARGUMENTS, &argument);
    assert_eq!(rejected_source(&expected).as_deref(), Some(ARGUMENTS));
    // The rejected argument is not theoretical: the browser writes there, past the data folder.
    let environment = environment(&expected);
    let controller = start_browser(&environment);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !cache.exists() {
        assert!(Instant::now() < deadline, "argument had no effect");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(expected.join("EBWebView").is_dir());
    unsafe { controller.Close().unwrap() };
}
