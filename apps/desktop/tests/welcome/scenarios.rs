use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use apollo_core::wire::{RegisterProject, RegisterSource};
use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::{start_service, RunningService};
use serde_json::{json, Value};
use tauri::LogicalSize;
use tokio::runtime::Runtime;

use crate::common::native::FileDialog;
use crate::page::{attach, with_bridge, Page, Scenario};

pub const ALL: &[Scenario] = &[
    ("welcome_first_project", welcome_first_project),
    ("welcome_id_in_use", welcome_id_in_use),
];

/// Folder name with Vietnamese marks, so the derived ID and the display name differ.
const FOLDER: &str = "T\u{e0}i li\u{1ec7}u";

fn notes(dir: &Path) -> PathBuf {
    let scope = dir.join(FOLDER);
    std::fs::create_dir(&scope).unwrap();
    for (name, text) in [
        ("old.md", "# Policy v1\n\nRetention: 30 days\n"),
        (
            "new.md",
            "# Ch\u{ed}nh s\u{e1}ch v2\n\nRetention: 90 days\n",
        ),
        ("table.csv", "a,b\n"),
    ] {
        std::fs::write(scope.join(name), text).unwrap();
    }
    scope
}

fn real_runner(dir: &Path) -> (Runtime, PathBuf, RunningService) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let service = runtime.block_on(start_service(&root)).unwrap();
    (runtime, root, service)
}

/// The production page, driven through its own controls.
struct Ui<'a>(&'a Page);

impl Ui<'_> {
    fn eval(&self, script: &str) -> Value {
        self.0.eval(script)
    }

    fn text(&self, script: &str) -> String {
        self.eval(script).as_str().unwrap_or_default().to_string()
    }

    fn wait(&self, condition: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.eval(&format!("!!({condition})")) != true {
            assert!(Instant::now() < deadline, "timed out: {condition}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Focus and click, as a pointer or Enter would.
    fn click(&self, key: &str) {
        let clicked = self.eval(&format!(
            "(() => {{ const e = document.querySelector('[data-k=\"{key}\"]');
               if (!e || e.disabled) return false; e.focus(); e.click(); return true; }})()"
        ));
        assert_eq!(clicked, true, "no enabled control {key}");
    }

    fn wait_focus(&self, key: &str) {
        self.wait(&format!("document.activeElement?.dataset?.k === '{key}'"));
    }

    fn state(&self) -> String {
        self.text("document.getElementById('app').dataset.state")
    }

    fn step_state(&self, step: &str) -> String {
        self.text(&format!(
            "document.querySelector('[data-step=\"{step}\"]').dataset.stepState"
        ))
    }

    fn values(&self, selector: &str, field: &str) -> Vec<String> {
        let script =
            format!("[...document.querySelectorAll('{selector}')].map((e) => e.dataset.{field})");
        serde_json::from_value(self.eval(&script)).unwrap()
    }

    /// No document-level or view-level horizontal overflow at this width in CSS px.
    fn fits(&self, width: f64) {
        let window = &self.0.window;
        window.set_size(LogicalSize::new(width, 640.0)).unwrap();
        self.wait(&format!("window.innerWidth === {width}"));
        // Let the resize listener render the collapsed or expanded sidebar.
        std::thread::sleep(Duration::from_millis(150));
        let overflow = self.eval(
            "[document.documentElement, ...document.querySelectorAll('.view, .topbar, .bare-head')]
               .filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className || e.tagName)",
        );
        assert_eq!(overflow, json!([]), "overflow at {width} CSS px");
    }
}

/// The default follows the Windows display language. The assertions below read English copy.
fn english(ui: &Ui) {
    if ui.text("document.documentElement.lang") == "vi" {
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'en'");
    }
}

fn quoted(scope: &Path, names: &[&str]) -> String {
    let quote = |name: &&str| format!("\"{}\"", scope.join(name).display());
    names.iter().map(quote).collect::<Vec<_>>().join(" ")
}

