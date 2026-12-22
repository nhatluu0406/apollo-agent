//! Runs one scenario per process and drives the page from the test side.
//!
//! The page is reached with WebView2 `ExecuteScript` from this process. `apollo.exe` has no
//! matching control.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use apollo_core::wire::Discovery;
use apollo_desktop::attach::try_attach;
use apollo_desktop::{shell, AttachGeneration, Bridge, DesktopProfile};
use serde_json::{json, Value};
use tauri::{AppHandle, Context, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};
use tokio::runtime::Runtime;

use crate::common::api_fixture::ApiFixture;
use crate::common::native::{clear_webview2_settings, Job};
use crate::common::{prepare_profile, profile_id_from_root, write_protected_discovery, TestDir};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
const SCENARIO_TIMEOUT: Duration = Duration::from_secs(120);

/// A scenario's lifetime. The review host's capture matrix runs longer than any other scene, so its
/// launcher names a longer bound in `APOLLO_REVIEW_TIMEOUT` (seconds). No other suite sets it.
fn scenario_timeout() -> Duration {
    std::env::var("APOLLO_REVIEW_TIMEOUT")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(SCENARIO_TIMEOUT, Duration::from_secs)
}

pub type Scenario = (&'static str, fn(&Path));

/// The production window configuration with an inert page instead of the Desktop UI.
///
/// The bridge scenarios count every request and key the page causes. The Desktop UI reads projects
/// and reports visibility on load, so they drive this page instead. `native_welcome` covers the UI.
pub fn bridge_context() -> Context<Wry> {
    tauri::generate_context!("tests/bridge_page/tauri.conf.json")
}

/// Accepts the libtest arguments that `cargo test` passes: a name filter and `--list`.
pub fn main(scenarios: &[Scenario]) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, name, dir] = args.as_slice() {
        if flag == "--scenario" {
            let (_, run) = scenarios.iter().find(|(n, _)| n == name).unwrap();
            run(Path::new(dir));
            return ExitCode::SUCCESS;
        }
    }
    let filter = args.iter().find(|arg| !arg.starts_with('-'));
    let selected: Vec<&'static str> = scenarios
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| filter.is_none_or(|f| name.contains(f.as_str())))
        .collect();
    if args.iter().any(|arg| arg == "--list") {
        selected.iter().for_each(|name| println!("{name}: test"));
        return ExitCode::SUCCESS;
    }
    let started = Instant::now();
    println!("\nrunning {} tests", selected.len());
    let mut failed = 0;
    // One window at a time. Windows that open together compete for the foreground, which the
    // keyboard scenarios need.
    for name in &selected {
        match run_child(name) {
            Ok(()) => println!("test {name} ... ok"),
            Err(output) => {
                failed += 1;
                println!("test {name} ... FAILED\n{output}");
            }
        }
    }
    println!(
        "\ntest result: {}. {} passed; {failed} failed; 0 ignored; 0 measured; {} filtered out; finished in {:.2}s\n",
        if failed == 0 { "ok" } else { "FAILED" },
        selected.len() - failed,
        scenarios.len() - selected.len(),
        started.elapsed().as_secs_f32()
    );
    ExitCode::from(u8::from(failed > 0))
}

fn run_child(name: &str) -> Result<(), String> {
    let dir = TestDir::new();
    let log = dir.path().join("scenario.log");
    let file = std::fs::File::create(&log).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    clear_webview2_settings(&mut command);
    let mut child = command
        .args(["--scenario", name])
        .arg(dir.path())
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let job = Job::kill_on_close(true);
    job.assign(&mut child);
    let deadline = Instant::now() + scenario_timeout();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(job);
    if status.is_some_and(|status| status.success()) {
        return Ok(());
    }
    let output = std::fs::read(&log).unwrap_or_default();
    Err(format!("{status:?}\n{}", String::from_utf8_lossy(&output)))
}

/// Open the window exactly as `main.rs` does, then run `scenario` beside the event loop.
pub fn with_window(
    root: &Path,
    context: Context<Wry>,
    generation: AttachGeneration,
    scenario: impl FnOnce(Page) + Send + 'static,
) {
    with_bridge(root, context, Bridge::new(generation), scenario);
}

pub fn with_bridge(
    root: &Path,
    context: Context<Wry>,
    bridge: Bridge,
    scenario: impl FnOnce(Page) + Send + 'static,
) {
    with_opened(
        root,
        |profile| shell::open(context, profile, bridge),
        scenario,
    );
}

