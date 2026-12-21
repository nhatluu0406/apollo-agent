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
use common::browser::{command_line, command_line_text, elevation, windows_arguments, Elevation};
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

/// Create the environment as Wry does: no browser folder, an explicit user data folder, and
/// optional explicit `AdditionalBrowserArguments` on `CoreWebView2EnvironmentOptions`.
fn environment_with_options(
    folder: &Path,
    additional_args: Option<&str>,
) -> ICoreWebView2Environment {
    let (sender, receiver) = mpsc::channel();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, environment| {
            let _ = sender.send(result.map(|()| environment.unwrap()));
            Ok(())
        },
    ));
    let raw_options = CoreWebView2EnvironmentOptions::default();
    if let Some(args) = additional_args {
        // SAFETY: `raw_options` is owned on this thread and has not been handed to WebView2 yet.
        unsafe { raw_options.set_additional_browser_arguments(args.to_string()) };
    }
    let options = ICoreWebView2EnvironmentOptions::from(raw_options);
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

/// Create the environment as Wry does: no browser folder, an explicit user data folder.
fn environment(folder: &Path) -> ICoreWebView2Environment {
    environment_with_options(folder, None)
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

/// Which channel supplied (or withheld) `DEBUG_PORT` for one raw Runtime observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ObservationChannel {
    /// Clean launch with no arguments; baseline negative control.
    NoArguments,
    /// Explicit `CoreWebView2EnvironmentOptions.AdditionalBrowserArguments`; independent
    /// positive observation control honored on both standard and elevated hosts.
    ExplicitOptions,
    /// `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` environment variable.
    Environment,
    /// In-process private hive overriding `HKEY_LOCAL_MACHINE` via `RegOverridePredefKey`.
    /// Does not write to the host machine HKLM hive and does not establish the same condition
    /// as real machine policy under elevation.
    PrivateHiveHklm,
    /// In-process private hive overriding `HKEY_CURRENT_USER` via `RegOverridePredefKey`.
    PrivateHiveHkcu,
}

const ALL_CHANNELS: [ObservationChannel; 5] = [
    ObservationChannel::NoArguments,
    ObservationChannel::ExplicitOptions,
    ObservationChannel::Environment,
    ObservationChannel::PrivateHiveHklm,
    ObservationChannel::PrivateHiveHkcu,
];

/// Expected `DebugPort` outcome for one channel on a known host elevation context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectedDebugPort {
    Exact,
    Absent,
    /// Private-hive `HKLM` under elevation: `RegOverridePredefKey` on a temp app hive does not
    /// establish real machine HKLM policy (hosted Runtime 158.0.4370.61 elevated observed
    /// `Absent`; real machine HKLM policy is exercised on a disposable host in R1.1a).
    /// `OtherValue` is still rejected.
    ExactOrAbsentPrivateHiveHklm,
}

impl ExpectedDebugPort {
    fn matches(self, actual: DebugPort) -> bool {
        match self {
            Self::Exact => actual == DebugPort::Exact,
            Self::Absent => actual == DebugPort::Absent,
            Self::ExactOrAbsentPrivateHiveHklm => {
                matches!(actual, DebugPort::Exact | DebugPort::Absent)
            }
        }
    }
}

fn expected_for_host(channel: ObservationChannel, elevated: bool) -> ExpectedDebugPort {
    match channel {
        ObservationChannel::NoArguments => ExpectedDebugPort::Absent,
        ObservationChannel::ExplicitOptions => ExpectedDebugPort::Exact,
        ObservationChannel::Environment | ObservationChannel::PrivateHiveHkcu => {
            if elevated {
                ExpectedDebugPort::Absent
            } else {
                ExpectedDebugPort::Exact
            }
        }
        ObservationChannel::PrivateHiveHklm => {
            if elevated {
                ExpectedDebugPort::ExactOrAbsentPrivateHiveHklm
            } else {
                ExpectedDebugPort::Exact
            }
        }
    }
}

/// What this host's browser reported for one controlled launch. Apollo policy is checked before
/// these observations are evaluated at the end.
struct RuntimeObservation {
    channel: ObservationChannel,
    label: String,
    browser: Browser,
}

fn observe_browser_with_options(
    folder: &Path,
    channel: ObservationChannel,
    label: &str,
    additional_args: Option<&str>,
) -> RuntimeObservation {
    RuntimeObservation {
        channel,
        label: label.to_string(),
        browser: start_browser_with_options(folder, additional_args),
    }
}

