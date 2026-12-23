use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::wire::{RegisterProject, RegisterSource, Submit};
use apollo_desktop::support::RootClass;
use apollo_desktop::{shell, Bridge, DesktopProfile};
use apollo_service::bootstrap::{start_service, RunningService};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::runtime::{Handle, Runtime};

use crate::common::native::{Desktop, Job};
use crate::common::{apollo_exe, shutdown_service, stage_portable_bundle};
use crate::page::{attach, with_bridge, Page, Scenario};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("diagnostics_switch", diagnostics_switch),
    ("diagnostics_canaries", diagnostics_canaries),
    ("diagnostics_before_window", diagnostics_before_window),
    ("diagnostics_stale_read", diagnostics_stale_read),
];

/// Alphanumeric, so encoded and punctuation-masked copies still contain it.
const CANARY: &str = "APOLLOCANARY7Q";
/// Writers drain their queue at least every 100 ms.
const SETTLE: Duration = Duration::from_millis(700);

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// File operations that a writer's short read handle can refuse for a moment.
fn retry_io(what: &str, mut operation: impl FnMut() -> std::io::Result<()>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Err(err) = operation() {
        assert!(Instant::now() < deadline, "{what}: {err}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn go(ui: &Ui, hash: &str) {
    ui.eval(&format!("location.hash = '{hash}'"));
    ui.wait(&format!("location.hash === '{hash}'"));
}

fn pref(root: &Path) -> PathBuf {
    root.join("diagnostics.pref")
}

fn pref_bytes(root: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    retry_io("read diagnostics.pref", || {
        bytes = std::fs::read(pref(root))?;
        Ok(())
    });
    bytes
}

/// `O` or `F` from the fixed record layout.
fn pref_state(root: &Path) -> char {
    char::from(pref_bytes(root)[9])
}

/// The in-process runner on one profile, stopped and started as the scenario needs.
struct Runner {
    handle: Handle,
    root: PathBuf,
    service: Mutex<Option<RunningService>>,
}

impl Runner {
    /// The previous runner releases its owner lock shortly after its shutdown returns.
    fn start(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let service = loop {
            match self.handle.block_on(start_service(&self.root)) {
                Ok(service) => break service,
                Err(err) if err.to_string().contains("profile_locked") => {
                    assert!(Instant::now() < deadline, "owner lock still held");
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(err) => panic!("{err}"),
            }
        };
        crate::common::choose_default_workspace(&service);
        *self.service.lock().unwrap() = Some(service);
    }

    fn stop(&self) {
        let service = self.service.lock().unwrap().take();
        if let Some(service) = service {
            self.handle.block_on(shutdown_service(service));
        }
    }
}

/// A new attach generation on the restarted runner.
fn reattach(page: &Page, instance: &mut String) {
    until("a new attach generation", || {
        let view = page.ok("attach_retry", json!({}));
        let fresh = view["state"] == "attached" && view["instance_id"] != json!(instance);
        if fresh {
            *instance = view["instance_id"].as_str().unwrap().to_string();
        }
        fresh
    });
}

/// Every `data-diagnostics` value the card shows, with its pending choice.
fn observe(ui: &Ui) {
    ui.eval(
        "window.__diag = [];
         new MutationObserver(() => {
           const card = document.querySelector('[data-diagnostics]');
           const seen = card ? `${card.dataset.diagnostics}|${card.dataset.pending}` : 'none';
           if (window.__diag.at(-1) !== seen) window.__diag.push(seen);
         }).observe(document.getElementById('app'), { subtree: true, childList: true, attributes: true });
         true",
    );
}

fn observed(ui: &Ui) -> Vec<String> {
    serde_json::from_value(ui.eval("window.__diag")).unwrap()
}

/// The card shows `state` with no change pending and no read in flight.
fn shown(ui: &Ui, state: &str) {
    ui.wait(&format!(
        "document.querySelector('[data-diagnostics=\"{state}\"][data-pending=\"\"]')
         && !document.querySelector('[data-k=\"diagnostics-refresh\"]').disabled"
    ));
}

fn disabled(ui: &Ui, key: &str) -> bool {
    ui.eval(&format!(
        "document.querySelector('[data-k=\"{key}\"]').disabled"
    )) == true
}

/// Events of one writer from all its slots, in time order. Read once the writers are closed.
fn events(root: &Path, writer: &str) -> Vec<Value> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root.join("logs")).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&format!("{writer}.")) && name.ends_with(".jsonl") {
            let text = std::fs::read_to_string(entry.path()).unwrap();
            found.extend(
                text.lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap()),
            );
        }
    }
    found.sort_by_key(at);
    found
}

