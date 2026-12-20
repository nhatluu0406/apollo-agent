#![cfg(windows)]

//! Compares the override policy with what the pinned WebView2 loader and runtime really do.
//!
//! Policy values live in private registry hives that only this process sees, one standing in for
//! HKCU and one for HKLM. The host registry is read once and never written.

mod common;

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use apollo_desktop::webview2::{
    effective_user_data_folder, ensure_webview2_runtime, reject_overrides, same_folder,
};
use apollo_desktop::{launch, LaunchError, LaunchOptions};
use common::browser::{command_line, command_line_text, elevation, windows_arguments};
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

    fn with_policy(
        &self,
        policy: &str,
        app: &str,
        (kind, data): (u32, &[u8]),
        mut check: impl FnMut(),
    ) {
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

/// The only switch names this test may print. Values never appear, and every other argument
/// (paths, pipe names, versions) stays out of the logs.
const KNOWN_SWITCHES: [&str; 5] = [
    "--remote-debugging-port",
    // Used by the documented mutation check of the positive control.
    "--disable-gpu",
    "--embedded-browser-webview",
    "--user-data-dir",
    "--noerrdialogs",
];

/// How the debug port appears among the browser's parsed arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DebugPort {
    /// An argument equal to `--remote-debugging-port=0`.
    Exact,
    /// The switch with another value. The value is not kept.
    OtherValue,
    Absent,
}

/// The log-safe view of one browser command line: typed status and known switch names only.
#[derive(Debug, PartialEq, Eq)]
struct Launch {
    debug_port: DebugPort,
    switches: Vec<&'static str>,
}

impl Launch {
    fn parse(line: &str) -> Result<Self, String> {
        let arguments = windows_arguments(line)?;
        // The first argument is the executable, never a switch.
        let arguments = arguments.get(1..).unwrap_or_default();
        let name = |argument: &str| {
            argument
                .split_once('=')
                .map_or(argument, |(name, _)| name)
                .to_owned()
        };
        let debug_port = if arguments.iter().any(|argument| argument == DEBUG_PORT) {
            DebugPort::Exact
        } else if arguments
            .iter()
            .any(|argument| name(argument) == "--remote-debugging-port")
        {
            DebugPort::OtherValue
        } else {
            DebugPort::Absent
        };
        let switches = KNOWN_SWITCHES
            .into_iter()
            .filter(|known| arguments.iter().any(|argument| name(argument) == *known))
            .collect();
        Ok(Self {
            debug_port,
            switches,
        })
    }
}

/// What the browser process for one user data folder was started with.
///
/// The command line is final once the controller exists, so reading it needs no wait.
struct Browser {
    runtime: String,
    launch: Launch,
    /// Whether Chromium had already written its port file. Reported only: its timing varies.
    port_file: bool,
}

impl std::fmt::Display for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "runtime {}, debug port argument: {:?}, DevToolsActivePort present: {}, known switches: [{}]",
            self.runtime,
            self.launch.debug_port,
            self.port_file,
            self.launch.switches.join(" ")
        )
    }
}

/// What this host's browser reported for one controlled launch. Apollo policy is checked before
/// these observations are asserted at the end.
struct RuntimeObservation {
    label: String,
    browser: Browser,
    expected: DebugPort,
}

fn observe_browser(folder: &Path, label: &str, expected: DebugPort) -> RuntimeObservation {
    RuntimeObservation {
        label: label.to_string(),
        browser: start_browser(folder),
        expected,
    }
}

fn assert_runtime_observations(observations: &[RuntimeObservation]) {
    let mismatches: Vec<_> = observations
        .iter()
        .filter(|observation| observation.browser.launch.debug_port != observation.expected)
        .collect();
    if mismatches.is_empty() {
        return;
    }
    // WebView2 documents that elevated apps ignore flags from the environment.
    let host = elevation().map_or_else(|error| error, |elevation| elevation.to_string());
    let mut message =
        format!("runtime browser observations did not match this WebView2 host ({host}):\n");
    for observation in mismatches {
        message.push_str(&format!(
            "  {} expected {:?}, got {:?} ({})\n",
            observation.label,
            observation.expected,
            observation.browser.launch.debug_port,
            observation.browser
        ));
    }
    message.push_str(
        "Apollo override refusal and folder checks already ran. \
         Parser positive controls are in parses_a_quoted_debug_port_argument and \
         ignores_a_lookalike_inside_a_quoted_value.",
    );
    panic!("{message}");
}

/// Start the browser process for `folder` on a message-only window and record how it was launched.
// The bindings use a `windows` version whose `HWND` this package cannot name.
#[allow(clippy::missing_transmute_annotations)]
fn start_browser(folder: &Path) -> Browser {
    let environment = environment(folder);
    let mut runtime = windows_core::PWSTR::null();
    unsafe { environment.BrowserVersionString(&mut runtime) }.expect("setup: runtime version");
    // Version characters only, so the label is safe to print.
    let runtime: String = webview2_com::take_pwstr(runtime)
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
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
    let launch = Launch::parse(&line)
        .unwrap_or_else(|error| panic!("readiness on runtime {runtime}: {error}"));
    let browser = Browser {
        runtime,
        launch,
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
    let env_additional_arguments_verified = Cell::new(false);
    let mut runtime_observations = Vec::new();

    accepted();
    assert!(same_folder(&effective(&expected), &expected));
    runtime_observations.push(observe_browser(
        &dir.path().join("no-arguments"),
        "policy, no arguments",
        DebugPort::Absent,
    ));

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
    refused(REFUSED, ARGUMENTS);
    env_additional_arguments_verified.set(true);
    runtime_observations.push(observe_browser(
        &dir.path().join("environment-arguments"),
        &format!("policy, {ARGUMENTS}"),
        DebugPort::Exact,
    ));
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
                runtime_observations.push(observe_browser(
                    &dir.path().join(name),
                    &format!("policy, {name} AdditionalBrowserArguments"),
                    DebugPort::Exact,
                ));
            },
        );
    }
    accepted();
    assert!(
        env_additional_arguments_verified.get(),
        "mandatory Apollo refusal check for WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS did not run",
    );
    assert_runtime_observations(&runtime_observations);
}

