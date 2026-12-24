//! Workspace and Project picker scenes (D2.4b). The real workspace commands and service routes
//! arrive with FD1.2, so each scene installs `workspace_bridge.js` over the production page's
//! bridge and drives the renderer through the exact contract shapes. Nothing here ships.

use std::path::Path;

use serde_json::{json, Value};

use super::*;

const BRIDGE: &str = include_str!("workspace_bridge.js");

#[path = "files.rs"]
pub(super) mod files;
#[path = "report.rs"]
pub(super) mod report;

const WS_ID: &str = "7b1c0e52-3f0a-4d6e-9a41-1c2d3e4f5a61";
const COPY_A: &str = "a1111111-1111-4111-8111-111111111111";
const COPY_B: &str = "b2222222-2222-4222-8222-222222222222";
const PORTABLE_ROOT: &str = "C:\\fixture\\Apollo\\data\\workspace";

pub(super) fn status(state: &str, setup: &str, rev: u32, reason: Value, previous: Value) -> Value {
    let bound = state != "unselected";
    json!({
        "state": state,
        "workspace_id": if bound { json!(WS_ID) } else { Value::Null },
        "copy_id": if bound { json!(COPY_A) } else { Value::Null },
        "kind": if bound { json!("external") } else { Value::Null },
        "root": if bound { json!("D:\\Documents\\Apollo") } else { Value::Null },
        "binding_rev": rev,
        "reason": reason,
        "setup": setup,
        "portable_default_root": PORTABLE_ROOT,
        "operation": null,
        "previous": previous,
        "checked_at": STAMP,
    })
}

fn previous_entry() -> Value {
    json!({ "workspace_id": WS_ID, "copy_id": COPY_B, "kind": "external", "root": "E:\\Old\\Apollo", "ended_at": STAMP, "ended_by": "start_new" })
}

fn candidate(target: Value, root: &str, verdict: &str, existing: &str, reason: Value) -> Value {
    let reuse = verdict == "reuse";
    json!({
        "target": target,
        "root": root,
        "verdict": verdict,
        "existing": existing,
        "workspace_id": if reuse { json!(WS_ID) } else { Value::Null },
        "reason": reason,
        "free_bytes": 53_687_091_200u64,
        "summary": if reuse { json!({ "collections": 4, "documents": 12, "revisions": 31 }) } else { Value::Null },
    })
}

fn external(root: &str) -> Value {
    json!({ "kind": "external", "root": root })
}

fn pick(id: &str, name: &str, path: &str) -> Value {
    json!({ "pick_id": id, "display_name": name, "display_path": path })
}

fn operation(kind: &str, state: &str, phase: &str, done: u64) -> Value {
    json!({
        "operation_id": "c3333333-3333-4333-8333-333333333333",
        "kind": kind,
        "state": state,
        "phase": phase,
        "workspace_id": WS_ID,
        "source_root": "D:\\Documents\\Apollo",
        "target_root": "F:\\Moved\\Apollo",
        "started_at": STAMP,
        "finished_at": if state == "running" { Value::Null } else { json!(STAMP) },
        "progress": { "bytes_done": done, "bytes_total": 1_000_000u64, "objects_done": done / 10_000, "objects_total": 100 },
        "cancellable": state == "running" && phase != "switching",
        "error": null,
    })
}

fn with_operation(state: &str, kind: &str, phase: &str, done: u64) -> Value {
    let mut value = status(state, "complete", 1, Value::Null, json!([]));
    value["operation"] = operation(kind, "running", phase, done);
    value
}

/// A relocate or restore holds the workspace: reads continue, writes wait.
fn busy_status(kind: &str, phase: &str, done: u64) -> Value {
    with_operation("busy", kind, phase, done)
}

fn selection(rev: u32) -> Value {
    json!({ "workspace_id": WS_ID, "copy_id": COPY_A, "kind": "portable_default", "root": PORTABLE_ROOT, "binding_rev": rev, "created": true, "unavailable_revisions": 0, "replayed": false })
}

/// `documents` also advertises the document routes of F1.3.
pub(super) fn advertise_with(fixture: &ApiFixture, documents: bool) {
    let capabilities = json!({ "data": {
        "protocol_version": { "major": 1, "minor": 0 },
        "features": { "projects": true, "run_summaries": true, "workspace": true, "documents": documents, "profile_backup": true },
        "limits": { "max_request_bytes": 65536 },
    }});
    fixture.reply("/v1/capabilities", Reply::Json(200, capabilities));
}

/// A workspace scene: the runner advertises the feature, Home has its data, and the bridge stand-in
/// answers from `cfg` once the page is up.
fn ws_scene(dir: &Path, cfg: Value, with_project: bool, body: impl FnOnce(&Ui) + Send + 'static) {
    ws_scene_with(dir, cfg, with_project, false, body);
}

fn ws_scene_with(
    dir: &Path,
    cfg: Value,
    with_project: bool,
    documents: bool,
    body: impl FnOnce(&Ui) + Send + 'static,
) {
    scene_with(
        dir,
        move |fixture| advertise_with(fixture, documents),
        move |fixture| {
            if with_project {
                project_with_source(fixture);
            }
            surfaces(fixture, vec![], vec![], vec![settled_run(Uuid::new_v4())]);
        },
        move |ui| {
            ui.wait("document.getElementById('app').dataset.state");
            english(ui);
            install(ui, &cfg);
            body(ui);
        },
    );
}

/// Install the bridge stand-in and make the renderer read the status again.
fn install(ui: &Ui, cfg: &Value) {
    let source: Vec<&str> = BRIDGE
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    let expression = source.join("\n");
    let installed = ui.0.settle(expression.trim().trim_end_matches(';'));
    assert_eq!(
        installed,
        json!({ "ok": "installed" }),
        "the bridge stand-in did not install"
    );
    ui.eval(&format!("Object.assign(window.__fx.cfg, {cfg}), true"));
    ui.eval("window.dispatchEvent(new Event('focus')), true");
}

fn set(ui: &Ui, path: &str, value: Value) {
    ui.eval(&format!("window.__fx.cfg.{path} = {value}, true"));
}