fn at(event: &Value) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(event["ts"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc)
}

fn named<'a>(events: &'a [Value], ev: &str) -> impl Iterator<Item = &'a Value> + 'a {
    let ev = ev.to_string();
    events
        .iter()
        .filter(move |event| event["ev"] == ev.as_str())
}

/// Turning Off is shown only once the file says Off, and while another handle holds the file it is
/// not shown at all. Off, an invalid file and a missing file all collect nothing, across runner
/// restarts and new attach generations, and On never brings back what happened meanwhile. A
/// missing file comes back only through an explicit choice.
fn diagnostics_switch(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let runner = Arc::new(Runner {
        handle: runtime.handle().clone(),
        root: root.clone(),
        service: Mutex::new(None),
    });
    runner.start();
    until("runner logs", || root.join("logs").is_dir());
    let generation = runtime.block_on(attach(&root));
    let first_instance = generation.instance_id.to_string();
    let bridge = Bridge::new(generation).with_root_class(RootClass::Explicit);
    let marks: Arc<Mutex<Marks>> = Arc::default();
    let (scenario_runner, scenario_marks) = (runner.clone(), marks.clone());
    with_bridge(&root, shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        let runner = &scenario_runner;
        let root = runner.root.as_path();
        let mark = |name| scenario_marks.lock().unwrap().push((name, Utc::now()));
        let mut instance = first_instance;
        ui.wait("document.getElementById('app').dataset.state === 'empty'");
        english(&ui);
        go(&ui, "#/settings/about");
        shown(&ui, "on");
        assert_eq!(
            ui.values(".listpane [data-k]", "k"),
            [
                "set-general",
                "set-runner",
                "set-projects",
                "set-storage",
                "set-about"
            ]
        );
        let pressed = |value: &str| {
            ui.text(&format!(
                "document.querySelector('[data-k=\"diagnostics-{value}\"]').getAttribute('aria-pressed')"
            ))
        };
        assert_eq!(
            (pressed("on"), pressed("off")),
            ("true".into(), "false".into())
        );
        let view = page.ok("diagnostics_get", json!({}));
        assert_eq!(view["preference"], "on", "{view}");
        assert_eq!(view["desktop_writer"], "running");
        assert_eq!(view["runner_writer"], "unknown");
        assert_eq!(view["logs"]["state"], "present", "{view}");
        assert!(
            view["logs"]["runner"]["files"].as_u64().unwrap() >= 1,
            "{view}"
        );
        let field = |name: &str| {
            ui.text(&format!(
                "document.querySelector('[data-field=\"{name}\"]')?.textContent"
            ))
        };
        assert!(
            field("runner_logs").contains("last written"),
            "{}",
            field("runner_logs")
        );
        observe(&ui);

        // Another handle holds the file: Off cannot be confirmed and is never shown.
        let held = std::fs::File::open(pref(root)).unwrap();
        ui.click("diagnostics-off");
        ui.wait("document.querySelector('[data-k=\"diagnostics-error\"][data-error=\"diagnostics_pref_busy\"]')");
        shown(&ui, "on");
        assert_eq!(pref_state(root), 'O');
        let seen = observed(&ui);
        assert!(seen.iter().all(|s| s.starts_with("on|")), "{seen:?}");
        assert!(
            seen.iter().any(|s| s == "on|off"),
            "the pending choice: {seen:?}"
        );
        drop(held);

        // Off is shown once the file says Off.
        ui.click("diagnostics-off");
        shown(&ui, "off");
        assert_eq!(pref_state(root), 'F');
        mark("off");

        // Off: a runner restart and a new attach generation write nothing.
        runner.stop();
        runner.start();
        reattach(&page, &mut instance);
        std::thread::sleep(SETTLE);
        mark("on_click");

        // On: the next events are written, the ones in between are not.
        ui.click("diagnostics-on");
        shown(&ui, "on");
        assert_eq!(pref_state(root), 'O');
        runner.stop();
        runner.start();
        reattach(&page, &mut instance);
        std::thread::sleep(SETTLE);

        // Without a runner the switch still changes the shared file.
        runner.stop();
        ui.click("diagnostics-off");
        shown(&ui, "off");
        assert_eq!(pref_state(root), 'F');
        ui.click("diagnostics-on");
        shown(&ui, "on");
        assert_eq!(pref_state(root), 'O');

        // An invalid file collects nothing and is never replaced.
        let damaged = b"not a diagnostics preference".to_vec();
        retry_io("damage diagnostics.pref", || {
            std::fs::write(pref(root), &damaged)
        });
        ui.click("diagnostics-refresh");
        shown(&ui, "unavailable");
        ui.wait("document.querySelector('[data-warning=\"diagnostics_invalid\"]')");
        assert!(disabled(&ui, "diagnostics-on") && disabled(&ui, "diagnostics-off"));
        let refused = page.error("diagnostics_set", json!({ "enabled": true }));
        assert_eq!(refused["code"], "diagnostics_pref_unavailable", "{refused}");
        assert_eq!(refused["disposition"], "rejected");
        mark("invalid");
        runner.start();
        reattach(&page, &mut instance);
        std::thread::sleep(SETTLE);
        runner.stop();
        assert_eq!(pref_bytes(root), damaged);

        // A missing file is not recreated by the runner. The owner's choice restores it.
        retry_io("remove diagnostics.pref", || {
            std::fs::remove_file(pref(root))
        });
        runner.start();
        reattach(&page, &mut instance);
        std::thread::sleep(SETTLE);
        assert!(
            !pref(root).exists(),
            "the runner recreated a removed preference"
        );
        ui.click("diagnostics-refresh");
        ui.wait("document.querySelector('[data-warning=\"diagnostics_missing\"]')");
        assert!(!disabled(&ui, "diagnostics-on") && !disabled(&ui, "diagnostics-off"));
        mark("restore_click");
        ui.click("diagnostics-off");
        shown(&ui, "off");
        let restored = pref_bytes(root);
        assert_eq!(restored[9], b'F');
        assert_eq!(&restored[20..31], b"desktop    ");
        assert_eq!(&restored[32..42], b"0000000001");
        ui.click("diagnostics-on");
        shown(&ui, "on");
        reattach_after_restart(runner, &page, &mut instance);

        // End with Off, which the next Desktop and runner keep.
        ui.click("diagnostics-off");
        shown(&ui, "off");
        mark("final_off");
    });
    runner.stop();

    // A restarted Desktop writer and runner keep Off.
    let profile = DesktopProfile::acquire(&root).unwrap();
    profile.emit_diag_attach(999);
    std::thread::sleep(SETTLE);
    drop(profile);
    runner.start();
    std::thread::sleep(SETTLE);
    runner.stop();
    assert_eq!(pref_state(&root), 'F');

    let marks = marks.lock().unwrap().clone();
    let time = |name: &str| marks.iter().find(|(n, _)| *n == name).unwrap().1;
    let desktop = events(&root, "desktop");
    let runner_events = events(&root, "runner");
    let all: Vec<Value> = desktop.iter().chain(&runner_events).cloned().collect();
    let quiet = [
        ("off", "on_click"),
        ("invalid", "restore_click"),
        ("final_off", "final_off"),
    ];
    for (from, to) in quiet {
        let (from, to) = (time(from), if from == to { Utc::now() } else { time(to) });
        let written: Vec<_> = all.iter().filter(|e| at(e) > from && at(e) < to).collect();
        assert!(
            written.is_empty(),
            "written while not collecting: {written:?}"
        );
    }
    let after = |events: &[Value], ev: &str, from: &str| {
        named(events, ev).filter(|e| at(e) > time(from)).count()
    };
    assert!(
        after(&desktop, "logging_enabled", "on_click") >= 1,
        "{desktop:?}"
    );
    assert!(after(&desktop, "attach", "on_click") >= 1, "{desktop:?}");
    assert!(
        after(&runner_events, "runner_start", "on_click") >= 1,
        "{runner_events:?}"
    );
    assert!(
        after(&desktop, "logging_enabled", "restore_click") >= 1,
        "{desktop:?}"
    );
    assert!(after(&runner_events, "runner_start", "restore_click") >= 1);
    assert!(
        !desktop.iter().any(|e| e["attach_gen"] == 999),
        "a closed Desktop writer kept writing"
    );
}

