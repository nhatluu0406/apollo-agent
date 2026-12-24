use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::protocol::PROTOCOL_RANGE;
use apollo_core::wire::{RegisterProject, RegisterSource, RunState, Submit};
use apollo_core::DB_SCHEMA_VERSION;
use apollo_desktop::spawn::{spawn_runner, wait_for_attach_after_spawn};
use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::start_service;
use serde_json::{json, Value};
use tauri::Theme;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::common::api_fixture::{ApiFixture, Reply};
use crate::common::native::processes_under;
use crate::common::{stage_portable_bundle, write_protected_discovery};
use crate::page::{attach, attached_to_fixture, with_bridge, Scenario};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("settings_preferences", settings_preferences),
    ("settings_stop_and_start", settings_stop_and_start),
    ("settings_home_start", settings_home_start),
    ("settings_runner_states", settings_runner_states),
    ("settings_unresolved_stop", settings_unresolved_stop),
];

/// Stop waits up to 30 s for the runner and Start up to 15 s for discovery.
const PROCESS_WAIT: Duration = Duration::from_secs(45);
const WIDTHS: [f64; 4] = [720.0, 1024.0, 1180.0, 1280.0];

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn runners(dir: &Path) -> usize {
    let running = processes_under(dir).into_iter();
    running
        .filter(|(_, image)| image.ends_with("apollo-runner.exe"))
        .count()
}

fn go(ui: &Ui, hash: &str) {
    ui.eval(&format!("location.hash = '{hash}'"));
    ui.wait(&format!("location.hash === '{hash}'"));
}

fn field(ui: &Ui, name: &str) -> String {
    ui.text(&format!(
        "document.querySelector('[data-field=\"{name}\"]')?.textContent"
    ))
}

fn runner_section(ui: &Ui) -> String {
    ui.text("document.querySelector('[data-runner-section]')?.dataset.runnerSection")
}

/// Record each distinct combination of runner state, Stop and Start that the page shows.
fn observe_runner(ui: &Ui) {
    ui.eval(
        "window.__runner = [];
         new MutationObserver(() => {
           const section = document.querySelector('[data-runner-section]')?.dataset.runnerSection;
           const stop = document.querySelector('[data-k=\"runner-stop\"]');
           const start = document.querySelector('[data-k=\"runner-start\"]');
           const seen = `${section}|${stop ? (stop.disabled ? 'stop-off' : 'stop-on') : 'no-stop'}|${start ? 'start' : 'no-start'}`;
           if (window.__runner.at(-1) !== seen) window.__runner.push(seen);
         }).observe(document.getElementById('app'), { subtree: true, childList: true, attributes: true });
         true",
    );
}

fn observed(ui: &Ui) -> Vec<String> {
    serde_json::from_value(ui.eval("window.__runner")).unwrap()
}

fn dialog_body(ui: &Ui) -> String {
    ui.text("document.getElementById('dialog-body')?.textContent")
}

fn escape(ui: &Ui) {
    ui.eval(
        "document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))",
    );
}

/// The project and two notes registered through the client, and one attempt waiting for a decision.
async fn registered(client: &ApiClient, scope: &Path, waiting: bool) -> Option<Uuid> {
    let project = RegisterProject {
        project_id: "tai-lieu".into(),
        scope_root: scope.to_str().unwrap().into(),
        grant_read: true,
    };
    client.register_project("d122b:p", &project).await.unwrap();
    for name in ["old", "new"] {
        let source = RegisterSource {
            source_id: name.into(),
            path: scope.join(format!("{name}.md")).to_str().unwrap().into(),
            grant_read: true,
        };
        let key = format!("d122b:{name}");
        client
            .register_source("tai-lieu", &key, &source)
            .await
            .unwrap();
    }
    if !waiting {
        return None;
    }
    let submit = Submit {
        project_id: "tai-lieu".into(),
        goal: "Compare retention".into(),
        source_ids: vec!["old".into()],
    };
    let run_id = client
        .submit_task("d122b:run", &submit)
        .await
        .unwrap()
        .data
        .run_id;
    let snapshot = client.wait_for_run(run_id).await.unwrap();
    assert_eq!(snapshot.state, RunState::WaitingForInput);
    Some(run_id)
}