fn calls(ui: &Ui, command: &str) -> u64 {
    ui.eval(&format!(
        "window.__fx.calls.filter((c) => c.command === '{command}').length"
    ))
    .as_u64()
    .unwrap()
}

fn last_args(ui: &Ui, command: &str) -> Value {
    ui.eval(&format!(
        "window.__fx.calls.filter((c) => c.command === '{command}').at(-1)?.args ?? null"
    ))
}

fn visible_text(ui: &Ui) -> String {
    ui.text("document.getElementById('app').innerText")
}

/// A click on a control by `data-k`, after waiting for it.
fn press(ui: &Ui, key: &str) {
    ui.wait(&format!("document.querySelector('[data-k=\"{key}\"]') && !document.querySelector('[data-k=\"{key}\"]').disabled"));
    ui.click(key);
}

fn first_use_cfg(picks: Value, send: Value) -> Value {
    let portable = json!({ "kind": "portable_default" });
    json!({
        "status": status("unselected", "first_use", 0, Value::Null, json!([])),
        "checks": {
            "portable_default": candidate(portable, PORTABLE_ROOT, "create", "none", Value::Null),
            "pk-acl": candidate(json!({ "kind": "external", "root": "G:\\Shared" }), "G:\\Shared", "rejected", "unrecognized", json!("acl_unsafe")),
            "pk-ok": candidate(external("D:\\Documents\\Apollo"), "D:\\Documents\\Apollo", "create", "none", Value::Null),
        },
        "picks": picks,
        "send": send,
    })
}

/// A fresh profile: the portable confirmation comes before Home. A cancelled dialog sends nothing
/// and returns focus to its button. A rejected check or select keeps the confirmation. Home opens
/// only after the select succeeds.
pub(super) fn first_use(dir: &Path) {
    let ready = status("ready", "complete", 1, Value::Null, json!([]));
    let cfg = first_use_cfg(
        json!([
            null,
            pick("pk-acl", "Shared", "G:\\Shared"),
            pick("pk-ok", "Apollo", "D:\\Documents\\Apollo")
        ]),
        json!({ "workspace_select": [
            { "state": "rejected", "error": { "code": "binding_conflict", "details": { "binding_rev": 0 } } },
            { "state": "settled", "data": selection(1), "status": ready },
        ]}),
    );
    ws_scene(dir, cfg, true, |ui| {
        ui.wait("document.querySelector('[data-state=\"workspace_first_use\"]')");
        // Nothing of Home shows before the answer.
        assert_eq!(
            ui.eval("!!document.querySelector('[data-section], [data-composer], .composer')"),
            false
        );
        ui.wait("document.querySelector('[data-verdict=\"create\"]')");
        // The portable default reads as a place in the Apollo folder, never as a raw path.
        assert_eq!(
            ui.text("document.querySelector('[data-field=\"root\"]').textContent"),
            "Apollo folder › data › workspace"
        );
        assert!(
            !visible_text(ui).contains("C:\\fixture"),
            "the raw root leaked"
        );
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"ws-confirm\"]').disabled"),
            false
        );
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"ws-cancel\"]')"),
            false
        );
        matrix_in(ui, "workspace-first-use", false);

        // A cancelled dialog: no request, the confirmation stays, focus returns to the button.
        ui.click("ws-choose");
        ui.wait("window.__fx.picks.length === 1");
        ui.wait_focus("ws-choose");
        assert_eq!(calls(ui, "workspace_check"), 1);
        assert_eq!(calls(ui, "intent_create"), 0);
        assert_eq!(
            ui.eval("!!document.querySelector('[data-verdict=\"create\"]')"),
            true
        );
        assert_eq!(
            last_args(ui, "pick_folder"),
            json!({ "purpose": "workspace" })
        );

        // A folder that other accounts can write: refused with the reason, confirmation retained.
        ui.click("ws-choose");
        ui.wait(
            "document.querySelector('[data-verdict=\"rejected\"][data-reason=\"acl_unsafe\"]')",
        );
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"ws-confirm\"]')"),
            false
        );
        let text = visible_text(ui);
        assert!(
            text.contains("Other accounts on this computer can change files in this folder"),
            "{text}"
        );
        assert!(text.contains("Use the Apollo folder"), "{text}");
        matrix_in(ui, "workspace-acl-unsafe", false);

        // The next folder is accepted. The first send fails on a stale binding: still on the page.
        ui.click("ws-choose");
        ui.wait("document.querySelector('[data-verdict=\"create\"]') && document.querySelector('[data-field=\"root\"]').textContent === 'D:\\\\Documents\\\\Apollo'");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-error=\"binding_conflict\"]')");
        assert_eq!(
            ui.eval("!!document.querySelector('[data-state=\"workspace_first_use\"]')"),
            true
        );
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"ws-confirm\"]')"),
            true
        );
        let created = last_args(ui, "intent_create");
        assert_eq!(created["kind"], "workspace_select");
        assert_eq!(created["payload"]["mode"], "create");
        assert_eq!(created["payload"]["expected_binding_rev"], 0);
        assert_eq!(
            created["payload"]["target"],
            json!({ "kind": "external", "pick_id": "pk-ok" })
        );
        // The renderer never sends a path.
        assert!(!created.to_string().contains("D:\\\\"), "{created}");

        // The second send succeeds: Home opens.
        ui.click("ws-confirm");
        ui.wait("!document.querySelector('[data-state=\"workspace_first_use\"]') && document.querySelector('[data-view=\"home\"]')");
        assert_eq!(ui.text("location.hash"), "#/home");
    });
}