/// After a restore to On, a runner restart and attach generation are written again.
fn reattach_after_restart(runner: &Runner, page: &Page, instance: &mut String) {
    runner.stop();
    runner.start();
    reattach(page, instance);
    std::thread::sleep(SETTLE);
}

/// Replace `bridge.<name>` in the page; `body` sees the original as `real`.
fn wrap_bridge(page: &Page, name: &str, body: &str) {
    let settled = page.settle(&format!(
        "import('./js/bridge.js').then(({{ bridge }}) => {{ const real = bridge.{name};
           bridge.{name} = (...args) => {body}; }})"
    ));
    assert!(settled.get("ok").is_some(), "{settled}");
}

/// What the card shows, as `on`, `off` or another state.
fn card_state(ui: &Ui) -> String {
    ui.text("document.querySelector('[data-diagnostics]').dataset.diagnostics")
}

/// A read that saw Off cannot replace a confirmed On. While a read is in flight the switch is
/// unavailable, and a read asked for during a change starts only after the change is confirmed.
fn diagnostics_stale_read(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let runner = Runner {
        handle: runtime.handle().clone(),
        root: root.clone(),
        service: Mutex::new(None),
    };
    runner.start();
    let generation = runtime.block_on(attach(&root));
    let bridge = Bridge::new(generation).with_root_class(RootClass::Explicit);
    let page_root = root.clone();
    with_bridge(&root, shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        let root = page_root.as_path();
        ui.wait("document.getElementById('app').dataset.state === 'empty'");
        english(&ui);
        go(&ui, "#/settings/about");
        shown(&ui, "on");
        ui.click("diagnostics-off");
        shown(&ui, "off");
        assert_eq!(pref_state(root), 'F');
        observe(&ui);

        // The runner answers Off, and the page holds that answer.
        wrap_bridge(
            &page,
            "diagnosticsGet",
            "real(...args).then((view) => window.__held ? view : new Promise((resolve) => {
               window.__held = 1; window.__release = () => resolve(view); }))",
        );
        ui.click("diagnostics-refresh");
        ui.wait("window.__release");

        // Choose On while the Off answer is held. Where the switch accepts it, wait for the
        // confirmation before the held answer arrives.
        let accepted = ui.eval(
            "(() => { const on = document.querySelector('[data-k=\"diagnostics-on\"]');
               const enabled = !on.disabled; on.click(); return enabled; })()",
        ) == true;
        if accepted {
            ui.wait("document.querySelector('[data-diagnostics=\"on\"][data-pending=\"\"]')");
            assert_eq!(pref_state(root), 'O');
        } else {
            std::thread::sleep(SETTLE);
            assert_eq!(
                ui.text("document.querySelector('[data-diagnostics]').dataset.pending"),
                ""
            );
            assert_eq!(pref_state(root), 'F', "a disabled switch changed the file");
        }
        ui.eval("window.__release(); true");
        ui.wait("!document.querySelector('[data-k=\"diagnostics-refresh\"]').disabled");

        // The card and the file agree once the held answer has arrived.
        let file = pref_state(root);
        let card = card_state(&ui);
        assert_eq!(
            card,
            if file == 'O' { "on" } else { "off" },
            "the card shows {card} while the file says {file}: {:?}",
            observed(&ui)
        );
        assert!(
            !accepted,
            "the switch accepted a choice while a read was in flight"
        );

        // After the read settles the choice is available and confirmed On stays.
        ui.click("diagnostics-on");
        shown(&ui, "on");
        assert_eq!(pref_state(root), 'O');

        // A read asked for during a change starts after the confirmation and sees it.
        wrap_bridge(
            &page,
            "diagnosticsGet",
            "(window.__gets = (window.__gets ?? 0) + 1, real(...args))",
        );
        wrap_bridge(
            &page,
            "diagnosticsSet",
            "real(...args).then((view) => new Promise((resolve) => {
               window.__releaseSet = () => resolve(view); }))",
        );
        ui.click("diagnostics-off");
        ui.wait("window.__releaseSet");
        go(&ui, "#/settings/general");
        go(&ui, "#/settings/about");
        ui.wait("document.querySelector('[data-diagnostics=\"on\"][data-pending=\"off\"]')");
        assert_eq!(
            ui.eval("window.__gets ?? 0"),
            json!(0),
            "a read started during the change"
        );
        ui.eval("window.__releaseSet(); true");
        shown(&ui, "off");
        assert_eq!(ui.eval("window.__gets"), json!(1));
        std::thread::sleep(SETTLE);
        assert_eq!(card_state(&ui), "off");
        assert_eq!(pref_state(root), 'F');

        // Confirmed On is never followed by an earlier Off.
        let seen: Vec<String> = observed(&ui).into_iter().filter(|s| s != "none").collect();
        let on = seen.iter().position(|s| s == "on|").expect("confirmed On");
        let off = seen.iter().rposition(|s| s == "off|").unwrap();
        assert!(
            seen[on..off].iter().all(|s| s.starts_with("on|")),
            "{seen:?}"
        );
    });
    runner.stop();
}

