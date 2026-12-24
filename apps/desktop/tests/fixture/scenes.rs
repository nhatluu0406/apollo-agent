use std::path::Path;

use apollo_desktop::{shell, Bridge};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::common::api_fixture::{ApiFixture, Reply};
use crate::page::{attached_to_fixture_with, with_bridge, Scenario};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("fixture_home_no_project", fixture_home_no_project),
    ("fixture_home_ready", fixture_home_ready),
    ("fixture_home_recent", fixture_home_recent),
    ("fixture_summaries_error", fixture_summaries_error),
    ("fixture_shell_nav", fixture_shell_nav),
    ("fixture_shell_recent", fixture_shell_recent),
    ("fixture_shell_rail", fixture_shell_rail),
    ("fixture_attempt_result", fixture_attempt_result),
    ("fixture_inbox_activity", fixture_inbox_activity),
    ("fixture_settings_palette", fixture_settings_palette),
    ("fixture_panel_tabs", fixture_panel_tabs),
    ("fixture_panel_revoked", fixture_panel_revoked),
    ("fixture_workspace_first_use", workspace::first_use),
    (
        "fixture_workspace_first_use_portable",
        workspace::first_use_portable,
    ),
    (
        "fixture_workspace_existing_profile",
        workspace::existing_profile,
    ),
    (
        "fixture_workspace_recovery_missing",
        workspace::recovery_missing,
    ),
    (
        "fixture_workspace_recovery_start_new",
        workspace::recovery_start_new,
    ),
    ("fixture_workspace_rejections", workspace::rejections),
    ("fixture_workspace_acl_unsafe", workspace::acl_unsafe_status),
    (
        "fixture_workspace_relocate_cancel",
        workspace::relocate_cancel,
    ),
    (
        "fixture_workspace_abandoned",
        workspace::operation_abandoned,
    ),
    ("fixture_workspace_busy", workspace::busy),
    ("fixture_workspace_backup", workspace::backup),
    ("fixture_profile_backup", workspace::profile_backup),
    ("fixture_report_composer", workspace::report::composer),
    ("fixture_report_unavailable", workspace::report::unavailable),
    ("fixture_report_states", workspace::report::states),
    (
        "fixture_report_revoked_final",
        workspace::report::revoked_final,
    ),
    ("fixture_workspace_restore", workspace::restore),
    ("fixture_workspace_unknown_send", workspace::unknown_send),
    ("fixture_workspace_unsupported", workspace::unsupported),
    ("fixture_project_picker", workspace::project_picker),
    ("fixture_files_overview", workspace::files::overview),
    ("fixture_files_explorer_big", workspace::files::explorer_big),
    ("fixture_files_revisions", workspace::files::revisions),
    ("fixture_files_link_states", workspace::files::link_states),
    ("fixture_files_conflict", workspace::files::conflict),
    ("fixture_files_denied", workspace::files::denied),
    ("fixture_files_trash", workspace::files::trash),
    ("fixture_files_gate", workspace::files::gate),
    ("fixture_files_unsupported", workspace::files::unsupported),
    ("fixture_space_production_absent", space::production_absent),
    ("fixture_space_knowledge", space::knowledge),
    ("fixture_space_graphs", space::graphs),
    ("fixture_space_agents", space::agents),
    (
        "fixture_space_usage_notifications",
        space::usage_notifications,
    ),
    ("fixture_space_states", space::states),
    ("fixture_space_schedules", space::schedules),
    ("fixture_space_skills_mcp", space::skills_mcp),
    ("fixture_space_labs", space::labs),
    (
        "fixture_space_documents_settings",
        space::documents_settings,
    ),
    ("fixture_space_states_later", space::states_later),
    ("fixture_space_entry_exit", space::entry_exit),
    ("fixture_space_alt_digits", space::alt_digits),
    ("fixture_space_maximized", space::maximized),
    ("fixture_space_wide", space::wide),
];

// Only `native_review_host` registers this scene; `native_fixture` compiles it unused.
#[allow(dead_code)]
#[path = "review.rs"]
pub mod review;
#[path = "space.rs"]
mod space;
#[path = "workspace.rs"]
mod workspace;

/// Test-only marker. `scripts/frontend_verify.py` requires that it never appears in the shipped UI
/// or in `apollo.exe`.
pub const SENTINEL: &str = "apollo-fixture-scene-sentinel";

const PROJECT: &str = "fixture-notes";
const STAMP: &str = "2026-01-02T03:04:05Z";

