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

use apollo_desktop::webview2::{
    effective_user_data_folder, ensure_webview2_runtime, reject_overrides, same_folder,
};
use apollo_desktop::{launch, LaunchError, LaunchOptions};
use common::native::processes_under;
use common::{stage_portable_bundle, TestDir};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Controller, ICoreWebView2Environment,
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
        .expect("setup: environment request");
    }
    webview2_com::wait_with_pump(receiver)
        .expect("setup: environment callback")
        .expect("setup: environment")
}

fn effective(folder: &Path) -> PathBuf {
    effective_user_data_folder(&environment(folder)).unwrap()
}

/// Closes the controller however the check ends, so a failed assertion leaves no browser behind.
struct Controller(ICoreWebView2Controller);

impl Drop for Controller {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Close();
        }
    }
}

/// What the browser process for one user data folder was started with.
///
/// The command line is final once the controller exists, so reading it needs no wait. Only
/// switch names are kept, with no values or paths, so the report is safe to print in CI logs.
struct Browser {
    runtime: String,
    switches: Vec<String>,
    debug_port: bool,
    /// Whether Chromium had already written its port file. Reported only: its timing varies.
    port_file: bool,
}

impl std::fmt::Display for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "runtime {}, {DEBUG_PORT} on browser command line: {}, DevToolsActivePort present: {}, switches: {}",
            self.runtime,
            self.debug_port,
            self.port_file,
            self.switches.join(" ")
        )
    }
}

/// The full command line of a running process, as Windows recorded it at creation.
fn command_line(pid: u32) -> Result<String, String> {
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, UNICODE_STRING};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(format!(
                "open browser process: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut needed = 0u32;
        NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
        // u64 storage keeps the UNICODE_STRING header aligned.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(2)];
        let status = NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut needed,
        );
        CloseHandle(process);
        if status < 0 {
            return Err(format!("query browser command line: NTSTATUS {status:#x}"));
        }
        let header = &*(buffer.as_ptr() as *const UNICODE_STRING);
        let units = std::slice::from_raw_parts(header.Buffer, header.Length as usize / 2);
        Ok(String::from_utf16_lossy(units))
    }
}

/// Start the browser process for `folder` on a message-only window and record how it was launched.
// The bindings use a `windows` version whose `HWND` this package cannot name.
#[allow(clippy::missing_transmute_annotations)]
fn start_browser(folder: &Path) -> Browser {
    let environment = environment(folder);
    let mut runtime = windows_core::PWSTR::null();
    unsafe { environment.BrowserVersionString(&mut runtime) }.expect("setup: runtime version");
    let runtime = webview2_com::take_pwstr(runtime);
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
            .unwrap_or_else(|error| {
                panic!("setup on runtime {runtime}: controller request: {error}")
            });
    }
    let controller = webview2_com::wait_with_pump(receiver)
        .unwrap_or_else(|error| {
            panic!("readiness on runtime {runtime}: controller callback: {error}")
        })
        .map(Controller)
        .unwrap_or_else(|error| panic!("readiness on runtime {runtime}: controller: {error}"));
    let mut pid = 0;
    unsafe {
        controller
            .0
            .CoreWebView2()
            .and_then(|view| view.BrowserProcessId(&mut pid))
    }
    .unwrap_or_else(|error| panic!("readiness on runtime {runtime}: browser process: {error}"));
    let line =
        command_line(pid).unwrap_or_else(|error| panic!("readiness on runtime {runtime}: {error}"));
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut switches: Vec<String> = tokens
        .iter()
        .filter_map(|token| token.trim_matches('"').strip_prefix("--"))
        .map(|switch| format!("--{}", switch.split('=').next().unwrap_or_default()))
        .collect();
    switches.sort();
    switches.dedup();
    let browser = Browser {
        runtime,
        switches,
        debug_port: tokens.contains(&DEBUG_PORT),
        port_file: folder.join("EBWebView").join("DevToolsActivePort").exists(),
    };
    let label = folder.file_name().unwrap_or_default().to_string_lossy();
    eprintln!("webview2 browser [{label}]: {browser}");
    browser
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
    let browser = start_browser(&dir.path().join("no-arguments"));
    assert!(!browser.debug_port, "policy, no arguments: {browser}");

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
    let browser = start_browser(&dir.path().join("environment-arguments"));
    assert!(browser.debug_port, "policy, {ARGUMENTS}: {browser}");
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
            || {
                let browser = start_browser(&dir.path().join(name));
                assert!(
                    browser.debug_port,
                    "policy, {name} AdditionalBrowserArguments: {browser}"
                );
            },
        );
    }
    accepted();
}