/// The portable default confirmed straight away.
pub(super) fn first_use_portable(dir: &Path) {
    let ready = status("ready", "complete", 1, Value::Null, json!([]));
    let cfg = first_use_cfg(
        json!([]),
        json!({ "workspace_select": [{ "state": "settled", "data": selection(1), "status": ready }] }),
    );
    ws_scene(dir, cfg, false, |ui| {
        ui.wait("document.querySelector('[data-verdict=\"create\"]')");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-view=\"home\"]') && !document.querySelector('[data-state=\"workspace_first_use\"]')");
        let created = last_args(ui, "intent_create");
        assert_eq!(
            created["payload"]["target"],
            json!({ "kind": "portable_default" })
        );
        assert_eq!(created["payload"]["mode"], "create");
        // Home has no project yet, and it is the first-goal composer that asks for the folder.
        ui.wait("document.getElementById('app').dataset.state === 'empty'");
    });
}

/// An existing profile: Home works at once with a dismissible action. The dismissal lasts.
pub(super) fn existing_profile(dir: &Path) {
    let ready = status("ready", "complete", 1, Value::Null, json!([]));
    let mut cfg = first_use_cfg(
        json!([]),
        json!({ "workspace_select": [{ "state": "settled", "data": selection(1), "status": ready }] }),
    );
    cfg["status"] = status("unselected", "existing_profile", 0, Value::Null, json!([]));
    ws_scene(dir, cfg, true, |ui| {
        ui.wait("document.querySelector('[data-workspace=\"setup\"]')");
        // Home is usable: the composer and the sections are there.
        assert_eq!(ui.eval("!!document.querySelector('.composer') && !!document.querySelector('[data-section=\"recent\"]')"), true);
        assert_eq!(
            ui.eval("!!document.querySelector('[data-state=\"workspace_first_use\"]')"),
            false
        );
        matrix(ui, "workspace-home-action");
        ui.click("ws-dismiss");
        ui.wait("!document.querySelector('[data-workspace=\"setup\"]')");
        assert!(ui
            .text("localStorage.getItem('apollo.workspace')")
            .contains("\"dismissed\":true"));
        // Reading the status again does not bring it back.
        ui.eval("window.dispatchEvent(new Event('focus')), true");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(
            ui.eval("!!document.querySelector('[data-workspace=\"setup\"]')"),
            false
        );
        // Storage still offers the choice, and Set up confirms it there.
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"unselected\"]')");
        ui.click("ws-setup");
        ui.wait("document.querySelector('[data-flow=\"select\"] [data-verdict=\"create\"]')");
        matrix(ui, "workspace-storage-setup");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        assert_eq!(
            last_args(ui, "intent_create")["payload"]["expected_binding_rev"],
            0
        );
    });
}

fn missing_cfg() -> Value {
    json!({
        "status": status("unavailable", "complete", 2, json!("missing"), json!([previous_entry()])),
        "checks": {
            "portable_default": candidate(json!({ "kind": "portable_default" }), PORTABLE_ROOT, "create", "none", Value::Null),
            "pk-reuse": candidate(external("E:\\Old\\Apollo"), "E:\\Old\\Apollo", "reuse", "own", Value::Null),
        },
        "picks": [pick("pk-wrong", "Elsewhere", "H:\\Elsewhere"), pick("pk-reuse", "Apollo", "E:\\Old\\Apollo")],
        "send": {
            "workspace_locate": [
                { "state": "rejected", "error": { "code": "workspace_mismatch", "details": { "found": "other_copy" } } },
            ],
            "workspace_select": [
                { "state": "settled", "data": selection(3), "status": status("ready", "complete", 3, Value::Null, json!([previous_entry()])) },
            ],
        },
    })
}

/// A missing workspace leaves Home, Activity and runs usable. Storage names the reason and offers
/// Try again, Locate, Restore from a backup and Start new. Locate refuses another copy.
pub(super) fn recovery_missing(dir: &Path) {
    ws_scene(dir, missing_cfg(), true, |ui| {
        ui.wait(
            "document.querySelector('[data-workspace=\"unavailable\"][data-reason=\"missing\"]')",
        );
        // Independent work stays usable.
        ui.wait("document.querySelector('.composer') && document.querySelector('[data-section=\"recent\"] [data-run]')");
        ui.eval("location.hash = '#/activity', true");
        ui.wait(
            "document.querySelector('[data-view=\"activity\"]') && location.hash === '#/activity'",
        );
        assert_eq!(
            ui.eval("!!document.querySelector('[data-state=\"workspace_first_use\"]')"),
            false
        );
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"unavailable\"]')");
        let text = visible_text(ui);
        assert!(text.contains("The folder cannot be found"), "{text}");
        for key in ["ws-retry", "ws-locate", "ws-restore-open", "ws-start-new"] {
            assert_eq!(
                ui.eval(&format!("!!document.querySelector('[data-k=\"{key}\"]')")),
                true,
                "{key}"
            );
        }
        matrix(ui, "workspace-missing");

        // Try again reads the state again and shows the new reason.
        let before = calls(ui, "workspace_get");
        set(
            ui,
            "status",
            status(
                "unavailable",
                "complete",
                2,
                json!("marker_mismatch"),
                json!([previous_entry()]),
            ),
        );
        ui.click("ws-retry");
        ui.wait("document.querySelector('[data-workspace-state=\"unavailable\"][data-reason=\"marker_mismatch\"]')");
        assert!(calls(ui, "workspace_get") > before);

        // Locate: another copy is refused with the reason, and nothing changes.
        ui.click("ws-locate");
        ui.wait("document.querySelector('[data-flow=\"locate\"]')");
        ui.click("ws-choose");
        ui.wait("document.querySelector('[data-k=\"ws-confirm\"]')");
        assert_eq!(
            last_args(ui, "pick_folder"),
            json!({ "purpose": "workspace" })
        );
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-error=\"workspace_mismatch\"][data-found=\"other_copy\"]')");
        assert!(visible_text(ui).contains("another copy of the same documents"));
        let located = last_args(ui, "intent_create");
        assert_eq!(located["kind"], "workspace_locate");
        assert_eq!(located["payload"]["expected_binding_rev"], 2);
        ui.click("ws-cancel");
        ui.wait_focus("ws-locate");

        // An earlier location reconnects through a check, then select with reuse.
        ui.click(&format!("ws-reconnect-{COPY_B}"));
        ui.wait("document.querySelector('[data-flow=\"select\"]')");
        ui.click("ws-choose");
        ui.wait("document.querySelector('[data-verdict=\"reuse\"]')");
        let text = visible_text(ui);
        assert!(
            text.contains("12 documents and 31 revisions in 4 collections"),
            "{text}"
        );
        assert!(text.contains("Reconnect this folder"), "{text}");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        let reused = last_args(ui, "intent_create");
        assert_eq!(reused["payload"]["mode"], "reuse");
        assert_eq!(reused["payload"]["expected_binding_rev"], 2);
    });
}

