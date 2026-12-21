use std::path::Path;

use apollo_desktop::{shell, Bridge};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::common::api_fixture::{ApiFixture, Reply};
use crate::page::{attached_to_fixture, with_bridge, Scenario};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("fixture_welcome_empty", fixture_welcome_empty),
    ("fixture_home_ready", fixture_home_ready),
    ("fixture_home_recent", fixture_home_recent),
    ("fixture_summaries_error", fixture_summaries_error),
    ("fixture_shell_nav", fixture_shell_nav),
];

/// Test-only marker. `scripts/frontend_verify.py` requires that it never appears in the shipped UI
/// or in `apollo.exe`.
pub const SENTINEL: &str = "apollo-fixture-scene-sentinel";

const PROJECT: &str = "fixture-notes";
const STAMP: &str = "2026-01-02T03:04:05Z";

fn project_with_source(fixture: &ApiFixture) {
    let project = json!({
        "project_id": PROJECT,
        "scope_root": "C:\\fixture\\notes",
        "grant_active": true,
        "created_at": STAMP,
        "updated_at": STAMP,
    });
    let source = json!({
        "project_id": PROJECT,
        "source_id": "policy",
        "path": "C:\\fixture\\notes\\policy.md",
        "grant_active": true,
        "registration_rev": 1,
        "created_at": STAMP,
        "updated_at": STAMP,
    });
    let projects = json!({ "data": { "projects": [project] } });
    fixture.reply("/v1/projects", Reply::Json(200, projects));
    let sources = json!({ "data": { "project_id": PROJECT, "sources": [source] } });
    let path = format!("/v1/projects/{PROJECT}/sources");
    fixture.reply(&path, Reply::Json(200, sources));
}

fn summaries(fixture: &ApiFixture, items: Value) {
    let page = json!({ "data": { "items": items, "has_more": false } });
    fixture.reply("/v1/run-summaries", Reply::Json(200, page));
}

fn settled_run(run_id: Uuid) -> Value {
    json!({
        "run_id": run_id,
        "task_id": Uuid::new_v4(),
        "attempt_number": 1,
        "state": "succeeded",
        "cancel_requested": false,
        "reconciliation_required": false,
        "admitted_at": STAMP,
        "settled_at": STAMP,
        "checks": [],
        "evidence": [],
        "goal": format!("Compare retention policy ({SENTINEL})"),
        "project_id": PROJECT,
        "submitted_source_ids": ["policy"],
    })
}

pub const WIDTHS: [f64; 4] = [720.0, 1024.0, 1180.0, 1280.0];

/// Show `lang` and `theme` through the page's own controls.
fn show(ui: &Ui, lang: &str, theme: &str) {
    for _ in 0..2 {
        if ui.text("document.documentElement.lang") != lang {
            ui.click("pref-lang");
            ui.wait(&format!("document.documentElement.lang === '{lang}'"));
        }
    }
    for _ in 0..3 {
        if ui.text("document.documentElement.dataset.theme") != theme {
            ui.click("pref-theme");
        }
    }
    ui.wait(&format!("document.documentElement.dataset.theme === '{theme}'"));
}

/// The screen in EN/VI, Light/Dark and at 720/1024/1180/1280 CSS px: no overflow in any of the 16
/// cells, and a PNG per cell when `APOLLO_FRONTEND_CAPTURES` names a folder. The page ends in
/// English with the theme it had.
fn matrix(ui: &Ui, name: &str) {
    let folder = std::env::var_os("APOLLO_FRONTEND_CAPTURES").map(std::path::PathBuf::from);
    if let Some(folder) = &folder {
        std::fs::create_dir_all(folder).unwrap();
    }
    let was = ui.text("document.documentElement.dataset.theme");
    for lang in ["en", "vi"] {
        for theme in ["light", "dark"] {
            show(ui, lang, theme);
            for width in WIDTHS {
                ui.fits(width);
                if let Some(folder) = &folder {
                    ui.0.window.set_size(tauri::LogicalSize::new(width, 760.0)).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    let png = crate::cdp::screenshot(&ui.0.window);
                    std::fs::write(folder.join(format!("{name}-{width}-{theme}-{lang}.png")), png).unwrap();
                }
            }
        }
    }
    show(ui, "en", &was);
}

