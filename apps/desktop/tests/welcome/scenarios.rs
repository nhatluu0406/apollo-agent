use std::path::{Path, PathBuf};
use std::time::Duration;

use apollo_core::wire::{RegisterProject, RegisterSource};
use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::{start_service, RunningService};
use serde_json::json;
use tokio::runtime::Runtime;

use crate::common::native::FileDialog;
use crate::page::{attach, with_bridge, Scenario};
use crate::ui::{english, Ui};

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
    let portable = root.join("workspace");
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            // A fresh profile asks once where its documents live, before Home (documents 4.3).
            ui.wait("document.querySelector('[data-state=\"workspace_first_use\"]')");
            ui.wait("document.querySelector('[data-k=\"ws-confirm\"]')?.disabled === false");
            assert!(!portable.exists(), "the question creates nothing");
            ui.click("ws-confirm");
            // Then Home opens with no setup prompt.
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            assert!(
                portable.join(".apollo").is_dir(),
                "the confirmation created the workspace"
            );
            assert_eq!(ui.text("location.hash"), "#/home");
            assert!(ui.eval("!document.querySelector('[data-step]')") == true);
            assert_eq!(
                ui.eval("document.querySelectorAll('[data-composer=\"grant\"]').length"),
                1
            );
            ui.wait_focus("page-title");
            english(&ui);
            // The attach behind Home is the bridge's generation, the runner's own profile and instance.
            let view = page.ok("attach_get", json!({}));
            assert_eq!(view["profile_id"], ids.0.to_string());
            assert_eq!(view["instance_id"], ids.1.to_string());
            // Send stays off until there is a goal, then asks for the grant instead of submitting.
            assert_eq!(
                ui.eval("document.querySelector('[data-k=\"send\"]').disabled"),
                true
            );
            ui.eval("(() => { const g = document.querySelector('[data-k=\"goal\"]'); g.value = 'Compare the two policies'; g.dispatchEvent(new Event('input', { bubbles: true })); })()");
            ui.click("send");
            ui.wait_focus("folder-choose");
            assert_eq!(ui.step_state("notes"), "locked");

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
            // The composer returns with the goal that asked for the grant, focused.
            ui.wait("document.getElementById('app').dataset.state === 'ready'");
            ui.wait_focus("goal");
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Compare the two policies"
            );
            let mut shown = ui.values(".composer [data-source]", "source");
            shown.sort();
            assert_eq!(shown, ["new", "old"]);
            assert!(ui.eval("!document.querySelector('[data-step]')") == true);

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

            // The goal that asked for the grant is kept with both notes. Without agents a report
            // cannot be sent yet, so Send waits; choosing Compare notes sends it as it stands,
            // and the first comparison is verified on the existing service.
            ui.wait("document.querySelector('[data-k=\"workflow-reviewed_report\"]')?.getAttribute('aria-pressed') === 'true'");
            ui.wait("document.querySelector('[data-agents] [data-k=\"agents-setup\"]')");
            assert_eq!(
                ui.eval("document.querySelector('[data-k=\"send\"]').disabled"),
                true
            );
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Compare the two policies"
            );
            ui.click("workflow-comparison");
            ui.wait("document.querySelector('[data-direction]')");
            ui.click("send");
            ui.wait("location.hash.startsWith('#/chat/')");
            ui.wait_within(
                "document.querySelector('[data-section=\"outcome\"][data-verified=\"true\"]')",
                Duration::from_secs(60),
            );
            let run = ui.text("location.hash.slice('#/chat/'.length)");
            let mut attempt = ui.values("[data-attempt-source]", "attemptSource");
            attempt.sort();
            assert_eq!(attempt, ["new", "old"], "run {run}");
            ui.click("nav-home");
            ui.wait("location.hash === '#/home' && document.getElementById('app').dataset.state === 'ready'");

            // Language and theme change in place and keep focus on their buttons.
            ui.click("pref-lang");
            ui.wait("document.documentElement.lang === 'vi'");
            assert_eq!(
                ui.text("document.querySelector('[data-title]').textContent"),
                "Trang ch\u{1ee7}"
            );
            ui.wait_focus("pref-lang");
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
            assert_eq!(
                ui.values(".nav:not(.recent) a", "k"),
                [
                    "nav-home",
                    "nav-chat",
                    "nav-inbox",
                    "nav-activity",
                    "nav-files",
                    "nav-settings"
                ]
            );
            let mini =
                |ui: &Ui| ui.eval("document.getElementById('app').classList.contains('mini')");
            assert_eq!(mini(&ui), false, "1280 CSS px shows the full sidebar");
            ui.click("sidebar-toggle");
            assert_eq!(mini(&ui), true);
            ui.wait_focus("sidebar-toggle");

            // The retired Welcome route opens Home, and reload keeps the route.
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

/// A revoked project keeps its ID. The grant steps name the conflict and offer the next free ID.
fn welcome_id_in_use(dir: &Path) {
    let scope = notes(dir);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("a.md"), "# A\n").unwrap();
    let (runtime, root, service) = real_runner(dir);
    crate::common::choose_default_workspace(&service);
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
            ui.eval("(() => { const g = document.querySelector('[data-k=\"goal\"]'); g.value = 'Compare'; g.dispatchEvent(new Event('input', { bubbles: true })); })()");
            ui.click("send");
            ui.wait_focus("folder-choose");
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