/// Open the exact production window with a test-only `--log-net-log` option for V11 capture.
pub fn with_window_netlog(
    root: &Path,
    context: Context<Wry>,
    generation: AttachGeneration,
    netlog: &Path,
    scenario: impl FnOnce(Page) + Send + 'static,
) {
    let bridge = Bridge::new(generation);
    with_opened(
        root,
        |profile| shell::open_with_netlog_for_test(context, profile, bridge, netlog),
        scenario,
    );
}

fn with_opened(
    root: &Path,
    open: impl FnOnce(&DesktopProfile) -> Result<(tauri::App, PathBuf), apollo_desktop::LaunchError>,
    scenario: impl FnOnce(Page) + Send + 'static,
) {
    let profile = DesktopProfile::acquire(root).unwrap();
    let (app, _) = open(&profile).unwrap();
    let handle = app.handle().clone();
    std::thread::spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let page = Page::of(handle.get_webview_window("main").unwrap());
            page.loaded();
            scenario(page);
        }));
        handle.exit(i32::from(outcome.is_err()));
    });
    let code = app.run_return(|_, _| {});
    drop(profile);
    assert_eq!(code, 0, "scenario failed");
}

/// An attach generation on the fixture runner, with the request log empty.
pub fn attached_to_fixture(dir: &Path) -> (Runtime, PathBuf, ApiFixture, AttachGeneration) {
    attached_to_fixture_with(dir, |_| {})
}

/// As `attached_to_fixture`, with `before` run on the fixture before the runner is attached, for
/// what the attach itself reads, such as the advertised features.
pub fn attached_to_fixture_with(
    dir: &Path,
    before: impl FnOnce(&ApiFixture),
) -> (Runtime, PathBuf, ApiFixture, AttachGeneration) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let (fixture, generation) = runtime.block_on(async {
        prepare_profile(&root).await;
        let fixture = ApiFixture::start(profile_id_from_root(&root)).await;
        before(&fixture);
        write_protected_discovery(&root, &fixture.discovery);
        let generation = attach(&root).await;
        (fixture, generation)
    });
    fixture.take_requests();
    fixture.take_connections();
    (runtime, root, fixture, generation)
}

/// An attach generation on whatever runner `root` names now.
pub async fn attach(root: &Path) -> AttachGeneration {
    let observation = try_attach(root).await;
    let failure = (observation.code, observation.message);
    let generation = observation.generation;
    generation.unwrap_or_else(|| panic!("{failure:?}"))
}

pub fn second_window(page: &Page, folder: PathBuf) -> Page {
    let url = WebviewUrl::App("index.html".into());
    let window = WebviewWindowBuilder::new(page.app(), "other", url)
        .data_directory(folder)
        .general_autofill_enabled(false)
        .visible(false)
        .build()
        .unwrap();
    let other = Page::of(window);
    other.loaded();
    other
}

pub struct Page {
    pub window: WebviewWindow,
    /// Everything the page returned, for the secret scan.
    seen: RefCell<Vec<String>>,
    next: Cell<u32>,
}

impl Page {
    pub fn of(window: WebviewWindow) -> Self {
        Self {
            window,
            seen: RefCell::default(),
            next: Cell::new(0),
        }
    }

    pub fn app(&self) -> &AppHandle {
        self.window.app_handle()
    }