pub(crate) fn project_with_source(fixture: &ApiFixture) {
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

const INBOX: &str = "/v1/run-summaries?pending_decisions=true&limit=20";
const RUNNING: &str = "/v1/run-summaries?state=queued,running,verifying&limit=20";
const RECENT: &str = "/v1/run-summaries?terminal_only=true&limit=5";
const ACTIVE: &str = "/v1/run-summaries?state=queued,running,waiting_for_input,verifying&limit=1";

/// Each Home surface answers its own query, as the service does: the waiting attempt under Needs
/// you, the running one under Running and the settled one under Recent results.
pub(crate) fn surfaces(
    fixture: &ApiFixture,
    inbox: Vec<Value>,
    running: Vec<Value>,
    recent: Vec<Value>,
) {
    let first = running.first().or(inbox.first()).cloned();
    for (path, items) in [(INBOX, inbox), (RUNNING, running), (RECENT, recent)] {
        summaries_at(fixture, path, json!(items));
    }
    summaries_at(
        fixture,
        ACTIVE,
        json!(first.into_iter().collect::<Vec<_>>()),
    );
    summaries_at(fixture, "/v1/run-summaries", json!([]));
}

fn summaries_at(fixture: &ApiFixture, path: &str, items: Value) {
    let page = json!({ "data": { "items": items, "has_more": false } });
    fixture.reply(path, Reply::Json(200, page));
}

fn run_in(state: &str, goal: &str, admitted: &str) -> Value {
    let mut run = settled_run(Uuid::new_v4());
    run["state"] = json!(state);
    run["goal"] = json!(goal);
    run["admitted_at"] = json!(admitted);
    if state != "succeeded" {
        run.as_object_mut().unwrap().remove("settled_at");
    }
    if state == "waiting_for_input" {
        run["pending_decision"] = json!({
            "decision_id": Uuid::new_v4(),
            "kind": "source_choice",
            "option_ids": ["policy"],
            "expires_at": "2026-01-02T04:04:05Z",
        });
    }
    run
}

pub(crate) fn settled_run(run_id: Uuid) -> Value {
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
    ui.wait(&format!(
        "document.documentElement.dataset.theme === '{theme}'"
    ));
}

/// The screen in EN/VI, Light/Dark and at 720/1024/1180/1280 CSS px: no overflow in any of the 16
/// cells, and a PNG per cell when `APOLLO_FRONTEND_CAPTURES` names a folder. The page ends in
/// English with the theme it had.
fn matrix(ui: &Ui, name: &str) {
    matrix_in(ui, name, true);
}

/// `framed` is false for a page without the sidebar, such as the first-use confirmation.
fn matrix_in(ui: &Ui, name: &str, framed: bool) {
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
                if framed {
                    activity_entry(ui, lang);
                }
                if let Some(folder) = &folder {
                    ui.0.window
                        .set_size(tauri::LogicalSize::new(width, 760.0))
                        .unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    write_cell(ui, folder, name, width, theme, lang);
                }
            }
        }
    }
    show(ui, "en", &was);
}

/// One capture cell: the PNG and, beside it, the measurements of the same page state.
pub(crate) fn write_cell(
    ui: &Ui,
    folder: &std::path::Path,
    name: &str,
    width: f64,
    theme: &str,
    lang: &str,
) {
    let stem = format!("{name}-{width}-{theme}-{lang}");
    let png = crate::cdp::screenshot(&ui.0.window);
    std::fs::write(folder.join(format!("{stem}.png")), png).unwrap();
    let metrics = ui.cell_metrics();
    std::fs::write(
        folder.join(format!("{stem}.json")),
        serde_json::to_vec_pretty(&metrics).unwrap(),
    )
    .unwrap();
}

/// The Activity entry in every cell: the pulse icon, the localized name, and a visible label only in
/// the wide sidebar (the rail keeps the name for assistive technology and the tooltip).
fn activity_entry(ui: &Ui, lang: &str) {
    let name = if lang == "vi" {
        "Hoạt động"
    } else {
        "Activity"
    };
    let entry = "document.querySelector('.side-scroll [data-k=\"nav-activity\"]')";
    assert_eq!(
        ui.text(&format!("{entry}.getAttribute('href')")),
        "#/activity"
    );
    assert_eq!(
        ui.text(&format!(
            "{entry}.querySelector('use').getAttribute('href')"
        )),
        "#i-pulse"
    );
    assert_eq!(ui.text(&format!("{entry}.getAttribute('title')")), name);
    assert_eq!(
        ui.eval(&format!(
            "{entry}.querySelector('svg').getBoundingClientRect().width > 0"
        )),
        true
    );
    let mini = ui.eval("document.querySelector('.app').classList.contains('mini')") == true;
    let shown = ui.eval(&format!(
        "{entry}.querySelector('.label').getBoundingClientRect().width > 0"
    )) == true;
    assert_eq!(shown, !mini, "label {lang}");
    if !mini {
        assert_eq!(
            ui.text(&format!("{entry}.querySelector('.label').textContent")),
            name
        );
    }
}

/// Open the shipping renderer on the prepared fixture and run `scene` against it.
fn scene(dir: &Path, prepare: impl FnOnce(&ApiFixture), scene: impl FnOnce(&Ui) + Send + 'static) {
    scene_with(dir, |_| {}, prepare, scene);
}