fn welcome_first_project(dir: &Path) {
    let scope = notes(dir);
    let (runtime, root, service) = real_runner(dir);
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    let ids = (generation.profile_id, generation.instance_id);
    let check = runtime.block_on(attach(&root)).client;
    let handle = runtime.handle().clone();
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            assert_eq!(ui.text("location.hash"), "#/welcome");
            assert_eq!(ui.step_state("runner"), "done");
            // The attach shown is the bridge's generation, the same profile and instance as the runner's.
            let shown = ui.text("document.querySelector('[data-attach-ids]').textContent");
            assert!(
                shown.contains(&ids.0.to_string()) && shown.contains(&ids.1.to_string()),
                "{shown}"
            );
            assert_eq!(ui.step_state("notes"), "locked");
            ui.wait_focus("page-title");
            english(&ui);

            // A cancelled dialog changes nothing and returns focus to its button.
            ui.click("folder-choose");
            FileDialog::wait().cancel();
            ui.wait("document.querySelector('[data-status=\"folder\"]')?.textContent === 'No folder chosen.'");
            ui.wait_focus("folder-choose");
            assert_eq!(ui.state(), "empty");

            ui.click("folder-choose");
            FileDialog::wait().choose(scope.to_str().unwrap());
            ui.wait(
                "document.querySelector('[data-step=\"folder\"]').dataset.stepState === 'done'",
            );
            ui.wait_focus("notes-choose");
            assert_eq!(ui.values("[data-project]", "project"), ["tai-lieu"]);
            let shown = ui.text("document.querySelector('[data-step=\"folder\"] .t').textContent");
            assert_eq!(shown, FOLDER);

            // The service refuses a file that is not Markdown. The error names its code.
            ui.click("notes-choose");
            FileDialog::wait().choose(scope.join("table.csv").to_str().unwrap());
            ui.wait("document.querySelector('[data-k=\"notes-error\"]')");
            let code = ui.text("document.querySelector('[data-k=\"notes-error\"]').dataset.error");
            assert_eq!(code, "invalid_request");
            ui.wait_focus("notes-choose");

            ui.click("notes-choose");
            FileDialog::wait().choose(&quoted(&scope, &["old.md", "new.md"]));
            ui.wait("document.querySelector('[data-step=\"notes\"]').dataset.stepState === 'done'");
            ui.wait_focus("done-continue");
            assert_eq!(ui.step_state("done"), "done");
            assert!(ui.eval("!document.querySelector('[data-k=\"notes-error\"]')") == true);
            let mut shown = ui.values("[data-step=\"notes\"] [data-source]", "source");
            shown.sort();
            assert_eq!(shown, ["new", "old"]);
            let summary =
                ui.text("document.querySelector('[data-summary=\"grants\"]').textContent");
            assert!(summary.contains("Read-only"), "{summary}");
            assert!(summary.contains("inside Apollo's data folder"), "{summary}");

            // The runner holds the same IDs.
            let (projects, sources) = handle.block_on(async {
                let projects =
                    serde_json::to_value(check.list_projects().await.unwrap().data).unwrap();
                let sources =
                    serde_json::to_value(check.list_sources("tai-lieu").await.unwrap().data)
                        .unwrap();
                (projects, sources)
            });
            assert_eq!(
                projects["projects"].as_array().unwrap().len(),
                1,
                "{projects}"
            );
            assert_eq!(projects["projects"][0]["project_id"], "tai-lieu");
            let mut ids: Vec<&str> = sources["sources"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["source_id"].as_str().unwrap())
                .collect();
            ids.sort_unstable();
            assert_eq!(ids, ["new", "old"]);
            assert!(sources["sources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["grant_active"] == true));

            // Language and theme change in place and keep focus on their buttons.
            ui.click("pref-lang");
            ui.wait("document.documentElement.lang === 'vi'");
            assert_eq!(
                ui.text("document.querySelector('[data-title]').textContent"),
                "Thi\u{1ebf}t l\u{1ead}p Apollo"
            );
            ui.wait_focus("pref-lang");
            // Status lines written before the switch follow the new language too.
            let status = ui.text("document.querySelector('[data-status=\"notes\"]').textContent");
            assert_eq!(status, "\u{110}\u{e3} s\u{1eb5}n s\u{e0}ng 2 ghi ch\u{fa}.");
            let theme = |ui: &Ui| ui.text("document.documentElement.dataset.theme");
            ui.click("pref-theme");
            ui.wait_focus("pref-theme");
            assert_eq!(theme(&ui), "light");
            ui.click("pref-theme");
            assert_eq!(theme(&ui), "dark");
            for width in [720.0, 1024.0, 1180.0, 1280.0] {
                ui.fits(width);
            }
            ui.click("pref-lang");
            ui.wait("document.documentElement.lang === 'en'");

            ui.click("done-continue");
            ui.wait("location.hash === '#/home' && document.getElementById('app').dataset.state === 'ready'");
            ui.wait_focus("page-title");
            assert_eq!(ui.values(".view [data-source]", "source").len(), 2);
            assert_eq!(ui.values(".nav a", "k"), ["nav-home"]);
            for width in [720.0, 1024.0, 1180.0, 1280.0] {
                ui.fits(width);
            }
            let mini =
                |ui: &Ui| ui.eval("document.getElementById('app').classList.contains('mini')");
            assert_eq!(mini(&ui), false, "1280 CSS px shows the full sidebar");
            ui.click("sidebar-toggle");
            assert_eq!(mini(&ui), true);
            ui.wait_focus("sidebar-toggle");

            // Welcome is never shown over valid state, and reload keeps the route.
            ui.eval("location.hash = '#/welcome'");
            ui.wait("location.hash === '#/home'");
            ui.eval("location.reload()");
            std::thread::sleep(Duration::from_millis(300));
            page.loaded();
            ui.wait("document.getElementById('app').dataset.state === 'ready'");
            assert_eq!(ui.text("location.hash"), "#/home");
            ui.eval("location.hash = '#/runs/unknown'");
            ui.wait("document.getElementById('app').dataset.state === 'not_found'");
            ui.wait_focus("page-title");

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

/// A revoked project keeps its ID. Welcome names the conflict and offers the next free ID.
fn welcome_id_in_use(dir: &Path) {
    let scope = notes(dir);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("a.md"), "# A\n").unwrap();
    let (runtime, root, service) = real_runner(dir);
    let generation = runtime.block_on(attach(&root));
    runtime.block_on(async {
        let client = &generation.client;
        let project = RegisterProject {
            project_id: "tai-lieu".into(),
            scope_root: elsewhere.to_str().unwrap().into(),
            grant_read: true,
        };
        client.register_project("test:p", &project).await.unwrap();
        let source = RegisterSource {
            source_id: "a".into(),
            path: elsewhere.join("a.md").to_str().unwrap().into(),
            grant_read: true,
        };
        client
            .register_source("tai-lieu", "test:a", &source)
            .await
            .unwrap();
        client.revoke_project("tai-lieu").await.unwrap();
    });
    let check = runtime.block_on(attach(&root)).client;
    let handle = runtime.handle().clone();
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            english(&ui);
            ui.click("folder-choose");
            FileDialog::wait().choose(scope.to_str().unwrap());
            ui.wait("document.querySelector('[data-k=\"folder-error\"]')");
            let code = ui.text("document.querySelector('[data-k=\"folder-error\"]').dataset.error");
            assert_eq!(code, "already_exists");
            ui.wait_focus("folder-retry");
            let offer = ui.text("document.querySelector('[data-k=\"folder-retry\"]').textContent");
            assert_eq!(offer, "Use ID tai-lieu-2");
            assert_eq!(ui.state(), "empty", "nothing was registered");

            ui.click("folder-retry");
            ui.wait(
                "document.querySelector('[data-step=\"folder\"]').dataset.stepState === 'done'",
            );
            ui.wait_focus("notes-choose");
            assert_eq!(ui.values("[data-project]", "project"), ["tai-lieu-2"]);
            let projects = handle.block_on(async {
                serde_json::to_value(check.list_projects().await.unwrap().data).unwrap()
            });
            let ids: Vec<&str> = projects["projects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["project_id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, ["tai-lieu-2"]);
        },
    );
    runtime.block_on(service.shutdown()).unwrap();
}