/// Start new from an unavailable workspace keeps the earlier location in the list.
pub(super) fn recovery_start_new(dir: &Path) {
    let mut cfg = missing_cfg();
    cfg["send"]["workspace_select"] = json!([{ "state": "settled", "data": selection(3), "status": status("ready", "complete", 3, Value::Null, json!([previous_entry()])) }]);
    ws_scene(dir, cfg, true, |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"unavailable\"]')");
        ui.click("ws-start-new");
        ui.wait("document.querySelector('[data-flow=\"select\"] [data-verdict=\"create\"]')");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        assert_eq!(last_args(ui, "intent_create")["payload"]["mode"], "create");
        assert_eq!(
            ui.eval("document.querySelectorAll('[data-previous-copy]').length"),
            1
        );
    });
}

/// Every rejection of a chosen folder names its reason and offers a safe next step.
pub(super) fn rejections(dir: &Path) {
    let reasons = [
        (
            "foreign_profile",
            "foreign",
            "belongs to another Apollo profile",
        ),
        (
            "not_empty",
            "unrecognized",
            "does not mix its files into other content",
        ),
        (
            "overlaps_project",
            "unrecognized",
            "overlaps a project folder",
        ),
        ("unwritable", "unrecognized", "cannot write to this folder"),
        (
            "acl_unsafe",
            "unrecognized",
            "Other accounts on this computer can change files",
        ),
        (
            "unknown_workspace",
            "own",
            "Restore it from a backup instead",
        ),
        ("not_local", "unrecognized", "not on a local drive"),
        ("drive_root", "unrecognized", "A whole drive cannot be used"),
    ];
    let mut checks = serde_json::Map::new();
    let mut picks = Vec::new();
    for (reason, existing, _) in reasons {
        let id = format!("pk-{reason}");
        checks.insert(
            id.clone(),
            candidate(
                external("G:\\Folder"),
                "G:\\Folder",
                "rejected",
                existing,
                json!(reason),
            ),
        );
        picks.push(pick(&id, "Folder", "G:\\Folder"));
    }
    checks.insert(
        "portable_default".into(),
        candidate(
            json!({ "kind": "portable_default" }),
            PORTABLE_ROOT,
            "create",
            "none",
            Value::Null,
        ),
    );
    let cfg = json!({
        "status": status("unselected", "existing_profile", 0, Value::Null, json!([])),
        "checks": checks,
        "picks": picks,
        "send": {},
    });
    ws_scene(dir, cfg, true, move |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"unselected\"]')");
        ui.click("ws-setup");
        ui.wait("document.querySelector('[data-verdict=\"create\"]')");
        for (reason, _, copy) in reasons {
            ui.click("ws-choose");
            ui.wait(&format!(
                "document.querySelector('[data-verdict=\"rejected\"][data-reason=\"{reason}\"]')"
            ));
            let text = visible_text(ui);
            assert!(text.contains(copy), "{reason}: {text}");
            // A rejected folder never offers to use it. The Apollo folder stays one step away.
            assert_eq!(
                ui.eval("!!document.querySelector('[data-k=\"ws-confirm\"]')"),
                false,
                "{reason}"
            );
            assert_eq!(
                ui.eval("!!document.querySelector('[data-k=\"ws-default\"]')"),
                true,
                "{reason}"
            );
            assert_eq!(
                ui.eval("!!document.querySelector('[data-k=\"ws-choose\"]')"),
                true,
                "{reason}"
            );
            if reason == "unknown_workspace" {
                assert_eq!(
                    ui.eval("!!document.querySelector('[data-k=\"ws-restore\"]')"),
                    true
                );
            }
            if reason == "acl_unsafe" {
                matrix(ui, "workspace-acl-unsafe-storage");
            }
        }
        // Back to the default: the confirmation returns.
        ui.click("ws-default");
        ui.wait("document.querySelector('[data-verdict=\"create\"]') && document.querySelector('[data-k=\"ws-confirm\"]')");
    });
}

/// A workspace that became unsafe while ready reads as `unavailable` with `acl_unsafe`.
pub(super) fn acl_unsafe_status(dir: &Path) {
    let cfg = json!({
        "status": status("unavailable", "complete", 1, json!("acl_unsafe"), json!([])),
        "checks": { "portable_default": candidate(json!({ "kind": "portable_default" }), PORTABLE_ROOT, "create", "none", Value::Null) },
        "picks": [], "send": {},
    });
    ws_scene(dir, cfg, true, |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"unavailable\"][data-reason=\"acl_unsafe\"]')");
        let text = visible_text(ui);
        assert!(
            text.contains("Other accounts on this computer can now change files in this folder"),
            "{text}"
        );
        // Locate cannot repair a permission problem. A new folder or a restore can.
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"ws-locate\"]')"),
            false
        );
        assert_eq!(ui.eval("!!document.querySelector('[data-k=\"ws-start-new\"]') && !!document.querySelector('[data-k=\"ws-restore-open\"]')"), true);
        matrix(ui, "workspace-acl-unsafe-status");
    });
}