/// As `scene`, with `before` run before the runner attaches, for the features it advertises.
fn scene_with(
    dir: &Path,
    before: impl FnOnce(&ApiFixture),
    prepare: impl FnOnce(&ApiFixture),
    scene: impl FnOnce(&Ui) + Send + 'static,
) {
    let (runtime, root, fixture, generation) = attached_to_fixture_with(dir, before);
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

/// No project: Home opens with no setup prompt. A goal's Send asks for the folder, with focus on
/// the folder button, and the draft stays in its field.
fn fixture_home_no_project(dir: &Path) {
    scene(
        dir,
        |fixture| surfaces(fixture, vec![], vec![], vec![]),
        |ui| {
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            english(ui);
            assert_eq!(ui.text("location.hash"), "#/home");
            assert_eq!(ui.eval("!!document.querySelector('[data-step]')"), false);
            assert_eq!(
                ui.eval("document.querySelector('[data-k=\"send\"]').disabled"),
                true
            );
            ui.eval("(() => { const g = document.querySelector('[data-k=\"goal\"]'); g.value = 'First goal'; g.dispatchEvent(new Event('input', { bubbles: true })); })()");
            ui.click("send");
            ui.wait_focus("folder-choose");
            assert_eq!(ui.step_state("folder"), "todo");
            assert_eq!(ui.step_state("notes"), "locked");
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "First goal"
            );
            // The retired Welcome route opens Home.
            ui.eval("location.hash = '#/welcome', true");
            ui.wait("location.hash === '#/home'");
            matrix(ui, "home-no-project");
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
            // D2.9: the line under the title counts what the two reads returned.
            assert_eq!(
                ui.text("document.querySelector('[data-home-summary]').textContent"),
                "0 need you · 0 running"
            );
            ui.click("pref-lang");
            ui.wait("document.documentElement.lang === 'vi'");
            assert_eq!(
                ui.text("document.querySelector('[data-home-summary]').textContent"),
                "0 cần bạn · 0 đang chạy"
            );
            english(ui);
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
            surfaces(fixture, vec![], vec![], vec![settled_run(run_id)]);
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            // The other surfaces answer their own queries: only Recent results lists it.
            ui.wait("document.querySelector('[data-section=\"recent\"] [data-run]')");
            assert_eq!(
                ui.eval("document.querySelectorAll('[data-section] [data-run]').length"),
                1
            );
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

/// D2.9: the rail closes and reopens by pointer and by Ctrl+B with focus kept on the toggle, Recent
/// appears only while the sidebar is open, and a window narrowed to the compact width shows the rail
/// even when the owner had opened the sidebar, because the toggle is not offered there.
fn fixture_shell_rail(dir: &Path) {
    let settled = run_in("succeeded", "Settled goal", "2026-01-02T03:04:05Z");
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![settled.clone()]);
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            let side = "Math.round(document.querySelector('.side').getBoundingClientRect().width)";
            let toggle = "document.querySelector('[data-k=\"sidebar-toggle\"]').getAttribute('aria-expanded')";
            let recent = "getComputedStyle(document.querySelector('.nav.recent')).display";
            let focus = "document.activeElement?.dataset?.k";
            ui.wait("document.querySelector('[data-section=\"recent\"] [data-run]')");
            ui.fits(1280.0);
            assert_eq!(ui.eval(side), 236);
            assert_eq!(ui.text(toggle), "true");
            assert_ne!(ui.text(recent), "none");
            // Pointer: close, then reopen. The toggle keeps focus through both renders.
            ui.click("sidebar-toggle");
            ui.wait("document.querySelector('.app.mini')");
            assert_eq!(ui.eval(side), 60);
            assert_eq!(ui.text(toggle), "false");
            assert_eq!(ui.text(recent), "none");
            assert_eq!(ui.text(focus), "sidebar-toggle");
            ui.click("sidebar-toggle");
            ui.wait("!document.querySelector('.app.mini')");
            assert_eq!(ui.eval(side), 236);
            assert_eq!(ui.text(toggle), "true");
            assert_ne!(ui.text(recent), "none");
            assert_eq!(ui.text(focus), "sidebar-toggle");
            // Keyboard: Ctrl+B does the same.
            let ctrl_b = "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', ctrlKey: true, bubbles: true, cancelable: true })), true";
            ui.eval(ctrl_b);
            ui.wait("document.querySelector('.app.mini')");
            ui.eval(ctrl_b);
            ui.wait("!document.querySelector('.app.mini')");
            assert_eq!(ui.eval(side), 236);
            // The owner opened the sidebar. At the compact width the rail is shown and the toggle is
            // not offered, so the page is never squeezed beside a sidebar it cannot close.
            ui.fits(720.0);
            ui.wait("document.querySelector('.app.mini')");
            assert_eq!(ui.eval(side), 60);
            assert_eq!(
                ui.text("getComputedStyle(document.querySelector('[data-k=\"sidebar-toggle\"]')).display"),
                "none"
            );
            assert_eq!(ui.text(recent), "none");
            // Back to a wide window: the owner's choice returns.
            ui.fits(1280.0);
            ui.wait("!document.querySelector('.app.mini')");
            assert_eq!(ui.eval(side), 236);
            // The owner closes it, then Ctrl+B at the compact width has no toggle to act on, so it
            // must not rewrite the stored choice.
            ui.eval(ctrl_b);
            ui.wait("document.querySelector('.app.mini')");
            ui.fits(720.0);
            ui.eval(ctrl_b);
            ui.fits(1280.0);
            ui.wait("document.querySelector('.app.mini')");
            assert_eq!(ui.eval(side), 60);
        },
    );
}