/// Open the shipping renderer on the prepared fixture and run `scene` against it.
fn scene(dir: &Path, prepare: impl FnOnce(&ApiFixture), scene: impl FnOnce(&Ui) + Send + 'static) {
    let (runtime, root, fixture, generation) = attached_to_fixture(dir);
    prepare(&fixture);
    let discovery = fixture.discovery.clone();
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            scene(&ui);
            page.assert_no_secret(&discovery);
        },
    );
    drop(runtime);
}

/// No project: the attached runner leads to Welcome with the next step unlocked.
fn fixture_welcome_empty(dir: &Path) {
    scene(
        dir,
        |_| {},
        |ui| {
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            english(ui);
            assert_eq!(ui.text("location.hash"), "#/welcome");
            assert_eq!(ui.step_state("runner"), "done");
            assert_eq!(ui.step_state("folder"), "todo");
        },
    );
}

/// A project with a granted note: Home with all three sections empty.
fn fixture_home_ready(dir: &Path) {
    scene(
        dir,
        |fixture| {
            project_with_source(fixture);
            summaries(fixture, json!([]));
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelector('[data-state=\"ready\"]')");
            for section in ["inbox", "running", "recent"] {
                ui.wait(&format!(
                    "document.querySelector('[data-empty=\"{section}\"]')"
                ));
            }
            ui.fits(720.0);
        },
    );
}

/// A settled attempt is listed with its goal and links to its exact attempt route.
fn fixture_home_recent(dir: &Path) {
    let run_id = Uuid::new_v4();
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            summaries(fixture, json!([settled_run(run_id)]));
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            let row = format!(
                "document.querySelector('[data-section=\"recent\"] [data-run=\"{run_id}\"]')"
            );
            ui.wait(&row);
            let text = ui.text(&format!("{row}.textContent"));
            assert!(text.contains("Compare retention policy"), "{text}");
            let href = ui.text(&format!("{row}.getAttribute('href')"));
            assert_eq!(href, format!("#/chat/{run_id}"));
            matrix(ui, "home-recent");
        },
    );
}

/// A failed summaries read is shown per section, with Home still usable.
fn fixture_summaries_error(dir: &Path) {
    scene(
        dir,
        |fixture| {
            project_with_source(fixture);
            let error = json!({ "error": {
                "code": "internal",
                "message": "fixture failure",
                "details": {},
            }});
            fixture.reply("/v1/run-summaries", Reply::Json(500, error));
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelector('[data-k=\"summaries-error-recent\"]')");
            assert!(ui.eval("!!document.querySelector('[data-state=\"ready\"]')") == true);
        },
    );
}

/// The shell lists only delivered destinations under one group. Alt+digit reaches the visible
/// ones in sidebar order and nothing beyond them. Ctrl+N opens the composer.
fn fixture_shell_nav(dir: &Path) {
    let run_id = Uuid::new_v4();
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            let mut run = settled_run(run_id);
            run["state"] = json!("running");
            run["settled_at"] = Value::Null;
            summaries(fixture, json!([run]));
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            matrix(ui, "home-running");
            let ids = "[...document.querySelectorAll('.side-scroll .nav a')].map((a) => a.dataset.k).join()";
            assert_eq!(ui.text(ids), "nav-home,nav-chat,nav-inbox,nav-history");
            assert_eq!(ui.text("document.querySelector('.side-scroll .nav-h').textContent"), "Work");
            assert_eq!(ui.text("document.querySelector('[data-k=\"nav-new\"]').getAttribute('href')"), "#/chat");
            // The running attempt marks Chat.
            ui.wait("document.querySelector('[data-k=\"nav-chat\"] .badge')");
            let key = |key: &str, mods: &str| {
                ui.eval(&format!(
                    "document.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', {mods}, bubbles: true, cancelable: true }})), true"
                ));
            };
            key("3", "altKey: true");
            ui.wait("location.hash === '#/inbox'");
            key("4", "altKey: true");
            ui.wait("location.hash === '#/history'");
            // No fifth destination: the key does nothing.
            key("5", "altKey: true");
            key("9", "altKey: true");
            assert_eq!(ui.text("location.hash"), "#/history");
            key("2", "altKey: true");
            ui.wait(&format!("location.hash === '#/chat/{run_id}'"));
            key("n", "ctrlKey: true");
            ui.wait("location.hash === '#/chat'");
            key("1", "altKey: true");
            ui.wait("location.hash === '#/home'");
        },
    );
}