/// Relocate runs as an operation with progress, can be cancelled while copying and leaves the
/// binding as it was.
pub(super) fn relocate_cancel(dir: &Path) {
    let ready = status("ready", "complete", 1, Value::Null, json!([]));
    let cfg = json!({
        "status": ready,
        "checks": { "pk-target": candidate(external("F:\\Moved\\Apollo"), "F:\\Moved\\Apollo", "create", "none", Value::Null) },
        "picks": [pick("pk-target", "Apollo", "F:\\Moved\\Apollo")],
        "operation": null,
        "send": { "workspace_relocate": [{ "state": "settled", "data": operation("relocate", "running", "copying", 400_000), "operation": operation("relocate", "running", "copying", 400_000), "status": busy_status("relocate", "copying", 400_000) }] },
    });
    ws_scene(dir, cfg, true, |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        ui.click("ws-relocate");
        ui.wait("document.querySelector('[data-flow=\"relocate\"]')");
        ui.click("ws-choose");
        ui.wait("document.querySelector('[data-verdict=\"create\"]')");
        ui.click("ws-confirm");
        ui.wait(
            "document.querySelector('[data-operation=\"relocate\"][data-op-state=\"running\"]')",
        );
        assert_eq!(last_args(ui, "intent_create")["kind"], "workspace_relocate");
        assert_eq!(
            last_args(ui, "intent_create")["payload"]["expected_binding_rev"],
            1
        );
        assert_eq!(
            ui.text(
                "document.querySelector('[role=\"progressbar\"]').getAttribute('aria-valuenow')"
            ),
            "40"
        );
        matrix(ui, "workspace-relocating");
        // The runner reports progress: the bar follows.
        set(
            ui,
            "operation",
            operation("relocate", "running", "verifying", 800_000),
        );
        ui.wait("document.querySelector('[role=\"progressbar\"]')?.getAttribute('aria-valuenow') === '80'");
        // The service accepts Cancel before the switch. The binding is unchanged.
        press(ui, "ws-op-cancel");
        ui.wait("document.querySelector('[data-operation][data-op-state=\"cancelled\"]')");
        assert!(visible_text(ui).contains("Nothing changed"));
        ui.click("ws-cancel");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        assert_eq!(
            ui.text("document.querySelector('[data-field=\"root\"]').textContent"),
            "D:\\Documents\\Apollo"
        );
    });
}

/// An interrupted operation is shown as abandoned, with nothing changed, on Home and in Storage.
pub(super) fn operation_abandoned(dir: &Path) {
    let mut ready = status("ready", "complete", 1, Value::Null, json!([]));
    ready["operation"] = operation("relocate", "abandoned", "copying", 300_000);
    let cfg = json!({ "status": ready, "checks": {}, "picks": [], "send": {} });
    ws_scene(dir, cfg, true, |ui| {
        ui.wait(
            "document.querySelector('[data-workspace=\"operation\"][data-op-state=\"abandoned\"]')",
        );
        assert!(visible_text(ui).contains("Interrupted before it finished. Nothing changed."));
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait(
            "document.querySelector('[data-operation=\"relocate\"][data-op-state=\"abandoned\"]')",
        );
        press(ui, "ws-op-dismiss");
        ui.wait("!document.querySelector('[data-operation]')");
    });
}

/// While an operation holds the workspace, Home says so and Storage shows progress.
pub(super) fn busy(dir: &Path) {
    let mut busy = status("busy", "complete", 1, Value::Null, json!([]));
    busy["operation"] = operation("restore", "running", "copying", 250_000);
    let cfg = json!({ "status": busy, "operation": operation("restore", "running", "copying", 250_000), "checks": {}, "picks": [], "send": {} });
    ws_scene(dir, cfg, true, |ui| {
        ui.wait("document.querySelector('[data-workspace=\"busy\"]')");
        assert_eq!(ui.eval("!!document.querySelector('.composer')"), true);
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"busy\"]') && document.querySelector('[data-operation=\"restore\"]')");
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"ws-relocate\"], [data-k=\"ws-backup\"]')"),
            false
        );
        matrix(ui, "workspace-busy");
    });
}

/// Backup asks for a destination, shows the size, and for a location outside the Apollo folder
/// needs the owner to review it before the plan can be created.
pub(super) fn backup(dir: &Path) {
    let plan = json!({
        "plan_id": "d4444444-4444-4444-8444-444444444444", "workspace_id": WS_ID, "kind": "external",
        "destination_root": "I:\\Backups\\Apollo", "bytes": 52_428_800u64, "documents": 12, "revisions": 31, "objects": 40,
        "requires_review": true, "created_at": STAMP, "expires_at": "2026-01-02T04:04:05Z",
    });
    let cfg = json!({
        "status": status("ready", "complete", 1, Value::Null, json!([])),
        "checks": {}, "picks": [pick("pk-backup", "Backups", "I:\\Backups\\Apollo")],
        "plans": { "pk-backup": plan },
        "send": { "workspace_backup": [{ "state": "settled", "data": operation("backup", "running", "copying", 100_000), "operation": operation("backup", "running", "copying", 100_000), "status": with_operation("ready", "backup", "copying", 100_000) }] },
    });
    ws_scene(dir, cfg, true, |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        ui.click("ws-backup");
        ui.wait("document.querySelector('[data-flow=\"backup\"]')");
        ui.click("ws-choose");
        assert_eq!(
            last_args(ui, "pick_folder"),
            json!({ "purpose": "backup_destination" })
        );
        ui.wait("document.querySelector('[data-plan=\"external\"]')");
        let text = visible_text(ui);
        assert!(
            text.contains("12 documents · 31 revisions · 50 MB"),
            "{text}"
        );
        // The review comes first. Nothing can be created until it is confirmed.
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"ws-confirm\"]')?.disabled ?? true"),
            true
        );
        ui.eval("(() => { const c = document.querySelector('[data-k=\"ws-reviewed\"]'); c.checked = true; c.dispatchEvent(new Event('change', { bubbles: true })); })()");
        ui.wait("document.querySelector('[data-k=\"ws-confirm\"]') && !document.querySelector('[data-k=\"ws-confirm\"]').disabled");
        matrix(ui, "workspace-backup-review");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-operation=\"backup\"][data-op-state=\"running\"]')");
        let created = last_args(ui, "intent_create");
        assert_eq!(created["kind"], "workspace_backup");
        assert_eq!(
            created["payload"],
            json!({ "plan_id": "d4444444-4444-4444-8444-444444444444", "reviewed_bytes": 52_428_800u64 })
        );
    });
}