fn notes(dir: &Path) -> PathBuf {
    let scope = dir.join("T\u{e0}i li\u{1ec7}u");
    std::fs::create_dir(&scope).unwrap();
    std::fs::write(scope.join("old.md"), "# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(
        scope.join("new.md"),
        "# Ch\u{ed}nh s\u{e1}ch v2\n\nRetention: 90 days\n",
    )
    .unwrap();
    scope
}

/// The bundle runner, started the way the launcher starts it.
fn bundle_runner(dir: &Path) -> (PathBuf, PathBuf) {
    let bundle = dir.join("bundle");
    stage_portable_bundle(&bundle);
    (bundle.join("data"), bundle.join("apollo-runner.exe"))
}

fn source_ids(value: &Value) -> Vec<String> {
    let mut ids: Vec<String> = value["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["source_id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

/// Theme and language persist for the profile across reload. System follows the Windows scheme.
fn settings_preferences(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let service = runtime.block_on(start_service(&root)).unwrap();
    crate::common::choose_default_workspace(&service);
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            english(&ui);

            go(&ui, "#/settings/general");
            ui.wait("document.querySelector('[data-section=\"general\"]')");
            ui.wait_focus("page-title");
            assert_eq!(
                ui.text("document.querySelector('[data-title]').textContent"),
                "General"
            );
            assert_eq!(
                ui.values(".nav a", "k"),
                [
                    "nav-home",
                    "nav-chat",
                    "nav-inbox",
                    "nav-activity",
                    "nav-files",
                    "nav-settings"
                ]
            );
            let current = ui.text(
                "document.querySelector('[data-k=\"nav-settings\"]').getAttribute('aria-current')",
            );
            assert_eq!(current, "page");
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
            assert!(ui.eval("!!document.querySelector('[data-prefs=\"saved\"]')") == true);

            // Language: the button keeps focus and the page follows.
            ui.click("pf-lang-vi");
            ui.wait("document.documentElement.lang === 'vi'");
            ui.wait_focus("pf-lang-vi");
            assert_eq!(
                ui.text("document.querySelector('[data-title]').textContent"),
                "Chung"
            );
            let pressed =
                "document.querySelector('[data-k=\"pf-lang-vi\"]').getAttribute('aria-pressed')";
            assert_eq!(ui.text(pressed), "true");

            // Theme: an explicit choice wins over Windows.
            ui.click("pf-theme-dark");
            ui.wait_focus("pf-theme-dark");
            assert_eq!(ui.text("document.documentElement.dataset.theme"), "dark");
            let stored = ui.text("localStorage.getItem('apollo.prefs')");
            assert_eq!(stored, r#"{"v":1,"theme":"dark","lang":"vi"}"#);
            for width in WIDTHS {
                ui.fits(width);
            }

            // Reload restores both before the first render.
            ui.eval("location.reload()");
            std::thread::sleep(Duration::from_millis(300));
            page.loaded();
            ui.wait("document.querySelector('[data-section=\"general\"]')");
            assert_eq!(ui.text("location.hash"), "#/settings/general");
            assert_eq!(ui.text("document.documentElement.lang"), "vi");
            assert_eq!(ui.text("document.documentElement.dataset.theme"), "dark");
            let pressed =
                "document.querySelector('[data-k=\"pf-theme-dark\"]').getAttribute('aria-pressed')";
            assert_eq!(ui.text(pressed), "true");

            // System follows the scheme Windows reports to WebView2, without a reload.
            ui.click("pf-theme-system");
            page.window.set_theme(Some(Theme::Dark)).unwrap();
            ui.wait("document.documentElement.dataset.theme === 'dark'");
            ui.wait("document.querySelector('[data-shown-theme]')?.dataset.shownTheme === 'dark'");
            page.window.set_theme(Some(Theme::Light)).unwrap();
            ui.wait("document.documentElement.dataset.theme === 'light'");
            ui.wait("document.querySelector('[data-shown-theme]')?.dataset.shownTheme === 'light'");
            ui.click("pf-theme-dark");
            ui.wait("document.documentElement.dataset.theme === 'dark'");
            page.window.set_theme(Some(Theme::Light)).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(ui.text("document.documentElement.dataset.theme"), "dark");
            page.window.set_theme(None).unwrap();

            // A stored value that is not one of the choices is ignored.
            ui.eval("localStorage.setItem('apollo.prefs', '{\"v\":1,\"theme\":\"neon\",\"lang\":\"xx\"}')");
            ui.eval("location.reload()");
            std::thread::sleep(Duration::from_millis(300));
            page.loaded();
            ui.wait("document.querySelector('[data-section=\"general\"]')");
            let pressed = "document.querySelector('[data-k=\"pf-theme-system\"]').getAttribute('aria-pressed')";
            assert_eq!(ui.text(pressed), "true");
            english(&ui);

            // Narrow windows show the section list or one section, with a way back.
            go(&ui, "#/settings/runner");
            ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");
            for width in WIDTHS {
                ui.fits(width);
            }
            ui.fits(720.0);
            let list_shown =
                "getComputedStyle(document.querySelector('.listpane')).display !== 'none'";
            assert_eq!(
                ui.eval(list_shown),
                false,
                "720 CSS px shows the section only"
            );
            ui.click("set-back");
            ui.wait("location.hash === '#/settings'");
            assert_eq!(ui.eval(list_shown), true);
            ui.wait_focus("page-title");
            ui.fits(1280.0);
            assert_eq!(ui.eval(list_shown), true);
            go(&ui, "#/settings/providers");
            ui.wait("document.getElementById('app').dataset.state === 'not_found'");

            let parity = page.settle(
                "import('./js/i18n.js').then((m) => { const k = m.catalogKeys();
               return JSON.stringify([...k.en].sort()) === JSON.stringify([...k.vi].sort()); })",
            );
            assert_eq!(
                parity,
                json!({ "ok": true }),
                "EN and VI catalogs have the same keys"
            );
            page.assert_no_secret(&discovery);
        },
    );
    runtime.block_on(service.shutdown()).unwrap();
}