/// The shell lists only delivered destinations under one group. Alt+digit reaches the visible
/// ones in sidebar order and nothing beyond them. Ctrl+N focuses the composer.
fn fixture_shell_nav(dir: &Path) {
    let (waiting, running, settled) = (
        run_in("waiting_for_input", "Waiting goal", "2026-01-02T03:04:07Z"),
        run_in("running", "Running goal", "2026-01-02T03:04:06Z"),
        run_in("succeeded", "Settled goal", "2026-01-02T03:04:05Z"),
    );
    let running_id = running["run_id"].as_str().unwrap().to_string();
    let waiting_id = waiting["run_id"].as_str().unwrap().to_string();
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![waiting], vec![running], vec![settled]);
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelector('[data-section=\"recent\"] [data-run]')");
            // Placement: each attempt appears only under its own surface.
            for (section, goal) in [
                ("inbox", "Waiting goal"),
                ("running", "Running goal"),
                ("recent", "Settled goal"),
            ] {
                let rows = format!(
                    "[...document.querySelectorAll('[data-section=\"{section}\"] .run-row .t')].map((e) => e.textContent).join()"
                );
                assert_eq!(ui.text(&rows), goal, "{section}");
            }
            matrix(ui, "home-running");
            let ids = "[...document.querySelectorAll('.side-scroll .nav:not(.recent) a')].map((a) => a.dataset.k).join()";
            assert_eq!(ui.text(ids), "nav-home,nav-chat,nav-inbox,nav-activity");
            assert_eq!(
                ui.text("document.querySelector('.side-scroll .nav-h').textContent"),
                "Work"
            );
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"nav-new\"]').getAttribute('href')"),
                "#/chat"
            );
            // Recent: newest first, exact run routes, apart from the numbered destinations.
            let recent = "[...document.querySelectorAll('.nav.recent a')].map((a) => a.textContent.split(' (')[0] + '=' + a.getAttribute('href')).join()";
            assert_eq!(
                ui.text(recent),
                format!(
                    "Waiting goal=#/chat/{waiting_id},Running goal=#/chat/{running_id},Settled goal=#/chat/{}",
                    ui.text("document.querySelector('[data-section=\"recent\"] [data-run]').dataset.run")
                )
            );
            // Compact rail: every control keeps a name, and Recent steps aside.
            ui.fits(720.0);
            let unnamed = "[...document.querySelectorAll('.side a, .topbar button')].filter((e) => !(e.getAttribute('aria-label') || e.getAttribute('title') || (e.offsetParent && e.innerText.trim()))).map((e) => e.dataset.k)";
            assert_eq!(ui.eval(unnamed), json!([]));
            assert_eq!(
                ui.eval("getComputedStyle(document.querySelector('.nav.recent')).display"),
                "none"
            );
            // The icon-only search control is named by its hidden text, not only by a tooltip.
            assert_eq!(
                ui.text(
                    "document.querySelector('[data-k=\"palette-open\"] .search-text').textContent"
                ),
                "Search or run a command"
            );
            assert_eq!(ui.eval("document.querySelector('[data-k=\"palette-open\"]').getBoundingClientRect().width >= 24"), true);
            ui.fits(1280.0);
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
            ui.wait("location.hash === '#/activity'");
            // No fifth destination: the key does nothing.
            key("5", "altKey: true");
            key("9", "altKey: true");
            assert_eq!(ui.text("location.hash"), "#/activity");
            key("2", "altKey: true");
            ui.wait(&format!("location.hash === '#/chat/{running_id}'"));
            // Ctrl+N: the composer, focused, with its draft intact.
            key("1", "altKey: true");
            ui.wait("location.hash === '#/home'");
            ui.eval("(() => { const g = document.querySelector('[data-k=\"goal\"]'); g.value = 'draft kept'; g.dispatchEvent(new Event('input', { bubbles: true })); })()");
            key("n", "ctrlKey: true");
            ui.wait("location.hash === '#/chat'");
            ui.wait_focus("goal");
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "draft kept"
            );
            key("n", "ctrlKey: true");
            ui.wait_focus("goal");
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "draft kept"
            );
        },
    );
}

