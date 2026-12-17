#![cfg(windows)]

//! Compares the override policy with what the pinned WebView2 loader and runtime really do.
//!
//! Policy values live in private registry hives that only this process sees, one standing in for
//! HKCU and one for HKLM. The host registry is read once and never written.

mod common;

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use apollo_desktop::webview2::{
    effective_user_data_folder, ensure_webview2_runtime, reject_overrides, same_folder,
};
use apollo_desktop::{launch, LaunchError, LaunchOptions};
use common::native::processes_under;
use common::{stage_portable_bundle, TestDir};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Environment,
    ICoreWebView2EnvironmentOptions,
};
use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler,
};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_core::{HSTRING, PCWSTR};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteKeyValueW, RegGetValueW, RegLoadAppKeyW, RegOverridePredefKey,
    RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, REG_DWORD,
    REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, RRF_RT_REG_SZ,
};

const FOLDER: &str = "WEBVIEW2_USER_DATA_FOLDER";
const ARGUMENTS: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";
const DEBUG_PORT: &str = "--remote-debugging-port=0";
const APP_ID: &str = "Apollo.OverrideTest";
const POLICIES: &str = r"Software\Policies\Microsoft\Edge\WebView2";
const CONFLICT: &str = "webview2_user_data_conflict";
const REFUSED: &str = "webview2_override_refused";
const REFUSED_POLICIES: [&str; 6] = [
    "AdditionalBrowserArguments",
    "BrowserExecutableFolder",
    "ReleaseChannels",
    "ChannelSearchKind",
    "ReleaseChannelPreference",
    "DowngradeVersion",
];
/// Where the Evergreen Runtime registers itself per machine.
const RUNTIME_KEY: &str =
    r"Software\WOW6432Node\Microsoft\EdgeUpdate\ClientState\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn text(value: impl AsRef<OsStr>) -> Vec<u8> {
    wide(value).into_iter().flat_map(u16::to_le_bytes).collect()
}

/// A private hive that replaces one predefined key for this process until it is dropped.
struct PrivateRoot {
    root: HKEY,
    hive: HKEY,
}