/// V8 through Settings, Runner: confirmation counts, Cancel and Escape, one Stop, Start on the
/// same profile, and the same project and notes afterwards.
fn settings_stop_and_start(dir: &Path) {
    let scope = notes(dir);
    let (root, runner) = bundle_runner(dir);
    let runtime = Runtime::new().unwrap();
    let (generation, run_id) = runtime.block_on(async {
        let (mut child, _) = spawn_runner(&runner, &root).unwrap();
        let observation = wait_for_attach_after_spawn(&root, &mut child, None)
            .await
            .unwrap();
        child.detach();
        let generation = observation.generation.expect("attached runner");
        let run_id = registered(&generation.client, &scope, true).await.unwrap();
        (generation, run_id)
    });
    let profile_id = generation.profile_id.to_string();
    let first_instance = generation.instance_id.to_string();
    let before = runtime.block_on(async {
        serde_json::to_value(
            generation
                .client
                .list_sources("tai-lieu")
                .await
                .unwrap()
                .data,
        )
        .unwrap()
    });
    let handle = runtime.handle().clone();
    let bridge = Bridge::new(generation).with_runner(runner);
    let dir = dir.to_path_buf();
    let window_root = root.clone();
    with_bridge(&window_root, shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        ui.wait("document.getElementById('app').dataset.state === 'ready'");
        assert_eq!(ui.text("location.hash"), "#/home");
        english(&ui);
        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");
        ui.wait(
            "!document.querySelector('[data-field=\"started\"]').textContent.includes('Loading')",
        );
        assert_eq!(field(&ui, "profile_id"), profile_id);
        assert_eq!(field(&ui, "instance"), first_instance);
        let view = page.ok("attach_get", json!({}));
        assert_eq!(
            field(&ui, "profile"),
            view["profile_root_display"].as_str().unwrap()
        );
        let home = std::env::var("USERPROFILE").unwrap();
        assert!(
            !field(&ui, "profile").contains(&home),
            "only the display form"
        );
        let state = ui.text("document.querySelector('[data-k=\"runner-state\"]').textContent");
        assert_eq!(state, "Connected", "the dot comes with text");
        observe_runner(&ui);

        // Cancel and Escape send nothing and return focus to Stop.
        ui.click("runner-stop");
        ui.wait("document.querySelector('[data-state=\"dialog\"]')");
        ui.wait_focus("dialog-cancel");
        let body = dialog_body(&ui);
        assert!(
            body.contains("1 attempt waiting for your decision keeps waiting"),
            "{body}"
        );
        assert!(!body.contains("interrupts"), "{body}");
        ui.click("dialog-cancel");
        ui.wait_focus("runner-stop");
        ui.click("runner-stop");
        ui.wait_focus("dialog-cancel");
        escape(&ui);
        ui.wait("!document.querySelector('[data-state=\"dialog\"]')");
        ui.wait_focus("runner-stop");
        assert_eq!(runner_section(&ui), "attached");
        assert_eq!(runners(&dir), 1);

        // One confirmed Stop. Start appears only after the runner exited.
        ui.click("runner-stop");
        ui.wait_focus("dialog-cancel");
        ui.click("dialog-stop");
        ui.wait_within(
            "document.querySelector('[data-runner-section=\"stopped\"]')",
            PROCESS_WAIT,
        );
        ui.wait_focus("runner-start");
        assert_eq!(
            ui.text("document.querySelector('[data-status=\"runner\"]').textContent"),
            "Apollo runner stopped."
        );
        until("the runner exit", || runners(&dir) == 0);
        assert!(!root.join("runtime").join("endpoint.json").exists());
        let seen = observed(&ui);
        assert!(seen.iter().any(|s| s.starts_with("stopping|")), "{seen:?}");
        // While stopping, Stop is disabled and Start is absent. Start is enabled once settled.
        for s in seen.iter().filter(|s| !s.starts_with("stopped|")) {
            assert!(
                s.ends_with("|no-start") && !s.contains("stop-on"),
                "{seen:?}"
            );
        }
        assert_eq!(seen.last().unwrap(), "stopped|no-stop|start", "{seen:?}");
        let disabled = "document.querySelector('[data-k=\"runner-start\"]').disabled";
        assert_eq!(ui.eval(disabled), false);
        assert_eq!(
            ui.text("document.querySelector('[data-banner]').dataset.banner"),
            "stopped"
        );
        assert!(ui.eval("!document.querySelector('[data-k=\"banner-start\"]')") == true);

        // Home keeps the last-known notes and offers Start in the banner.
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-k=\"banner-start\"]')");
        assert_eq!(ui.values(".view [data-source]", "source").len(), 2);
        for width in WIDTHS {
            ui.fits(width);
        }
        ui.fits(1180.0);

        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-k=\"runner-start\"]')");
        ui.click("runner-start");
        ui.wait_within(
            "document.querySelector('[data-runner-section=\"attached\"]')",
            PROCESS_WAIT,
        );
        ui.wait_focus("runner-stop");
        assert_eq!(
            ui.text("document.querySelector('[data-status=\"runner\"]').textContent"),
            "Apollo runner started."
        );
        assert_eq!(runners(&dir), 1);
        assert_eq!(field(&ui, "profile_id"), profile_id);
        let second_instance = field(&ui, "instance");
        assert_ne!(second_instance, first_instance);
        assert!(ui.eval("!document.querySelector('[data-banner]')") == true);

        // The same project and notes, read again from the new runner.
        go(&ui, "#/home");
        ui.wait("document.querySelectorAll('.view [data-source]').length === 2");
        let mut shown = ui.values(".view [data-source]", "source");
        shown.sort();
        let after = handle.block_on(async {
            let client = attach(&root).await.client;
            serde_json::to_value(client.list_sources("tai-lieu").await.unwrap().data).unwrap()
        });
        assert_eq!(source_ids(&after), source_ids(&before));
        assert_eq!(shown, source_ids(&after));
        let summary = page.data("run_summary_get", json!({ "run_id": run_id }));
        assert_eq!(summary["state"], "waiting_for_input");

        let target = json!({ "instance_id": second_instance });
        let stopped = page.ok_within("runner_stop", target, PROCESS_WAIT);
        assert_eq!(stopped["outcome"], "stopped", "{stopped}");
        until("the runner exit", || runners(&dir) == 0);
    });
}