const SECRET: &str = r"C:\Users\Private Name\data";

#[test]
fn parses_a_quoted_debug_port_argument() {
    let line = format!(
        r#""C:\Program Files\WebView2\msedgewebview2.exe" --embedded-browser-webview=1 "{DEBUG_PORT}" --noerrdialogs"#
    );
    let launch = Launch::parse(&line).unwrap();
    assert_eq!(launch.debug_port, DebugPort::Exact);
    assert_eq!(
        launch.switches,
        [
            "--remote-debugging-port",
            "--embedded-browser-webview",
            "--noerrdialogs"
        ]
    );
    let other = Launch::parse(r#"browser.exe "--remote-debugging-port=9222""#).unwrap();
    assert_eq!(other.debug_port, DebugPort::OtherValue);
}

#[test]
fn ignores_a_lookalike_inside_a_quoted_value() {
    // Whitespace splitting would have found the debug port here and printed path fragments.
    let line = format!(
        r#""C:\WebView2\msedgewebview2.exe" --user-data-dir="{SECRET} {DEBUG_PORT} --secret-switch" --noerrdialogs"#
    );
    let launch = Launch::parse(&line).unwrap();
    assert_eq!(launch.debug_port, DebugPort::Absent);
    assert_eq!(launch.switches, ["--user-data-dir", "--noerrdialogs"]);
    let logged = Browser {
        runtime: "159.0.4402.72".into(),
        launch,
        port_file: false,
    }
    .to_string();
    for leak in [
        "remote-debugging-port",
        "Private Name",
        r"C:\",
        "--secret-switch",
    ] {
        assert!(!logged.contains(leak), "{leak} must not be logged");
    }
}

/// A command line query result as Windows lays it out: the header, then the string.
fn query_result(text: &str) -> (Vec<u64>, usize) {
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    let header = std::mem::size_of::<UNICODE_STRING>();
    let units: Vec<u16> = text.encode_utf16().collect();
    let returned = header + units.len() * 2;
    let mut buffer = vec![0u64; returned.div_ceil(8)];
    let bytes = buffer.as_mut_ptr().cast::<u8>();
    unsafe {
        let string = bytes.add(header).cast::<u16>();
        string.copy_from_nonoverlapping(units.as_ptr(), units.len());
        bytes.cast::<UNICODE_STRING>().write(UNICODE_STRING {
            Length: (units.len() * 2) as u16,
            MaximumLength: (units.len() * 2) as u16,
            Buffer: string,
        });
    }
    (buffer, returned)
}

fn edit_header(
    buffer: &mut [u64],
    edit: impl FnOnce(&mut windows_sys::Win32::Foundation::UNICODE_STRING),
) {
    unsafe { edit(&mut *buffer.as_mut_ptr().cast()) };
}

#[test]
fn command_line_text_validates_the_returned_buffer() {
    let (buffer, returned) = query_result(SECRET);
    assert_eq!(command_line_text(&buffer, returned).unwrap(), SECRET);

    let (mut empty, returned) = query_result("");
    edit_header(&mut empty, |header| header.Buffer = std::ptr::null_mut());
    assert_eq!(command_line_text(&empty, returned).unwrap(), "");

    type Edit = fn(&mut windows_sys::Win32::Foundation::UNICODE_STRING);
    let malformed: [(&str, Edit, isize); 7] = [
        (
            "past the returned bytes",
            |h| {
                h.Length += 2;
                h.MaximumLength += 2;
            },
            0,
        ),
        ("odd length", |h| h.Length -= 1, 0),
        ("maximum below length", |h| h.MaximumLength -= 2, 0),
        (
            "unaligned",
            |h| h.Buffer = h.Buffer.cast::<u8>().wrapping_add(1).cast(),
            0,
        ),
        (
            "inside the header",
            |h| h.Buffer = h.Buffer.wrapping_sub(2),
            0,
        ),
        ("null", |h| h.Buffer = std::ptr::null_mut(), 0),
        ("short result", |_| {}, -1),
    ];
    for (case, edit, shrink) in malformed {
        let (mut buffer, returned) = query_result(SECRET);
        edit_header(&mut buffer, edit);
        let returned = returned.wrapping_add_signed(shrink * 2);
        let error = command_line_text(&buffer, returned).expect_err(case);
        assert!(!error.contains("Private"), "{case}: {error}");
    }
    let (buffer, _) = query_result(SECRET);
    for returned in [0, 8, buffer.len() * 8 + 1] {
        assert!(
            command_line_text(&buffer, returned).is_err(),
            "{returned} bytes"
        );
    }
}