/// An empty Home leaves no Recent group. A revoked label keeps the route but names no goal, and
/// keyboard focus stays on the row through a refresh.
fn fixture_shell_recent(dir: &Path) {
    // More than six distinct attempts across the surfaces: Recent keeps the newest six.
    let many = |state: &str, n: usize, day: usize| -> Vec<Value> {
        (0..n)
            .map(|i| {
                run_in(
                    state,
                    &format!("{state} {i}"),
                    &format!("2026-01-0{}T03:04:05Z", day + i),
                )
            })
            .collect()
    };
    let (waiting, running, settled) = (
        many("waiting_for_input", 3, 1),
        many("running", 3, 4),
        many("succeeded", 3, 7),
    );
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, waiting, running, settled);
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelectorAll('.nav.recent a').length > 0");
            std::thread::sleep(std::time::Duration::from_millis(400));
            assert_eq!(
                ui.eval("document.querySelectorAll('.nav.recent a').length"),
                6
            );
            // Newest first: the settled attempts admitted last.
            assert!(ui
                .text("document.querySelector('.nav.recent a').textContent")
                .starts_with("succeeded 2"));
        },
    );
    let mut hidden = run_in("succeeded", "Secret goal", "2026-01-02T03:04:05Z");
    hidden.as_object_mut().unwrap().remove("goal");
    let hidden_id = hidden["run_id"].as_str().unwrap().to_string();
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![]);
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelector('[data-empty=\"recent\"]')");
            assert_eq!(
                ui.eval("!!document.querySelector('.nav.recent, .recent-h')"),
                false
            );
        },
    );
    let shared: std::sync::Arc<std::sync::Mutex<Option<ApiFixture>>> = Default::default();
    let keep = shared.clone();
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![hidden]);
            *keep.lock().unwrap() = Some(fixture.clone());
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            // Expand past the compact rail threshold (1180 CSS px) so `.nav.recent` is visible and
            // focusable even on narrower hosts (e.g. 1024x768 CI displays).
            ui.fits(1280.0);
            let row = format!("document.querySelector('.nav.recent [data-run=\"{hidden_id}\"]')");
            ui.wait(&row);
            ui.wait("getComputedStyle(document.querySelector('.nav.recent')).display !== 'none'");
            assert_eq!(
                ui.eval(&format!("{row}.textContent.includes('Secret')")),
                false
            );
            assert!(ui
                .text(&format!("{row}.textContent"))
                .contains("Goal hidden"));
            // Acquire DOM focus on the visible row before triggering the window focus refresh.
            ui.eval(&format!(
                "window.__recentBefore = {row}; {row}.focus(); true"
            ));
            let expected_key = format!("recent-{hidden_id}");
            assert_eq!(
                ui.text("document.activeElement?.dataset?.k ?? ''"),
                expected_key,
                "row must acquire DOM focus before refresh"
            );
            // Mutate the source revision so the quiet focus refresh observes a state change and
            // performs a full DOM render while keeping the hidden-goal row in Recent.
            let fixture = shared.lock().unwrap().clone().unwrap();
            let refreshed_sources = json!({ "data": {
                "project_id": PROJECT,
                "sources": [{
                    "project_id": PROJECT,
                    "source_id": "policy",
                    "path": "C:\\fixture\\notes\\policy.md",
                    "grant_active": true,
                    "registration_rev": 2,
                    "created_at": STAMP,
                    "updated_at": STAMP,
                }],
            }});
            let sources_path = format!("/v1/projects/{PROJECT}/sources");
            fixture.reply(&sources_path, Reply::Json(200, refreshed_sources));
            fixture.take_requests();
            ui.eval("window.dispatchEvent(new Event('focus')), true");
            // Wait for the refresh reply to hit the fixture and for render() to replace the row.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut saw_refresh = false;
            while !saw_refresh {
                saw_refresh = fixture
                    .take_requests()
                    .iter()
                    .any(|r| r == &format!("GET {sources_path}"));
                if !saw_refresh {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "timed out waiting for focus refresh request to {sources_path}"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
            ui.wait(&format!(
                "(() => {{ const r = {row}; return !!r && r !== window.__recentBefore; }})()"
            ));
            assert_eq!(
                ui.text("document.activeElement?.dataset?.k ?? ''"),
                expected_key,
                "refresh must preserve focus on the hidden-goal recent row"
            );
            assert_eq!(
                ui.eval(&format!("document.activeElement === {row}")),
                true,
                "focus must land on the newly rendered recent row"
            );
            assert_eq!(
                ui.eval(&format!("{row}.textContent.includes('Secret')")),
                false
            );
            assert!(ui
                .text(&format!("{row}.textContent"))
                .contains("Goal hidden"));
        },
    );
}

const REPORT: &str = "# Retention policy comparison\n\nThe two notes agree on a 90-day window [1].\n\n## Differences\n\n- The first note keeps backups for 30 days.\n- The second note keeps them for 35 days.\n\nSee the quoted line in the evidence.\n";
const EVIDENCE: &str = "> Backups are kept for 30 days.\n";

fn content(run_id: Uuid, ref_id: Uuid, text: &str) -> (Value, String) {
    use base64::Engine;
    let sha = apollo_core::sources::sha256_hex(text.as_bytes());
    let body = json!({ "data": {
        "run_id": run_id,
        "ref_id": ref_id,
        "sha256": sha,
        "media_type": "text/markdown; charset=utf-8",
        "encoding": "base64",
        "bytes": base64::engine::general_purpose::STANDARD.encode(text),
    }});
    (body, sha)
}