/// Welcome on an empty profile offers Start once the runner is stopped.
fn settings_home_start(dir: &Path) {
    let (root, runner) = bundle_runner(dir);
    let runtime = Runtime::new().unwrap();
    let generation = runtime.block_on(async {
        let (mut child, _) = spawn_runner(&runner, &root).unwrap();
        let observation = wait_for_attach_after_spawn(&root, &mut child, None)
            .await
            .unwrap();
        child.detach();
        let generation = observation.generation.expect("attached runner");
        crate::common::choose_default_workspace_through(&generation.client).await;
        generation
    });
    let profile_id = generation.profile_id.to_string();
    let bridge = Bridge::new(generation).with_runner(runner);
    let dir = dir.to_path_buf();
    with_bridge(&root.clone(), shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        ui.wait("document.getElementById('app').dataset.state === 'empty'");
        english(&ui);
        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");
        ui.click("runner-stop");
        ui.wait_focus("dialog-cancel");
        let body = dialog_body(&ui);
        assert!(body.starts_with("No work is in progress."), "{body}");
        ui.click("dialog-stop");
        ui.wait_within(
            "document.querySelector('[data-runner-section=\"stopped\"]')",
            PROCESS_WAIT,
        );
        until("the runner exit", || runners(&dir) == 0);

        // Home offers Start on the banner, and no registration while the runner is stopped.
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-banner=\"stopped\"] [data-k=\"banner-start\"]')");
        let send = "document.querySelector('[data-k=\"send\"]').disabled";
        assert_eq!(ui.eval(send), true, "no registration while stopped");
        let shown = ui.text("document.querySelector('[data-banner]').textContent");
        assert!(shown.contains("Apollo runner is stopped."), "{shown}");
        ui.fits(720.0);
        ui.fits(1180.0);
        ui.click("banner-start");
        ui.wait_within("!document.querySelector('[data-banner]')", PROCESS_WAIT);
        ui.wait_focus("page-title");
        let attached = page.ok("attach_get", json!({}));
        assert_eq!(attached["profile_id"], profile_id.as_str());
        assert_eq!(runners(&dir), 1);

        let view = page.ok("attach_get", json!({}));
        let target = json!({ "instance_id": view["instance_id"] });
        let stopped = page.ok_within("runner_stop", target, PROCESS_WAIT);
        assert_eq!(stopped["outcome"], "stopped", "{stopped}");
        until("the runner exit", || runners(&dir) == 0);
    });
}