    pub fn loaded(&self) {
        let ready = "document.readyState === 'complete' && !!document.querySelector('iframe#__tauri_isolation__')";
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while self.eval(ready) != true {
            assert!(Instant::now() < deadline, "page did not load");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn eval(&self, script: &str) -> Value {
        let (sender, receiver) = channel();
        self.window
            .eval_with_callback(script, move |result| {
                let _ = sender.send(result);
            })
            .unwrap();
        let result = receiver
            .recv_timeout(REPLY_TIMEOUT)
            .unwrap_or_else(|err| panic!("{err}: {script}"));
        // WebView2 answers a script that threw with an empty string (wry, ExecuteScriptWithResult).
        let value = serde_json::from_str(&result)
            .unwrap_or_else(|err| panic!("{err}: callback {result:?} for script: {script}"));
        self.seen.borrow_mut().push(result);
        value
    }

    /// `{"ok": value}` or `{"err": reason}` once the promise settles.
    pub fn settle(&self, promise: &str) -> Value {
        self.answer(self.start(promise))
    }

    /// Start a promise without waiting for it.
    pub fn start(&self, promise: &str) -> u32 {
        let id = self.next.replace(self.next.get() + 1);
        self.eval(&format!(
            "(() => {{ const t = (window.__t ??= {{}});
               Promise.resolve().then(() => {promise}).then(
                 (v) => {{ t[{id}] = {{ ok: v ?? null }} }},
                 (e) => {{ t[{id}] = {{ err: e instanceof Error ? String(e) : e }} }}); }})()"
        ));
        id
    }

    pub fn answer(&self, id: u32) -> Value {
        self.answer_within(id, REPLY_TIMEOUT)
    }

    pub fn answer_within(&self, id: u32, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let settled = self.eval(&format!("window.__t?.[{id}] ?? null"));
            if !settled.is_null() {
                return settled;
            }
            assert!(Instant::now() < deadline, "no answer for promise {id}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn invoke(&self, command: &str, args: Value) -> Value {
        self.answer(self.start_invoke(command, args))
    }

    pub fn start_invoke(&self, command: &str, args: Value) -> u32 {
        self.start(&format!(
            "window.__TAURI_INTERNALS__.invoke({}, {args})",
            json!(command)
        ))
    }

    pub fn ok(&self, command: &str, args: Value) -> Value {
        let answer = self.invoke(command, args);
        let ok = answer.get("ok").cloned();
        ok.unwrap_or_else(|| panic!("{command}: {answer}"))
    }

    /// As `ok`, for a command that waits on a process.
    pub fn ok_within(&self, command: &str, args: Value, timeout: Duration) -> Value {
        let answer = self.answer_within(self.start_invoke(command, args), timeout);
        let ok = answer.get("ok").cloned();
        ok.unwrap_or_else(|| panic!("{command}: {answer}"))
    }

    /// Load the document again, as a renderer reload does.
    pub fn reload(&self) {
        self.eval("void (window.__before = 1, location.reload())");
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while self.eval("window.__before ?? null") == 1 {
            assert!(Instant::now() < deadline, "page did not reload");
            std::thread::sleep(Duration::from_millis(20));
        }
        self.loaded();
    }

    /// Text that the page must never have received.
    pub fn assert_never_seen(&self, text: &str) {
        let seen = self.seen.borrow();
        assert!(!seen.iter().any(|s| s.contains(text)), "{text} in the page");
    }

    /// The `data` of a successful read. Nothing but `g` may accompany it.
    pub fn data(&self, command: &str, args: Value) -> Value {
        let answer = self.invoke(command, args);
        let reading = answer["ok"].as_object();
        let reading = reading.unwrap_or_else(|| panic!("{command}: {answer}"));
        assert_eq!(reading.keys().collect::<Vec<_>>(), ["data", "g"]);
        assert!(reading["g"].as_u64().unwrap() > 0);
        reading["data"].clone()
    }

    pub fn error(&self, command: &str, args: Value) -> Value {
        let answer = self.invoke(command, args);
        assert!(answer.get("err").is_some(), "{command}: {answer}");
        answer["err"].clone()
    }

    /// Search every value the page returned and every surface it can read by itself.
    pub fn assert_no_secret(&self, discovery: &Discovery) {
        let surface = self.eval(
            "JSON.stringify([
               document.documentElement.outerHTML,
               document.cookie,
               { ...localStorage }, { ...sessionStorage },
               performance.getEntries().map((e) => e.name),
               Object.getOwnPropertyNames(window).filter((n) => /tauri|apollo|ipc/i.test(n)),
               ...Object.getOwnPropertyNames(window.__TAURI_INTERNALS__).map((n) => {
                 const v = window.__TAURI_INTERNALS__[n];
                 return [n, typeof v === 'function' ? v.toString() : v];
               }),
             ])",
        );
        let surface = surface.as_str().expect("readable page surface");
        assert!(surface.contains("convertFileSrc"), "{surface}");
        let pem_line = discovery.tls_ca_cert_pem.lines().nth(1).unwrap();
        let port = discovery.port.to_string();
        for text in self.seen.borrow().iter() {
            assert!(!text.contains(&discovery.bearer_token), "bearer in {text}");
            assert!(!text.contains(pem_line), "CA in {text}");
            assert!(!text.contains("BEGIN CERTIFICATE"), "CA in {text}");
            let named = text
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|token| token == port);
            assert!(!named, "port {port} in {text}");
        }
    }
}