/// A verified attempt: the Chat result with a report preview, the run details, the exact report
/// and its evidence, each in the 16 cells.
fn fixture_attempt_result(dir: &Path) {
    let run_id = Uuid::new_v4();
    let (report_id, evidence_id) = (Uuid::new_v4(), Uuid::new_v4());
    let (report, report_sha) = content(run_id, report_id, REPORT);
    let (evidence, evidence_sha) = content(run_id, evidence_id, EVIDENCE);
    let mut run = settled_run(run_id);
    run["goal"] = json!("Compare the two retention notes");
    run["report"] = json!({ "ref_id": report_id, "sha256": report_sha, "kind": "report" });
    run["evidence"] = json!([{ "ref_id": evidence_id, "sha256": evidence_sha, "kind": "quote" }]);
    run["checks"] = json!([
        { "code": "pinned_revisions_valid", "status": "passed", "evidence": [] },
        { "code": "citation_resolves", "status": "passed", "evidence": [{ "ref_id": evidence_id, "sha256": evidence_sha, "kind": "quote" }] },
        { "code": "report_structure_valid", "status": "passed", "evidence": [] },
    ]);
    run["outcome_reason"] = Value::Null;
    run.as_object_mut().unwrap().remove("outcome_reason");
    let id = run_id;
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![run.clone()]);
            fixture.reply(
                &format!("/v1/run-summaries/{id}"),
                Reply::Json(200, json!({ "data": run })),
            );
            fixture.reply(
                &format!("/v1/runs/{id}/artifacts/{report_id}"),
                Reply::Json(200, report),
            );
            fixture.reply(
                &format!("/v1/runs/{id}/evidence/{evidence_id}"),
                Reply::Json(200, evidence),
            );
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            let go = |hash: &str| ui.eval(&format!("location.hash = '{hash}', true"));
            go(&format!("#/chat/{id}"));
            ui.wait("document.querySelector('[data-section=\"preview\"][data-preview-state=\"ready\"]')");
            assert_eq!(
                ui.eval("document.querySelector('[data-section=\"outcome\"]').dataset.verified"),
                "true"
            );
            // D2.9: one reading column. Outcome, preview and progress are as wide as each other and
            // follow each other down the page, outcome first.
            let column = ui.eval("(() => { const r = (s) => document.querySelector(s).getBoundingClientRect(); const [o, p, g] = ['outcome', 'preview', 'progress'].map((k) => r('[data-section=\"' + k + '\"]')); return { same_width: Math.abs(o.width - p.width) < 1 && Math.abs(o.width - g.width) < 1, stacked: o.bottom <= p.top + 1 && p.bottom <= g.top + 1 }; })()");
            assert_eq!(column, json!({ "same_width": true, "stacked": true }));
            matrix(ui, "attempt-result");
            go(&format!("#/runs/{id}"));
            ui.wait("document.querySelector('[data-view=\"run\"], [data-view=\"runs\"]') || document.querySelector('.view h1')");
            matrix(ui, "run-details");
            go(&format!("#/runs/{id}/report/{report_id}"));
            ui.wait("document.querySelector('[data-content-state=\"ready\"]')");
            matrix(ui, "run-report");
            go(&format!("#/runs/{id}/evidence/{evidence_id}"));
            ui.wait("document.querySelector('[data-content-state=\"ready\"][data-evidence]')");
            matrix(ui, "run-evidence");
        },
    );
}

/// Inbox and Activity lists, matched at each width.
fn fixture_inbox_activity(dir: &Path) {
    let waiting = run_in(
        "waiting_for_input",
        "Which retention note is current?",
        "2026-01-02T03:04:07Z",
    );
    let failed = {
        let mut run = run_in(
            "failed",
            "Compare the access policies",
            "2026-01-02T03:04:06Z",
        );
        run["outcome_reason"] = json!("check_failed");
        run
    };
    let settled = run_in(
        "succeeded",
        "Compare the two retention notes",
        "2026-01-02T03:04:05Z",
    );
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(
                fixture,
                vec![waiting.clone()],
                vec![],
                vec![settled.clone(), failed.clone()],
            );
            summaries_at(
                fixture,
                "/v1/run-summaries",
                json!([waiting, failed, settled]),
            );
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            let go = |hash: &str| ui.eval(&format!("location.hash = '{hash}', true"));
            go("#/inbox");
            ui.wait("document.querySelector('[data-decision-row]')");
            matrix(ui, "inbox");
            go("#/activity");
            ui.wait("document.querySelectorAll('.view .run-row, .view tbody tr').length >= 3");
            matrix(ui, "activity");
        },
    );
}

/// Settings sections and the palette.
fn fixture_settings_palette(dir: &Path) {
    scene(
        dir,
        |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![]);
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            for section in ["general", "runner", "projects", "about"] {
                ui.eval(&format!("location.hash = '#/settings/{section}', true"));
                ui.wait(&format!("location.hash === '#/settings/{section}' && document.querySelector('[data-view=\"settings\"] h1, [data-view=\"settings\"] h2')"));
                matrix(ui, &format!("settings-{section}"));
            }
            ui.eval("location.hash = '#/home', true");
            ui.wait("document.querySelector('[data-k=\"palette-open\"]')");
            ui.click("palette-open");
            ui.wait("document.querySelector('[role=\"dialog\"] [role=\"option\"], .palette [role=\"option\"]')");
            matrix_in_palette(ui);
        },
    );
}

fn matrix_in_palette(ui: &Ui) {
    // The palette stays open across the cells: it is the screen under test.
    matrix(ui, "palette");
}