pub(crate) fn status(fixture: &ApiFixture, major: u32) -> Reply {
    let discovery = &fixture.discovery;
    let range = if major == 1 {
        serde_json::to_value(PROTOCOL_RANGE).unwrap()
    } else {
        json!({ "major": major, "min_minor": 0, "max_minor": 0 })
    };
    Reply::Json(
        200,
        json!({ "data": {
            "profile_id": discovery.profile_id,
            "instance_id": discovery.instance_id,
            "service_version": if major == 1 { "fixture" } else { "9.9.9-newer" },
            "protocol_range": range,
            "schema_version": DB_SCHEMA_VERSION,
            "started_at": discovery.started_at,
            "state": "ready",
        }}),
    )
}

/// Incompatible, profile error, stopped and unreachable runners, each with its typed state and a
/// way back. The fixture runner does not advertise shutdown, so Stop is not offered.
fn settings_runner_states(dir: &Path) {
    let (runtime, root, fixture, generation) = attached_to_fixture(dir);
    let profile_id = fixture.discovery.profile_id;
    // `attach_retry` keeps a live generation whose instance discovery still names, so each state
    // comes from discovery naming another fixture runner.
    let (newer, other) = runtime.block_on(async {
        let newer = ApiFixture::start(profile_id).await;
        (newer, ApiFixture::start(Uuid::new_v4()).await)
    });
    let bridge = Bridge::new(generation).with_runner(dir.join("missing.exe"));
    let endpoint = root.join("runtime").join("endpoint.json");
    with_bridge(&root.clone(), shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        ui.wait("document.getElementById('app').dataset.state === 'empty'");
        english(&ui);
        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");
        assert!(ui.eval("!!document.querySelector('[data-warning=\"no_shutdown\"]')") == true);
        assert!(ui.eval("!document.querySelector('[data-k=\"runner-stop\"]')") == true);
        ui.wait("document.querySelector('[data-field=\"started\"]').textContent !== 'Loading'");

        // Incompatible: a blocking panel with both ranges, focus on its title, and Reconnect.
        newer.reply("/v1/status", status(&newer, 2));
        write_protected_discovery(&root, &newer.discovery);
        page.ok("attach_retry", json!({}));
        ui.wait("document.getElementById('app').dataset.state === 'incompatible'");
        ui.wait_focus("page-title");
        let panel = ui.text("document.querySelector('.panel-block').textContent");
        assert!(panel.contains("This runner is not compatible"), "{panel}");
        assert!(panel.contains("protocol_major_incompatible"), "{panel}");
        // V4: the rejected runner is named by its own handshake. The last attached one was
        // `fixture` on protocol 1, and none of that is presented as the rejected runner's.
        let side = |name: &str| {
            ui.text(&format!(
                "document.querySelector('[data-sides=\"{name}\"]').textContent"
            ))
        };
        let desktop = format!(
            "{}.{}\u{2013}{}.{}",
            PROTOCOL_RANGE.major,
            PROTOCOL_RANGE.min_minor,
            PROTOCOL_RANGE.major,
            PROTOCOL_RANGE.max_minor
        );
        assert_eq!(side("desktop_range"), desktop);
        assert_eq!(side("desktop_version"), env!("CARGO_PKG_VERSION"));
        assert_eq!(side("runner_version"), "9.9.9-newer");
        assert_eq!(side("runner_range"), "2.0\u{2013}2.0");
        assert_eq!(side("runner_schema_version"), DB_SCHEMA_VERSION.to_string());
        let summary = page.ok("diagnostics_copy", json!({}));
        let summary = summary.as_str().unwrap();
        for line in [
            "runner_version: 9.9.9-newer",
            "protocol_range: 2.0-2.0",
            "protocol_negotiated: unknown",
            "instance_id: unknown",
        ] {
            assert!(summary.contains(line), "{summary}");
        }
        // The panel copies the same redacted summary, about the rejected runner only.
        ui.eval("window.__copied = null; navigator.clipboard.writeText = (text) => { window.__copied = text; return Promise.resolve(); }");
        ui.click("diagnostics-copy");
        ui.wait("document.querySelector('[data-copied=\"ok\"]')");
        ui.wait_focus("diagnostics-copy");
        let copied = ui.text("window.__copied");
        let shown = ui.text("document.querySelector('[data-k=\"support-summary\"]').textContent");
        assert_eq!(copied, shown);
        for line in [
            "runner_version: 9.9.9-newer",
            "protocol_negotiated: unknown",
            "instance_id: unknown",
            "runner_owned_by_desktop: unknown",
            "warnings: unknown",
        ] {
            assert!(copied.contains(line), "{copied}");
        }
        assert!(!copied.contains("fixture"), "{copied}");
        ui.fits(720.0);
        ui.fits(1280.0);
        // Nothing is sent to the replacement, by the page or by a command that asks to.
        let refused = json!({ "instance_id": newer.discovery.instance_id });
        page.error("runner_stop", refused);
        page.invoke("project_revoke", json!({ "project_id": "policies" }));
        let sent = newer.take_requests();
        assert!(!sent.is_empty());
        assert!(
            sent.iter().all(|r| r.starts_with("GET /v1/status")),
            "{sent:?}"
        );
        for width in WIDTHS {
            ui.fits(width);
        }
        ui.click("panel-reconnect");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(ui.state(), "incompatible");
        ui.wait_focus("panel-reconnect");
        newer.reply("/v1/status", status(&newer, 1));
        ui.click("panel-reconnect");
        ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");
        let instance = newer.discovery.instance_id.to_string();
        assert_eq!(field(&ui, "instance"), instance);

        // Profile error: discovery names another profile. Apollo never switches to it.
        write_protected_discovery(&root, &other.discovery);
        page.ok("attach_retry", json!({}));
        ui.wait("document.getElementById('app').dataset.state === 'profile_error'");
        ui.wait_focus("page-title");
        let code = ui.text("document.querySelector('.panel-block dd.mono').textContent");
        assert!(!code.is_empty() && code != "profile_error", "{code}");
        let title = ui.text("document.querySelector('[data-title]').textContent");
        assert_eq!(title, "Apollo cannot open this profile");
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        let title = ui.text("document.querySelector('[data-title]').textContent");
        assert_eq!(
            title,
            "Apollo kh\u{f4}ng m\u{1edf} \u{111}\u{1b0}\u{1ee3}c h\u{1ed3} s\u{1a1} n\u{e0}y"
        );
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'en'");
        write_protected_discovery(&root, &fixture.discovery);
        ui.click("panel-reconnect");
        ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");

        // Stopped: Start is offered. A runner that cannot start is a typed error and focus stays on Start.
        std::fs::remove_file(&endpoint).unwrap();
        page.ok("attach_retry", json!({}));
        ui.wait("document.querySelector('[data-runner-section=\"stopped\"]')");
        assert_eq!(
            ui.text("document.querySelector('[data-banner]').dataset.banner"),
            "stopped"
        );
        let banner = ui.text("document.querySelector('[data-banner]').textContent");
        assert!(banner.contains("Apollo runner is stopped."), "{banner}");
        ui.click("runner-start");
        ui.wait("document.querySelector('[data-k=\"runner-error\"]')");
        let code = ui.text("document.querySelector('[data-k=\"runner-error\"]').dataset.error");
        assert_eq!(code, "runner_start_failed");
        ui.wait_focus("runner-start");
        let state = ui.text("document.querySelector('[data-k=\"runner-state\"]').textContent");
        assert_eq!(state, "Stopped");

        // Home offers the same Start and Reconnect, and Reconnect attaches again.
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-banner] [data-k=\"banner-start\"]')");
        ui.wait("document.querySelector('[data-banner] [data-error=\"runner_start_failed\"]')");
        write_protected_discovery(&root, &fixture.discovery);
        ui.click("banner-reconnect");
        ui.wait("!document.querySelector('[data-banner]')");

        // Unreachable: discovery is present but the runner does not answer.
        newer.reply("/v1/status", Reply::Drop);
        write_protected_discovery(&root, &newer.discovery);
        page.ok("attach_retry", json!({}));
        ui.wait("document.querySelector('[data-banner]')");
        let state = page.ok("attach_get", json!({}))["state"].clone();
        assert!(state == "stale" || state == "disconnected", "{state}");
        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-banner]')");
        ui.wait("document.querySelector('[data-k=\"banner-reconnect\"]')");
        write_protected_discovery(&root, &fixture.discovery);
        ui.click("banner-reconnect");
        ui.wait("document.querySelector('[data-runner-section=\"attached\"]')");
        ui.wait("!document.querySelector('[data-banner]')");
        page.assert_no_secret(&fixture.discovery);
    });
    drop(runtime);
}