fn pb_plan(include: bool) -> Value {
    let ws_bytes: u64 = if include { 41_943_040 } else { 0 };
    json!({
        "plan_id": if include { "e5555555-5555-4555-8555-555555555555" } else { "e6666666-6666-4666-8666-666666666666" },
        "profile_id": "f7777777-7777-4777-8777-777777777777",
        "destination_root": "I:\\Backups\\Apollo profile backups for the quarterly migration of the finance team workstation",
        "profile_bytes": 10_485_760u64, "profile_files": 27,
        "workspace": { "state": if include { "included" } else { "not_included" }, "kind": "external", "workspace_id": WS_ID,
                       "bytes": ws_bytes, "objects": if include { 40 } else { 0 }, "files": if include { 12 } else { 0 } },
        "bytes": 10_485_760u64 + ws_bytes, "requires_review": include,
        "excluded": ["credentials", "logs", "runtime", "webview", "staging"],
        "created_at": STAMP, "expires_at": "2026-01-02T04:04:05Z",
    })
}

fn pb_op(state: &str, phase: &str, done: u64) -> Value {
    let total: u64 = 52_428_800;
    json!({
        "operation_id": "e8888888-8888-4888-8888-888888888888", "plan_id": "e5555555-5555-4555-8555-555555555555",
        "state": state, "phase": phase, "bytes_done": done, "bytes_total": total, "files_done": done / 1_000_000, "files_total": 80,
        "backup_name": "apollo-profile-f7777777-20260102T030405Z", "error": null,
        "started_at": STAMP, "finished_at": if state == "running" { Value::Null } else { json!(STAMP) },
    })
}

/// R1.0a Settings backup: the size, the workspace part and the exclusions before confirmation, the
/// external review, a busy refusal with Try again, progress and success with the folder name.
pub(super) fn profile_backup(dir: &Path) {
    let long = "I:\\Backups\\Apollo profile backups for the quarterly migration of the finance team workstation";
    let cfg = json!({
        "status": status("ready", "complete", 1, Value::Null, json!([])),
        "checks": {}, "picks": [pick("pk-pb", "Apollo profile backups for the quarterly migration of the finance team workstation", long)],
        "pbPlans": { "pk-pb": { "without": pb_plan(false), "with": pb_plan(true) } },
        "pbOps": [pb_op("running", "copying", 26_214_400), pb_op("committed", "done", 52_428_800)],
        "send": { "profile_backup": [
            { "state": "rejected", "error": { "code": "backup_busy", "details": { "reason": "active_runs" } } },
            { "state": "settled", "data": pb_op("running", "copying", 1_048_576) },
        ] },
    });
    ws_scene(dir, cfg, true, |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-profile-backup=\"idle\"]')");
        let text = visible_text(ui);
        assert!(text.contains("How to restore a profile backup"), "{text}");
        press(ui, "pb-start");
        ui.wait("document.querySelector('[data-flow=\"profile_backup\"]')");
        press(ui, "pb-choose");
        assert_eq!(
            last_args(ui, "pick_folder"),
            json!({ "purpose": "backup_destination" })
        );
        ui.wait("document.querySelector('[data-pb-plan=\"not_included\"]')");
        assert_eq!(
            last_args(ui, "profile_backup_plan"),
            json!({ "pick_id": "pk-pb", "include_workspace": false })
        );
        let text = visible_text(ui);
        assert!(
            text.contains("Not included. Your chosen document folder stays where it is."),
            "{text}"
        );
        assert!(text.contains("Saved keys and sign-ins"), "{text}");
        assert!(text.contains("About 10 MB"), "{text}");
        // Including the external folder needs the size review before confirmation.
        ui.eval("(() => { const c = document.querySelector('[data-k=\"pb-include\"]'); c.checked = true; c.dispatchEvent(new Event('change', { bubbles: true })); })()");
        ui.wait("document.querySelector('[data-pb-plan=\"included\"]')");
        assert_eq!(
            last_args(ui, "profile_backup_plan"),
            json!({ "pick_id": "pk-pb", "include_workspace": true })
        );
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"pb-confirm\"]').disabled"),
            true
        );
        ui.eval("(() => { const c = document.querySelector('[data-k=\"pb-reviewed\"]'); c.checked = true; c.dispatchEvent(new Event('change', { bubbles: true })); })()");
        ui.wait("!document.querySelector('[data-k=\"pb-confirm\"]').disabled");
        matrix(ui, "profile-backup-review");
        // Active work: the refusal keeps the review and offers Try again. Nothing was stopped.
        ui.click("pb-confirm");
        ui.wait(
            "document.querySelector('[data-error=\"backup_busy\"][data-reason=\"active_runs\"]')",
        );
        let text = visible_text(ui);
        assert!(
            text.contains("Apollo does not stop it for a backup"),
            "{text}"
        );
        matrix(ui, "profile-backup-busy");
        press(ui, "pb-retry");
        ui.wait("document.querySelector('[data-pb-op=\"running\"]')");
        let created = last_args(ui, "intent_create");
        assert_eq!(created["kind"], "profile_backup");
        assert_eq!(
            created["payload"],
            json!({ "plan_id": "e5555555-5555-4555-8555-555555555555", "reviewed_bytes": 52_428_800u64 })
        );
        ui.wait("document.querySelector('[data-pb-op=\"committed\"]')");
        let text = visible_text(ui);
        assert!(
            text.contains("apollo-profile-f7777777-20260102T030405Z"),
            "{text}"
        );
        matrix(ui, "profile-backup-done");
        press(ui, "pb-cancel");
        ui.wait("document.querySelector('[data-profile-backup=\"idle\"]') && document.activeElement?.dataset.k === 'pb-start'");
    });
}