impl PrivateRoot {
    fn new(root: HKEY, file: &Path, runtime: Option<&OsStr>) -> Self {
        let mut hive = std::ptr::null_mut();
        let file = wide(file);
        unsafe {
            assert_eq!(
                RegLoadAppKeyW(file.as_ptr(), &mut hive, KEY_ALL_ACCESS, 0, 0),
                0
            );
        }
        let private = Self { root, hive };
        if let Some(runtime) = runtime {
            // Keep the installed runtime discoverable. WebView2 asks for the 32-bit view, which a
            // private hive does not redirect.
            let key = RUNTIME_KEY.replace(r"WOW6432Node\", "");
            private.set(&key, "EBWebView", REG_SZ, &text(runtime));
        }
        unsafe { assert_eq!(RegOverridePredefKey(root, hive), 0) };
        private
    }

    fn set(&self, key: &str, name: &str, kind: u32, data: &[u8]) {
        let set = unsafe {
            RegSetKeyValueW(
                self.hive,
                wide(key).as_ptr(),
                wide(name).as_ptr(),
                kind,
                data.as_ptr().cast(),
                data.len() as u32,
            )
        };
        assert_eq!(set, 0);
    }

    fn with_policy(&self, policy: &str, app: &str, (kind, data): (u32, &[u8]), check: impl Fn()) {
        let key = format!(r"{POLICIES}\{policy}");
        self.set(&key, app, kind, data);
        check();
        let deleted =
            unsafe { RegDeleteKeyValueW(self.hive, wide(key).as_ptr(), wide(app).as_ptr()) };
        assert_eq!(deleted, 0);
    }
}

impl Drop for PrivateRoot {
    fn drop(&mut self) {
        unsafe {
            RegOverridePredefKey(self.root, std::ptr::null_mut());
            RegCloseKey(self.hive);
        }
    }
}

fn installed_runtime() -> OsString {
    let mut buffer = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(RUNTIME_KEY).as_ptr(),
            wide("EBWebView").as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    assert_eq!(read, 0, "per-machine WebView2 Runtime");
    OsString::from_wide(&buffer[..bytes as usize / 2 - 1])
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

fn effective(folder: &Path) -> PathBuf {
    effective_user_data_folder(&environment(folder)).unwrap()
}

/// Start the browser process on a message-only window and report whether it opened a debug port.
// The bindings use a `windows` version whose `HWND` this package cannot name.
#[allow(clippy::missing_transmute_annotations)]
fn opens_debug_port(folder: &Path) -> bool {
    let environment = environment(folder);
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
    let controller = webview2_com::wait_with_pump(receiver).unwrap().unwrap();
    let port = folder.join("EBWebView").join("DevToolsActivePort");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !port.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { controller.Close().unwrap() };
    port.exists()
}

#[test]
fn the_policy_agrees_with_webview2() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("WEBVIEW2_") {
            std::env::remove_var(name);
        }
    }
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .unwrap();
        let id = wide(APP_ID);
        SetCurrentProcessExplicitAppUserModelID(windows::core::PCWSTR(id.as_ptr())).unwrap();
    }
    let runtime = installed_runtime();
    let user = PrivateRoot::new(HKEY_CURRENT_USER, &dir.path().join("user.hive"), None);
    let machine = PrivateRoot::new(
        HKEY_LOCAL_MACHINE,
        &dir.path().join("machine.hive"),
        Some(&runtime),
    );
    let exe = std::env::current_exe().unwrap();
    let exe = exe.file_name().unwrap().to_str().unwrap();
    let expected = bundle.join("data").join("webview");
    let outside = dir.path().join("bên ngoài");

    let tokio = tokio::runtime::Runtime::new().unwrap();
    // The real L1–L5 sequence: the typed failure arrives before the runner, the root or any folder.
    let refused = |code: &str, source: &str| {
        let launched = tokio.block_on(launch(LaunchOptions {
            launcher_exe: Some(bundle.join("apollo-desktop.exe")),
            ..LaunchOptions::default()
        }));
        let error: LaunchError = launched.err().expect("launch must be refused");
        assert_eq!(error.code(), code, "{error}");
        let reported = error.details()["source"].as_str().unwrap();
        assert!(reported.contains(source), "{reported} names {source}");
        assert!(!bundle.join("data").exists() && !outside.exists());
        assert!(processes_under(dir.path()).is_empty());
    };
    let accepted = || reject_overrides(&expected).unwrap();

    accepted();
    assert!(same_folder(&effective(&expected), &expected));
    assert!(!opens_debug_port(&dir.path().join("no-arguments")));

    // Folder, environment. An empty value also moves the data, beside the executable.
    for value in [outside.as_os_str(), "".as_ref(), "relative".as_ref()] {
        std::env::set_var(FOLDER, value);
        assert!(!same_folder(&effective(&expected), &expected));
        refused(CONFLICT, FOLDER);
    }
    std::env::set_var(FOLDER, &expected);
    assert!(same_folder(&effective(&expected), &expected));
    accepted();
    std::env::remove_var(FOLDER);

    std::env::set_var(ARGUMENTS, DEBUG_PORT);
    assert!(opens_debug_port(&dir.path().join("environment-arguments")));
    refused(REFUSED, ARGUMENTS);
    std::env::remove_var(ARGUMENTS);

    std::env::set_var("APOLLO_TEST_PARENT", bundle.join("data"));
    for (root, name) in [(&machine, "HKLM"), (&user, "HKCU")] {
        // Folder policy: WebView2 honours the application ID and the executable name, not `*`.
        for app in [exe, APP_ID] {
            let folder_policy = |value: (u32, &[u8]), check: &dyn Fn()| {
                root.with_policy("UserDataFolder", app, value, check)
            };
            for value in [
                (REG_SZ, text(&outside)),
                (REG_EXPAND_SZ, text(r"%APOLLO_TEST_PARENT%\elsewhere")),
                (REG_SZ, text("")),
            ] {
                folder_policy((value.0, value.1.as_slice()), &|| {
                    assert!(!same_folder(&effective(&expected), &expected));
                    refused(CONFLICT, &format!("UserDataFolder [{app}]"));
                });
            }
            for value in [
                (REG_SZ, text(&expected)),
                (REG_EXPAND_SZ, text(r"%APOLLO_TEST_PARENT%\webview")),
            ] {
                folder_policy((value.0, value.1.as_slice()), &|| {
                    assert!(same_folder(&effective(&expected), &expected));
                    accepted();
                });
            }
            // WebView2 ignores other types today. Apollo still refuses what it cannot compare.
            folder_policy((REG_MULTI_SZ, &text(&outside)), &|| {
                assert!(same_folder(&effective(&expected), &expected));
                refused(CONFLICT, name);
            });
        }
        root.with_policy("UserDataFolder", "*", (REG_SZ, &text(&outside)), || {
            assert!(same_folder(&effective(&expected), &expected));
            accepted();
        });

        for app in [exe, APP_ID, "*"] {
            let missing = (REG_SZ, text(dir.path().join("no-browser")));
            root.with_policy(
                "BrowserExecutableFolder",
                app,
                (missing.0, &missing.1),
                || {
                    assert!(ensure_webview2_runtime().is_err(), "selects the browser");
                },
            );
            for policy in REFUSED_POLICIES {
                for (kind, data) in [
                    (REG_SZ, text("1")),
                    (REG_SZ, text("")),
                    (REG_EXPAND_SZ, text("%TEMP%")),
                    (REG_DWORD, 1u32.to_le_bytes().to_vec()),
                ] {
                    root.with_policy(policy, app, (kind, &data), || {
                        refused(REFUSED, &format!("{policy} [{app}]"));
                    });
                }
            }
        }
        root.with_policy(
            "AdditionalBrowserArguments",
            "*",
            (REG_SZ, &text(DEBUG_PORT)),
            || assert!(opens_debug_port(&dir.path().join(name))),
        );
    }
    accepted();
}