/// A Stop whose answer is lost and whose runner cannot be seen to exit. The production UI offers no
/// Start, in Settings or on Home, and Reconnect does not bring it back.
fn settings_unresolved_stop(dir: &Path) {
    let (runtime, root, fixture, _) = attached_to_fixture(dir);
    let capabilities = json!({ "data": {
        "protocol_version": { "major": 1, "minor": 0 },
        "features": { "projects": true, "run_summaries": true, "shutdown": true },
        "limits": { "max_request_bytes": 65536 },
    }});
    fixture.reply("/v1/capabilities", Reply::Json(200, capabilities));
    let none = json!({ "data": { "items": [], "has_more": false } });
    fixture.reply("/v1/run-summaries", Reply::Json(200, none));
    let held = Arc::new(Semaphore::new(0));
    let lost = Reply::Hold(held.clone(), Box::new(Reply::Drop));
    fixture.reply("/v1/service/shutdown", lost);
    let generation = runtime.block_on(attach(&root));
    let bridge = Bridge::new(generation)
        .with_stop_timeout(Duration::from_secs(2))
        .with_runner(dir.join("missing.exe"));
    with_bridge(&root.clone(), shell::context(), bridge, move |page| {
        let ui = Ui(&page);
        ui.wait("document.getElementById('app').dataset.state === 'empty'");
        english(&ui);
        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-k=\"runner-stop\"]')");
        ui.click("runner-stop");
        ui.wait("document.querySelector('[data-k=\"dialog-stop\"]:not([disabled])')");
        ui.click("dialog-stop");
        until("the Stop", || fixture.posts().len() == 1);
        // The runner stops answering before the Stop connection drops.
        fixture.reply("/v1/status", Reply::Drop);
        held.add_permits(1);

        let unresolved = "document.querySelector('[data-warning=\"shutdown_unconfirmed\"]')";
        let no_start =
            "!document.querySelector('[data-k=\"runner-start\"], [data-k=\"banner-start\"]')";
        ui.wait_within(unresolved, PROCESS_WAIT);
        assert!(ui.eval(no_start) == true);
        let refused = page.error("runner_start", json!({}));
        assert_eq!(refused["code"], "shutdown_unconfirmed", "{refused}");

        ui.click("runner-reconnect");
        std::thread::sleep(Duration::from_millis(1500));
        ui.wait(unresolved);
        assert!(ui.eval(no_start) == true);

        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-banner] [data-warning=\"shutdown_unconfirmed\"]')");
        assert!(ui.eval(no_start) == true);
        go(&ui, "#/settings/runner");
        ui.wait("document.querySelector('[data-banner]')");
        ui.wait(unresolved);
        assert!(ui.eval(no_start) == true);
        assert_eq!(fixture.posts().len(), 1, "Stop is sent once");
    });
    drop(runtime);
}