/// Restore chooses its backup first and its target second. The payload names picks, never paths.
pub(super) fn restore(dir: &Path) {
    let cfg = json!({
        "status": status("ready", "complete", 1, Value::Null, json!([])),
        "checks": { "portable_default": candidate(json!({ "kind": "portable_default" }), PORTABLE_ROOT, "create", "none", Value::Null) },
        "picks": [pick("pk-bk", "Backup", "I:\\Backups\\Apollo")],
        "send": { "workspace_restore": [{ "state": "settled", "data": operation("restore", "running", "copying", 50_000), "operation": operation("restore", "running", "copying", 50_000), "status": busy_status("restore", "copying", 50_000) }] },
    });
    ws_scene(dir, cfg, true, |ui| {
        ui.eval("location.hash = '#/settings/storage', true");
        ui.wait("document.querySelector('[data-workspace-state=\"ready\"]')");
        ui.click("ws-restore-open");
        ui.wait("document.querySelector('[data-flow=\"restore\"][data-step=\"choose\"]')");
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"ws-confirm\"]')"),
            false
        );
        ui.click("ws-choose");
        ui.wait("document.querySelector('[data-k=\"ws-restore-default\"]')");
        assert_eq!(
            last_args(ui, "pick_folder"),
            json!({ "purpose": "backup_source" })
        );
        ui.click("ws-restore-default");
        ui.wait("document.querySelector('[data-verdict=\"create\"]') && document.querySelector('[data-k=\"ws-confirm\"]')");
        matrix(ui, "workspace-restore");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-operation=\"restore\"]')");
        let created = last_args(ui, "intent_create");
        assert_eq!(created["kind"], "workspace_restore");
        assert_eq!(created["payload"]["backup_pick_id"], "pk-bk");
        assert_eq!(
            created["payload"]["target"],
            json!({ "kind": "portable_default" })
        );
        assert_eq!(created["payload"]["expected_binding_rev"], 1);
    });
}

/// An uncertain send is never repeated by itself. Send again repeats the same intent.
pub(super) fn unknown_send(dir: &Path) {
    let ready = status("ready", "complete", 1, Value::Null, json!([]));
    let cfg = first_use_cfg(
        json!([]),
        json!({ "workspace_select": [
            { "state": "unknown", "error": { "code": "transport_interrupted", "disposition": "unknown" } },
            { "state": "settled", "data": selection(1), "status": ready },
        ]}),
    );
    ws_scene(dir, cfg, true, |ui| {
        ui.wait("document.querySelector('[data-verdict=\"create\"]')");
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-unknown]')");
        assert_eq!(calls(ui, "intent_create"), 1);
        assert_eq!(calls(ui, "intent_send"), 1);
        ui.click("ws-send-again");
        ui.wait("document.querySelector('[data-view=\"home\"]') && !document.querySelector('[data-state=\"workspace_first_use\"]')");
        // The same intent was sent twice and no second intent was created.
        assert_eq!(calls(ui, "intent_create"), 1);
        assert_eq!(calls(ui, "intent_send"), 2);
    });
}

/// A runner without the feature offers nothing: no Storage section, no notice, no first-use page.
pub(super) fn unsupported(dir: &Path) {
    scene(
        dir,
        |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![]);
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelector('[data-state=\"ready\"]')");
            assert_eq!(ui.eval("!!document.querySelector('[data-workspace], [data-state=\"workspace_first_use\"]')"), false);
            ui.eval("location.hash = '#/settings/general', true");
            ui.wait("document.querySelector('[data-k=\"set-projects\"]')");
            assert_eq!(
                ui.eval("!!document.querySelector('[data-k=\"set-storage\"]')"),
                false
            );
            ui.eval("location.hash = '#/settings/storage', true");
            ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        },
    );
}

fn projects_fixture(fixture: &ApiFixture, names: &[(&str, &str)]) {
    let projects: Vec<Value> = names
        .iter()
        .map(|(id, root)| json!({ "project_id": id, "scope_root": root, "grant_active": true, "created_at": STAMP, "updated_at": STAMP }))
        .collect();
    fixture.reply(
        "/v1/projects",
        Reply::Json(200, json!({ "data": { "projects": projects } })),
    );
    for (id, root) in names {
        let source = json!({
            "project_id": id, "source_id": format!("{id}-note"), "path": format!("{root}\\policy.md"),
            "grant_active": true, "registration_rev": 1, "created_at": STAMP, "updated_at": STAMP,
        });
        let sources = json!({ "data": { "project_id": id, "sources": [source] } });
        fixture.reply(
            &format!("/v1/projects/{id}/sources"),
            Reply::Json(200, sources),
        );
    }
}