/// The workspace panel beside Chat: empty state, the `+` menu, report and evidence tabs, a
/// citation opening its exact line, crowded tabs with `+` in view, switching and closing with
/// pointer and keyboard, an inactive close that keeps the cited line, reload, the narrow return and
/// revoked bytes.
fn fixture_panel_tabs(dir: &Path) {
    let run_id = Uuid::new_v4();
    let report_id = Uuid::new_v4();
    let evidence: Vec<Uuid> = (0..6).map(|_| Uuid::new_v4()).collect();
    let first = evidence[0];
    let report_text = format!("# Retention policy comparison\n\nBackups are kept for 30 days [{first}:L2].\n\nSecond claim [{}:L1].\n", evidence[1]);
    let evidence_text = "line one\n> Backups are kept for 30 days.\nline three\n";
    let (report, report_sha) = content(run_id, report_id, &report_text);
    let mut refs = Vec::new();
    let mut replies = Vec::new();
    for id in &evidence {
        let (body, sha) = content(run_id, *id, evidence_text);
        refs.push(json!({ "ref_id": id, "sha256": sha, "kind": "source_snapshot" }));
        replies.push((format!("/v1/runs/{run_id}/evidence/{id}"), body));
    }
    let mut run = settled_run(run_id);
    run["goal"] = json!("Compare the two retention notes");
    run["report"] = json!({ "ref_id": report_id, "sha256": report_sha, "kind": "report" });
    run["evidence"] = json!(refs);
    run["checks"] =
        json!([{ "code": "pinned_revisions_valid", "status": "passed", "evidence": [] }]);
    run.as_object_mut().unwrap().remove("outcome_reason");
    let report_path = format!("/v1/runs/{run_id}/artifacts/{report_id}");
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![run.clone()]);
            fixture.reply(
                &format!("/v1/run-summaries/{run_id}"),
                Reply::Json(200, json!({ "data": run })),
            );
            fixture.reply(&report_path, Reply::Json(200, report));
            for (path, body) in replies {
                fixture.reply(&path, Reply::Json(200, body));
            }
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.eval(&format!("location.hash = '#/chat/{run_id}', true"));
            ui.wait("document.querySelector('[data-section=\"preview\"][data-preview-state=\"ready\"]')");
            let key = |target: &str, key: &str| {
                ui.eval(&format!(
                    "document.querySelector('{target}').dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true, cancelable: true }})), true"
                ));
            };

            // Empty state: the panel opens with `+` in view and nothing read.
            assert_eq!(ui.eval("!!document.querySelector('.wpanel')"), false);
            ui.click("panel-toggle");
            ui.wait("document.querySelector('[data-panel-empty]')");
            ui.wait_focus("panel-add");
            assert_eq!(ui.text("document.querySelector('[data-k=\"panel-toggle\"]').getAttribute('aria-expanded')"), "true");
            matrix(ui, "panel-empty");

            // `+` lists the report and each evidence. Picking the report opens its tab, focused.
            ui.click("panel-add");
            ui.wait(&format!(
                "document.activeElement?.dataset?.k === 'panel-pick-{report_id}'"
            ));
            assert_eq!(
                ui.eval("document.querySelectorAll('[role=menuitem]').length"),
                7
            );
            key("[data-k=\"panel-menu\"]", "ArrowDown");
            ui.eval(&format!(
                "document.querySelector('[data-k=\"panel-pick-{report_id}\"]').focus()"
            ));
            ui.click(&format!("panel-pick-{report_id}"));
            ui.wait(&format!(
                "document.activeElement?.dataset?.k === 'panel-tab-{report_id}'"
            ));
            ui.wait("document.querySelector('.wpanel [data-panel-tab] .md')");
            assert_eq!(
                ui.text("location.hash"),
                format!("#/chat/{run_id}?tab=run:{run_id}/{report_id}")
            );
            // The preview and the report tab render the same Markdown: no key repeats.
            assert_eq!(ui.eval("(() => { const k = [...document.querySelectorAll('[data-k]')].map((e) => e.dataset.k); return k.length - new Set(k).size; })()"), 0);

            // A citation in the preview opens the exact line, marked, and keeps the draft route.
            ui.eval("document.querySelector('.chat-main .md-cite').click(), true");
            ui.wait(&format!("document.querySelector('.wpanel [data-panel-tab=\"{first}\"][data-panel-line=\"2\"] .lines li.target')"));
            assert_eq!(
                ui.text("location.hash"),
                format!("#/chat/{run_id}?tab=run:{run_id}/{first}:2")
            );
            assert_eq!(
                ui.text("document.querySelector('.wpanel .lines li.target .lt').textContent"),
                "> Backups are kept for 30 days."
            );
            matrix(ui, "panel-cite");

            // Crowded tabs: every evidence opens, and `+` stays inside the panel, outside the list.
            for id in &evidence[1..] {
                ui.click("panel-add");
                ui.click(&format!("panel-pick-{id}"));
                ui.wait(&format!(
                    "document.activeElement?.dataset?.k === 'panel-tab-{id}'"
                ));
            }
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                7
            );
            let visible = "(() => { const p = document.querySelector('.wpanel').getBoundingClientRect(); const a = document.querySelector('[data-k=\"panel-add\"]').getBoundingClientRect(); return a.left >= p.left && a.right <= p.right && !document.querySelector('.tabs').contains(document.querySelector('[data-k=\"panel-add\"]')); })()";
            assert_eq!(ui.eval(visible), true);
            matrix(ui, "panel-crowded");

            // Keyboard: arrows move and activate, Home and End jump.
            ui.eval(&format!(
                "document.querySelector('[data-k=\"panel-tab-{}\"]').focus()",
                evidence[5]
            ));
            key(&format!("[data-k=\"panel-tab-{}\"]", evidence[5]), "Home");
            ui.wait(&format!(
                "document.activeElement?.dataset?.k === 'panel-tab-{report_id}'"
            ));
            key(&format!("[data-k=\"panel-tab-{report_id}\"]"), "ArrowRight");
            ui.wait(&format!(
                "document.activeElement?.dataset?.k === 'panel-tab-{first}'"
            ));
            assert_eq!(
                ui.text("document.querySelector('.wpanel [data-panel-line]').dataset.panelLine"),
                "2"
            );

            // Closing an inactive tab keeps the active tab and its cited line, and focus moves to it.
            ui.click(&format!("panel-close-{}", evidence[3]));
            ui.wait(&format!(
                "!document.querySelector('[data-tab=\"{}\"]')",
                evidence[3]
            ));
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                6
            );
            assert_eq!(
                ui.text("document.querySelector('.tab.active .tab-main').dataset.k"),
                format!("panel-tab-{first}")
            );
            assert_eq!(
                ui.text("document.querySelector('.wpanel [data-panel-line]').dataset.panelLine"),
                "2"
            );
            assert!(ui.text("location.hash").ends_with(&format!("{first}:2")));
            // Delete closes the active tab and the next one is read.
            ui.eval(&format!(
                "document.querySelector('[data-k=\"panel-tab-{first}\"]').focus()"
            ));
            key(&format!("[data-k=\"panel-tab-{first}\"]"), "Delete");
            ui.wait(&format!(
                "document.activeElement?.dataset?.k === 'panel-tab-{}'",
                evidence[1]
            ));

            // Reload restores the tabs and the active one from the link and the session.
            let before = ui.text("[...document.querySelectorAll('.wpanel [role=tab]')].map((e) => e.dataset.k).join()");
            ui.eval("location.reload()");
            std::thread::sleep(std::time::Duration::from_millis(400));
            ui.0.loaded();
            ui.wait("document.querySelector('.wpanel [data-panel-tab] .lines, .wpanel [data-panel-tab] .md')");
            assert_eq!(ui.text("[...document.querySelectorAll('.wpanel [role=tab]')].map((e) => e.dataset.k).join()"), before);

            // Narrow: the panel covers Chat. Back to Chat and Escape return focus to the citation.
            ui.fits(720.0);
            assert_eq!(ui.eval("document.querySelector('.wpanel').getBoundingClientRect().width >= document.querySelector('.chat-split').getBoundingClientRect().width - 2"), true);
            ui.click("panel-back");
            ui.wait("!document.querySelector('.wpanel')");
            ui.wait_focus("panel-toggle");
            ui.click("panel-toggle");
            ui.wait("document.querySelector('.wpanel')");
            ui.eval("document.querySelector('[data-k=\"panel-back\"]').click(), true");
            ui.wait("!document.querySelector('.wpanel')");
            ui.click("panel-toggle");
            ui.wait("document.querySelector('.wpanel')");
            ui.eval("document.querySelector('.chat-main .md-cite').focus(), true");
            ui.eval("document.querySelector('.chat-main .md-cite').click(), true");
            ui.wait("document.querySelector('.wpanel .lines li.target')");
            key(".wpanel", "Escape");
            ui.wait("!document.querySelector('.wpanel')");
            ui.wait_focus("cite-1");
            ui.fits(1280.0);
        },
    );
}