/// Lowercase alphanumerics only, so masked and escaped copies still match.
fn folded(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// No canary, private path or account name in `text`, in any spelling.
fn assert_clean(what: &str, text: &str, paths: &[&Path]) {
    let flat = folded(text);
    assert!(
        !flat.contains(&folded(CANARY)),
        "{what} carries the canary: {text}"
    );
    assert!(
        !text.contains(":\\") && !text.contains(":/"),
        "{what} carries a path: {text}"
    );
    let home = std::env::var("USERPROFILE").unwrap();
    let mut private: Vec<String> = vec![home.clone()];
    if let Some(account) = Path::new(&home).file_name() {
        private.push(account.to_string_lossy().to_string());
    }
    private.extend(paths.iter().map(|p| p.display().to_string()));
    for value in private {
        let value = folded(&value);
        assert!(
            value.len() < 4 || !flat.contains(&value),
            "{what} carries {value}: {text}"
        );
    }
}

fn cli(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(apollo_exe())
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// One `code: fixed text` line on stderr.
fn support_line(stderr: &str, code: &str) {
    let lines: Vec<_> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{stderr}");
    assert!(lines[0].starts_with(&format!("{code}: ")), "{stderr}");
}

async fn provision(client: &ApiClient, scope: &Path) {
    let project = format!("p-{CANARY}");
    let register = RegisterProject {
        project_id: project.clone(),
        scope_root: scope.to_str().unwrap().into(),
        grant_read: true,
    };
    client.register_project("o13:p", &register).await.unwrap();
    let mut sources = Vec::new();
    for name in ["old", "new"] {
        let source = format!("s-{CANARY}-{name}");
        let register = RegisterSource {
            source_id: source.clone(),
            path: scope
                .join(format!("{CANARY} {name}.md"))
                .to_str()
                .unwrap()
                .into(),
            grant_read: true,
        };
        client
            .register_source(&project, &format!("o13:{name}"), &register)
            .await
            .unwrap();
        sources.push(source);
    }
    let submit = Submit {
        project_id: project,
        goal: format!("Compare {CANARY} retention, key sk-{CANARY}"),
        source_ids: sources,
    };
    let run = client.submit_task("o13:run", &submit).await.unwrap();
    client.wait_for_run(run.data.run_id).await.unwrap();
}

/// Synthetic canaries in the root path, project and note names, note content, goal and error
/// arguments stay out of Settings Copy diagnostics, persisted events and CLI stderr.
fn diagnostics_canaries(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join(format!("data {CANARY}"));
    let scope = dir.join(format!("notes {CANARY}"));
    std::fs::create_dir(&scope).unwrap();
    for name in ["old", "new"] {
        let body = format!("# Policy {CANARY}\n\nRetention: 30 days. Token sk-{CANARY}.\n");
        std::fs::write(scope.join(format!("{CANARY} {name}.md")), body).unwrap();
    }
    let outside = dir.join(format!("outside {CANARY}.md"));
    std::fs::write(&outside, "# Outside\n").unwrap();
    let not_a_folder = dir.join(format!("{CANARY}.txt"));
    std::fs::write(&not_a_folder, "x").unwrap();
    let service = runtime.block_on(start_service(&root)).unwrap();
    crate::common::choose_default_workspace(&service);
    let generation = runtime.block_on(attach(&root));
    runtime.block_on(provision(&generation.client, &scope));
    let bridge = Bridge::new(generation).with_root_class(RootClass::Explicit);
    let window_root = root.clone();
    let (dir, scope_dir) = (dir.to_path_buf(), scope.clone());
    with_bridge(&window_root, shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        let paths = [dir.as_path(), root.as_path(), scope_dir.as_path()];
        ui.wait("document.getElementById('app').dataset.state === 'ready'");
        english(&ui);

        // Errors whose arguments and service text carry the canary.
        let project = format!("p-{CANARY}");
        let missing = page.error(
            "project_get",
            json!({ "project_id": format!("missing-{CANARY}") }),
        );
        assert_eq!(missing["code"], "not_found", "{missing}");
        let source = json!({ "project_id": project, "source_id": format!("s-{CANARY}-old") });
        page.ok("source_revoke", source.clone());
        let revoked = page.error("source_get", source);
        assert_eq!(revoked["code"], "grant_revoked", "{revoked}");

        // Settings Copy diagnostics: the summary shown is the summary copied.
        go(&ui, "#/settings/about");
        shown(&ui, "on");
        ui.eval("window.__copied = null; navigator.clipboard.writeText = (text) => { window.__copied = text; return Promise.resolve(); }");
        ui.click("diagnostics-copy");
        ui.wait("typeof window.__copied === 'string'");
        ui.wait("document.querySelector('[data-copied=\"ok\"]')");
        let copied = ui.text("window.__copied");
        let summary = ui.text("document.querySelector('[data-k=\"support-summary\"]').textContent");
        assert_eq!(copied, summary);
        for expected in [
            "Apollo Desktop diagnostics",
            "profile_root: explicit",
            "diagnostics_preference: on",
            "desktop_log_writer: running",
            "runner_log_writer: unknown",
            "runner_logs: ",
            "recent_errors:",
            " not_found",
            " grant_revoked",
        ] {
            assert!(copied.contains(expected), "{expected} missing: {copied}");
        }
        assert_clean("Settings Copy diagnostics", &copied, &paths);
        let direct = page.ok("diagnostics_copy", json!({}));
        assert_clean("diagnostics_copy", direct.as_str().unwrap(), &paths);
        let view = page.ok("diagnostics_get", json!({}));
        assert_clean("diagnostics_get", &view.to_string(), &paths);

        // CLI support diagnostics on the same profile keep their exit codes and stdout.
        let (code, stdout, stderr) = cli(&root, &["project", "show", &format!("missing-{CANARY}")]);
        assert_eq!((code, stdout.as_str()), (5, ""), "{stderr}");
        support_line(&stderr, "not_found");
        assert_clean("CLI not_found", &stderr, &paths);
        let key = format!("o13:{CANARY}");
        let outside_path = outside.to_str().unwrap();
        let args = [
            "source",
            "register",
            "--project",
            &project,
            "--source",
            "outside",
            "--path",
            outside_path,
            "--grant-read",
            "--key",
            &key,
        ];
        let (code, stdout, stderr) = cli(&root, &args);
        assert_eq!((code, stdout.as_str()), (4, ""), "{stderr}");
        support_line(&stderr, "scope_escape");
        assert_clean("CLI scope_escape", &stderr, &paths);
        let absent = dir.join(format!("absent {CANARY}"));
        let (code, stdout, stderr) = cli(&absent, &["status"]);
        assert!(
            [2, 3].contains(&code) && stdout.is_empty(),
            "{code} {stdout} {stderr}"
        );
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        assert_clean("CLI status without a runner", &stderr, &paths);
        let (code, stdout, stderr) = cli(&not_a_folder, &["serve"]);
        let envelope: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert!(envelope["error"]["code"].is_string(), "{stdout}");
        assert!([2, 3].contains(&code), "{code} {stderr}");
        support_line(&stderr, envelope["error"]["code"].as_str().unwrap());
        assert_clean("CLI serve refusal", &stderr, &paths);
    });
    runtime.block_on(shutdown_service(service));
    for writer in ["runner", "desktop"] {
        let events = events(&window_root, writer);
        let text = serde_json::to_string(&events).unwrap();
        assert_clean(&format!("{writer} events"), &text, &[&window_root, &scope]);
    }
}

/// The dialog before the window offers Copy diagnostics and stays open after it, so the owner can
/// copy again or close it. Its text is `launch_summary`, which the unit tests in `support.rs` sweep
/// with canaries. This host lets only the foreground window use the clipboard, so the copied text
/// is checked here when the clipboard changed and reported otherwise.
fn diagnostics_before_window(dir: &Path) {
    let bundle = dir.join("bundle");
    stage_portable_bundle(&bundle);
    let target = dir.join(format!("{CANARY} not a folder.txt"));
    std::fs::write(&target, "x").unwrap();
    let mut desktop = Desktop::start_with(&bundle, dir, Job::kill_on_close(true), |command| {
        command.arg("--data-dir").arg(&target);
    });
    let code = desktop.refused();
    let dialog = desktop.visible_windows();
    let before = clipboard::sequence();
    for _ in 0..6 {
        desktop.press_dialog_button(100);
        std::thread::sleep(Duration::from_millis(500));
    }
    // Copy keeps the same dialog open. Close still ends the process.
    assert_eq!(
        format!("{:?}", desktop.visible_windows()),
        format!("{dialog:?}")
    );
    // A background session may be allowed to empty the clipboard and then refused the text.
    let copied = (clipboard::sequence() != before)
        .then(clipboard::text)
        .flatten();
    if let Some(text) = copied {
        for expected in [
            "Apollo Desktop diagnostics".to_string(),
            "stage: before_window".to_string(),
            format!("code: {code}"),
            "profile_root: explicit".to_string(),
        ] {
            assert!(text.contains(&expected), "{expected} missing: {text}");
        }
        assert_clean("pre-window Copy diagnostics", &text, &[dir, &target]);
        println!("pre-window copy: clipboard text checked");
    } else {
        println!("pre-window copy: the clipboard refused this background session");
    }
    assert_ne!(desktop.close(), 0);
}

/// Named moments of the switch scenario, compared with the persisted event timeline.
type Marks = Vec<(&'static str, DateTime<Utc>)>;

mod clipboard {
    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    pub fn sequence() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn text() -> Option<String> {
        for _ in 0..50 {
            if unsafe { OpenClipboard(HWND::default()) }.is_ok() {
                let text = unsafe { read() };
                unsafe {
                    let _ = CloseClipboard();
                }
                return text;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        None
    }

    unsafe fn read() -> Option<String> {
        let data = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?;
        let memory = HGLOBAL(data.0);
        let wide = GlobalLock(memory).cast::<u16>();
        if wide.is_null() {
            return None;
        }
        let mut len = 0;
        while *wide.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
        let _ = GlobalUnlock(memory);
        Some(text)
    }
}