/// The Project control: one name when label and ID match, the ID beside a different label, a long
/// name that clips with its tooltip, the open list in both themes, pointer and keyboard selection,
/// Escape with focus kept on the button, and the draft and notes kept by a switch of project.
pub(super) fn project_picker(dir: &Path) {
    let long = "C:\\Work\\A very long project folder name that keeps going past the end of the control and the window";
    let names = [
        ("notes", "C:\\fixture\\notes"),
        ("team-wiki", "C:\\fixture\\Team Wiki"),
        ("long-project", long),
    ];
    scene(
        dir,
        move |fixture| {
            projects_fixture(fixture, &names);
            surfaces(fixture, vec![], vec![], vec![]);
        },
        |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            ui.wait("document.querySelector('[data-k=\"composer-project\"]')");
            // A native select would draw a light list over the Dark theme: this one is ours.
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"composer-project\"]').tagName"),
                "BUTTON"
            );
            assert_eq!(
                ui.text(
                    "document.querySelector('[data-k=\"composer-project\"]').getAttribute('role')"
                ),
                "combobox"
            );
            // Label and ID equal: one name. Different: the label, then the ID.
            assert_eq!(ui.text("document.querySelector('[data-k=\"composer-project\"] .pick-name').textContent"), "notes");
            assert_eq!(
                ui.eval("!!document.querySelector('[data-k=\"composer-project\"] .pick-id')"),
                false
            );
            ui.eval("(() => { const g = document.querySelector('[data-k=\"goal\"]'); g.value = 'Keep this draft'; g.dispatchEvent(new Event('input', { bubbles: true })); })()");
            matrix(ui, "project-picker-closed");

            // Pointer: open, read the options, choose the second.
            ui.click("composer-project");
            ui.wait("document.querySelector('[role=\"listbox\"]')");
            assert_eq!(ui.text("document.querySelector('[data-k=\"composer-project\"]').getAttribute('aria-expanded')"), "true");
            assert_eq!(
                ui.eval("document.querySelectorAll('[role=\"option\"]').length"),
                3
            );
            let ids = ui.text("[...document.querySelectorAll('[role=\"option\"]')].map((o) => o.dataset.value).join('|')");
            assert_eq!(ids, "notes|team-wiki|long-project");
            let names = ui.text("[...document.querySelectorAll('[role=\"option\"] .pick-name')].map((o) => o.textContent).slice(0, 2).join('|')");
            assert_eq!(names, "notes|Team Wiki");
            let list_inside = "(() => { const l = document.querySelector('[role=\"listbox\"]').getBoundingClientRect(); return l.left >= 0 && l.right <= innerWidth && l.top >= 0 && l.bottom <= innerHeight; })()";
            assert_eq!(ui.eval(list_inside), true);
            matrix_open(ui, "project-picker-open");
            // The captures moved focus to the language and theme buttons: a pointer press on an option
            // never takes focus from the control, so put it back as the owner's earlier press did.
            ui.eval("document.querySelector('[data-k=\"composer-project\"]').focus(), true");
            ui.click("composer-project-opt-team-wiki");
            ui.wait("!document.querySelector('[role=\"listbox\"]')");
            assert_eq!(ui.text("document.querySelector('[data-k=\"composer-project\"] .pick-name').textContent"), "Team Wiki");
            assert_eq!(
                ui.text(
                    "document.querySelector('[data-k=\"composer-project\"] .pick-id').textContent"
                ),
                "team-wiki"
            );
            // The draft stays when the project changes.
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Keep this draft"
            );
            ui.wait_focus("composer-project");

            // Keyboard: ArrowDown opens, arrows move, Escape closes and keeps focus on the button.
            let key = |key: &str| {
                ui.eval(&format!("document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true, cancelable: true }})), true"));
            };
            key("ArrowDown");
            ui.wait("document.querySelector('[role=\"listbox\"]')");
            key("ArrowDown");
            ui.wait("document.querySelector('.pick-opt.active')?.dataset.value === 'long-project'");
            key("Escape");
            ui.wait("!document.querySelector('[role=\"listbox\"]')");
            ui.wait_focus("composer-project");
            assert_eq!(ui.text("document.querySelector('[data-k=\"composer-project\"] .pick-name').textContent"), "Team Wiki");
            // Enter chooses the active option.
            key("ArrowDown");
            ui.wait("document.querySelector('[role=\"listbox\"]')");
            key("End");
            key("Enter");
            ui.wait("!document.querySelector('[role=\"listbox\"]')");
            ui.wait("document.querySelector('[data-k=\"composer-project\"]').title.includes('long-project')");
            // The long name clips inside the control and its tooltip keeps the whole name.
            assert_eq!(ui.eval("(() => { const b = document.querySelector('[data-k=\"composer-project\"]').getBoundingClientRect(); return b.right <= innerWidth && b.width <= 380; })()"), true);
            ui.wait_focus("composer-project");
            // An outside press closes the list without a choice.
            ui.click("composer-project");
            ui.wait("document.querySelector('[role=\"listbox\"]')");
            // A full press: the renderer holds its renders from the press to the release.
            ui.eval("(() => { const h = document.querySelector('h1'); h.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })); document.dispatchEvent(new PointerEvent('pointerup', { bubbles: true })); window.dispatchEvent(new Event('blur')); })(), true");
            ui.wait("!document.querySelector('[role=\"listbox\"]')");
            ui.fits(720.0);
            ui.click("composer-project");
            ui.wait("document.querySelector('[role=\"listbox\"]')");
            assert_eq!(ui.eval(list_inside), true);
            ui.fits(720.0);
        },
    );
}

/// The open list in every cell. It stays open while the screen under it changes.
fn matrix_open(ui: &Ui, name: &str) {
    // A cell opens the list again when a re-render closed it, before the capture.
    let folder = std::env::var_os("APOLLO_FRONTEND_CAPTURES").map(std::path::PathBuf::from);
    let was = ui.text("document.documentElement.dataset.theme");
    for lang in ["en", "vi"] {
        for theme in ["light", "dark"] {
            show(ui, lang, theme);
            for width in WIDTHS {
                ui.0.window
                    .set_size(tauri::LogicalSize::new(width, 760.0))
                    .unwrap();
                ui.wait(&format!("window.innerWidth === {width}"));
                if ui.eval("!!document.querySelector('[role=\"listbox\"]')") != true {
                    ui.click("composer-project");
                    ui.wait("document.querySelector('[role=\"listbox\"]')");
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
                let inside = ui.eval("(() => { const l = document.querySelector('[role=\"listbox\"]').getBoundingClientRect(); return l.left >= 0 && l.right <= innerWidth && l.top >= 0 && l.bottom <= innerHeight; })()");
                assert_eq!(
                    inside, true,
                    "open list clipped at {width} px ({lang}, {theme})"
                );
                let colors = ui.text("(() => { const l = document.querySelector('[role=\"listbox\"]'); return getComputedStyle(l).backgroundColor; })()");
                // The list uses the panel colour of the theme: dark in Dark, light in Light.
                let luminance = ui.eval("(() => { const m = getComputedStyle(document.querySelector('[role=\"listbox\"]')).backgroundColor.match(/\\d+/g).map(Number); return (m[0] * 299 + m[1] * 587 + m[2] * 114) / 1000; })()").as_f64().unwrap();
                assert_eq!(
                    luminance < 128.0,
                    theme == "dark",
                    "list colour {colors} in {theme}"
                );
                if let Some(folder) = &folder {
                    std::fs::create_dir_all(folder).unwrap();
                    write_cell(ui, folder, name, width, theme, lang);
                }
            }
        }
    }
    show(ui, "en", &was);
    if ui.eval("!!document.querySelector('[role=\"listbox\"]')") != true {
        ui.click("composer-project");
        ui.wait("document.querySelector('[role=\"listbox\"]')");
    }
}