/// A deep link opens its tab at the cited line. When the runner then withholds the bytes, the panel
/// shows the denial and nothing of the evidence, and the tab itself stays.
fn fixture_panel_revoked(dir: &Path) {
    let run_id = Uuid::new_v4();
    let evidence_id = Uuid::new_v4();
    let text = "secret one\n> secret cited line\nsecret three\n";
    let (body, sha) = content(run_id, evidence_id, text);
    let mut run = settled_run(run_id);
    run["goal"] = json!("Compare the two retention notes");
    run["evidence"] = json!([{ "ref_id": evidence_id, "sha256": sha, "kind": "source_snapshot" }]);
    run["checks"] = json!([]);
    run.as_object_mut().unwrap().remove("outcome_reason");
    let path = format!("/v1/runs/{run_id}/evidence/{evidence_id}");
    let shared: std::sync::Arc<std::sync::Mutex<Option<ApiFixture>>> = Default::default();
    let keep = shared.clone();
    let evidence_path = path.clone();
    scene(
        dir,
        move |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![run.clone()]);
            fixture.reply(
                &format!("/v1/run-summaries/{run_id}"),
                Reply::Json(200, json!({ "data": run })),
            );
            fixture.reply(&evidence_path, Reply::Json(200, body));
            *keep.lock().unwrap() = Some(fixture.clone());
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.eval(&format!(
                "location.hash = '#/chat/{run_id}?tab=run:{run_id}/{evidence_id}:2', true"
            ));
            ui.wait("document.querySelector('.wpanel .lines li.target')");
            assert!(ui
                .text("document.querySelector('.wpanel').textContent")
                .contains("secret cited line"));
            let fixture = shared.lock().unwrap().clone().unwrap();
            let denied = json!({ "error": { "code": "grant_revoked", "message": "revoked", "details": {} } });
            fixture.reply(&path, Reply::Json(403, denied));
            // The window gaining focus reads the shown content again.
            ui.eval("window.dispatchEvent(new Event('focus')), true");
            ui.wait("document.querySelector('.wpanel [data-content-state=\"denied\"]')");
            let panel = ui.text("document.querySelector('.wpanel').textContent");
            assert!(!panel.contains("secret"), "{panel}");
            assert_eq!(ui.eval("!!document.querySelector('.wpanel .lines')"), false);
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                1
            );
            matrix(ui, "panel-revoked");
        },
    );
}