fn observe_browser(folder: &Path, channel: ObservationChannel, label: &str) -> RuntimeObservation {
    observe_browser_with_options(folder, channel, label, None)
}

fn evaluate_runtime_observations(
    host: Result<Elevation, String>,
    observations: &[RuntimeObservation],
) -> Result<(), String> {
    let host = host.map_err(|error| {
        format!(
            "host elevation evidence unavailable: {error}\n\
             Apollo override refusal and folder checks already ran."
        )
    })?;

    let mut problems = Vec::new();
    for channel in ALL_CHANNELS {
        let count = observations.iter().filter(|o| o.channel == channel).count();
        if count != 1 {
            problems.push(format!(
                "  missing or duplicate observation for {channel:?}: saw {count}, expected 1"
            ));
        }
    }

    for observation in observations {
        let expected = expected_for_host(observation.channel, host.elevated);
        if !expected.matches(observation.browser.launch.debug_port) {
            problems.push(format!(
                "  {} ({:?}) expected {:?}, got {:?} ({})",
                observation.label,
                observation.channel,
                expected,
                observation.browser.launch.debug_port,
                observation.browser
            ));
        }
    }

    if problems.is_empty() {
        return Ok(());
    }

    let mut message =
        format!("runtime browser observations did not match this WebView2 host ({host}):\n");
    for problem in problems {
        message.push_str(&problem);
        message.push('\n');
    }
    message.push_str(
        "Apollo override refusal and folder checks already ran. \
         Independent live observation control is CoreWebView2EnvironmentOptions (ExplicitOptions). \
         Parser positive controls are in parses_a_quoted_debug_port_argument and \
         ignores_a_lookalike_inside_a_quoted_value.",
    );
    Err(message)
}

fn assert_runtime_observations(
    host: Result<Elevation, String>,
    observations: &[RuntimeObservation],
) {
    if let Err(message) = evaluate_runtime_observations(host, observations) {
        panic!("{message}");
    }
}

/// Start the browser process for `folder` on a message-only window and record how it was launched.
// The bindings use a `windows` version whose `HWND` this package cannot name.
#[allow(clippy::missing_transmute_annotations)]
fn start_browser_with_options(folder: &Path, additional_args: Option<&str>) -> Browser {
    let environment = environment_with_options(folder, additional_args);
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
            launcher_exe: Some(bundle.join("apollo.exe")),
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
        ObservationChannel::NoArguments,
        "baseline, no arguments",
    ));
    runtime_observations.push(observe_browser_with_options(
        &dir.path().join("explicit-options"),
        ObservationChannel::ExplicitOptions,
        "control, CoreWebView2EnvironmentOptions",
        Some(DEBUG_PORT),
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
        ObservationChannel::Environment,
        &format!("policy, {ARGUMENTS}"),
    ));
    std::env::remove_var(ARGUMENTS);

    std::env::set_var("APOLLO_TEST_PARENT", bundle.join("data"));
    for (root, name, channel) in [
        (&machine, "HKLM", ObservationChannel::PrivateHiveHklm),
        (&user, "HKCU", ObservationChannel::PrivateHiveHkcu),
    ] {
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
                    channel,
                    &format!("policy, {name} AdditionalBrowserArguments (private hive)"),
                ));
            },
        );
    }
    accepted();
    assert!(
        env_additional_arguments_verified.get(),
        "mandatory Apollo refusal check for WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS did not run",
    );
    assert_runtime_observations(elevation(), &runtime_observations);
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

fn synthetic_observation(channel: ObservationChannel, debug_port: DebugPort) -> RuntimeObservation {
    RuntimeObservation {
        channel,
        label: format!("synthetic {channel:?}"),
        browser: Browser {
            runtime: "158.0.4370.61".into(),
            launch: Launch {
                debug_port,
                switches: match debug_port {
                    DebugPort::Exact | DebugPort::OtherValue => vec![
                        "--remote-debugging-port",
                        "--embedded-browser-webview",
                        "--user-data-dir",
                    ],
                    DebugPort::Absent => vec!["--embedded-browser-webview", "--user-data-dir"],
                },
            },
            port_file: debug_port == DebugPort::Exact,
        },
    }
}

fn observation_set(
    no_args: DebugPort,
    explicit: DebugPort,
    env: DebugPort,
    hklm: DebugPort,
    hkcu: DebugPort,
) -> Vec<RuntimeObservation> {
    vec![
        synthetic_observation(ObservationChannel::NoArguments, no_args),
        synthetic_observation(ObservationChannel::ExplicitOptions, explicit),
        synthetic_observation(ObservationChannel::Environment, env),
        synthetic_observation(ObservationChannel::PrivateHiveHklm, hklm),
        synthetic_observation(ObservationChannel::PrivateHiveHkcu, hkcu),
    ]
}

#[test]
fn standard_host_requires_exact_for_all_override_channels() {
    let standard = Elevation {
        elevated: false,
        kind: 3,
    };
    let passing = observation_set(
        DebugPort::Absent,
        DebugPort::Exact,
        DebugPort::Exact,
        DebugPort::Exact,
        DebugPort::Exact,
    );
    evaluate_runtime_observations(Ok(standard), &passing).unwrap();

    // Preserves known failing cases on a standard host: any missing positive observation fails.
    for (case, set) in [
        (
            "no-arguments leaked",
            observation_set(
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Exact,
            ),
        ),
        (
            "explicit options absent",
            observation_set(
                DebugPort::Absent,
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Exact,
            ),
        ),
        (
            "environment absent",
            observation_set(
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Exact,
            ),
        ),
        (
            "private-hive HKLM absent",
            observation_set(
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Absent,
                DebugPort::Exact,
            ),
        ),
        (
            "private-hive HKCU absent",
            observation_set(
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Absent,
            ),
        ),
    ] {
        let error = evaluate_runtime_observations(Ok(standard), &set)
            .expect_err(&format!("standard host must reject: {case}"));
        assert!(
            error.contains("elevated false"),
            "{case}: missing host context in {error}"
        );
    }
}

#[test]
fn elevated_host_requires_explicit_options_control_and_rejects_inconsistent_observations() {
    let elevated = Elevation {
        elevated: true,
        kind: 1,
    };
    // Exact shape recorded in hosted job 156336518970 (Runtime 158.0.4370.61 elevated default),
    // plus the independent ExplicitOptions positive control.
    let hosted_shape = observation_set(
        DebugPort::Absent,
        DebugPort::Exact,
        DebugPort::Absent,
        DebugPort::Absent,
        DebugPort::Absent,
    );
    evaluate_runtime_observations(Ok(elevated), &hosted_shape).unwrap();

    // If a Runtime honors the private-hive HKLM override while elevated, that is also consistent.
    let hklm_honored = observation_set(
        DebugPort::Absent,
        DebugPort::Exact,
        DebugPort::Absent,
        DebugPort::Exact,
        DebugPort::Absent,
    );
    evaluate_runtime_observations(Ok(elevated), &hklm_honored).unwrap();

    // Broken independent positive control on an elevated host must fail.
    let broken_control = observation_set(
        DebugPort::Absent,
        DebugPort::Absent,
        DebugPort::Absent,
        DebugPort::Absent,
        DebugPort::Absent,
    );
    let err = evaluate_runtime_observations(Ok(elevated), &broken_control).unwrap_err();
    assert!(err.contains("ExplicitOptions"), "{err}");

    // Inconsistent observations on an elevated host must fail.
    for (case, set) in [
        (
            "environment unexpectedly exact",
            observation_set(
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Absent,
                DebugPort::Absent,
            ),
        ),
        (
            "HKCU unexpectedly exact",
            observation_set(
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Absent,
                DebugPort::Absent,
                DebugPort::Exact,
            ),
        ),
        (
            "HKLM other value",
            observation_set(
                DebugPort::Absent,
                DebugPort::Exact,
                DebugPort::Absent,
                DebugPort::OtherValue,
                DebugPort::Absent,
            ),
        ),
        (
            "no-arguments leaked",
            observation_set(
                DebugPort::Exact,
                DebugPort::Exact,
                DebugPort::Absent,
                DebugPort::Absent,
                DebugPort::Absent,
            ),
        ),
    ] {
        assert!(
            evaluate_runtime_observations(Ok(elevated), &set).is_err(),
            "elevated host must reject: {case}"
        );
    }

    // Missing channel evidence must fail.
    let mut missing_channel = hosted_shape;
    missing_channel.retain(|o| o.channel != ObservationChannel::ExplicitOptions);
    let err = evaluate_runtime_observations(Ok(elevated), &missing_channel).unwrap_err();
    assert!(err.contains("missing or duplicate observation"), "{err}");

    // Missing host elevation evidence must fail instead of assuming elevated.
    let err =
        evaluate_runtime_observations(Err("token query failed".into()), &hklm_honored).unwrap_err();
    assert!(err.contains("host elevation evidence unavailable"), "{err}");
}
