//! FD1.2b: the workspace commands of bridge contract 4.8 against a real runner, through the
//! native window. Folder picks come from the native dialog, and the bridge puts the path into the
//! request. Each external folder gets a protected current-user DACL, as Apollo requires (P2).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use apollo_core::documents::{CreateDocument, SelectMode, SelectWorkspace, WorkspaceTarget};
use apollo_desktop::Bridge;
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::workspace::OperationHook;
use base64::Engine as _;
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::common::native::FileDialog;
use crate::common::{apollo_exe, shutdown_service};
use crate::page::{attach, bridge_context, with_bridge, Page, Scenario};

pub const ALL: &[Scenario] = &[
    ("fd12b_fresh_default_needs_one_confirmation", fresh_default),
    (
        "fd12b_returning_profile_and_missing_external",
        missing_external,
    ),
    (
        "fd12b_relocate_progress_cancel_and_backup",
        relocate_and_backup,
    ),
    ("r10a_profile_backup_through_the_bridge", profile_backup),
];

/// Holds the first copied item of an operation until the scenario releases it.
#[derive(Default)]
struct Pause {
    entered: AtomicBool,
    released: Mutex<bool>,
    cv: Condvar,
}

impl Pause {
    fn wait_entered(&self) {
        until("the operation reached its first item", || {
            self.entered.load(Ordering::SeqCst)
        });
    }

    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

impl OperationHook for Pause {
    fn after_copy_item(&self, _operation_id: Uuid, done: u64) {
        if done == 1 {
            self.entered.store(true, Ordering::SeqCst);
            let mut released = self.released.lock().unwrap();
            while !*released {
                released = self.cv.wait(released).unwrap();
            }
        }
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn runner(dir: &Path, hook: Option<Arc<dyn OperationHook>>) -> (Runtime, PathBuf, RunningService) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let metrics = ListenerMetrics {
        workspace_hook: hook,
        ..Default::default()
    };
    let service = runtime
        .block_on(start_service_with_metrics(&root, metrics))
        .unwrap();
    (runtime, root, service)
}

/// A folder with only the current user's ACE, like one Apollo creates.
fn protected(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    apollo_client::profile::win::create_protected_directory(&path).unwrap();
    canon(&path)
}

/// The final path without the verbatim prefix, as the service records a root.
fn canon(path: &Path) -> PathBuf {
    let full = std::fs::canonicalize(path).unwrap();
    let text = full.to_str().unwrap();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text))
}

fn external(path: &Path) -> WorkspaceTarget {
    WorkspaceTarget::External {
        root: path.to_str().unwrap().into(),
    }
}

/// Bind an external workspace and add one document, as an earlier session would have.
fn bind_with_document(service: &RunningService, root: &Path) {
    let select = SelectWorkspace {
        target: external(root),
        mode: SelectMode::Create,
        expected_binding_rev: 0,
    };
    service.workspaces.select("pre-select", &select).unwrap();
    let wiki = service.workspaces.list_collections().unwrap().items[0].collection_id;
    let text = b"# Plan\n\nship\n";
    let create = CreateDocument {
        path: "plan.md".into(),
        slug: None,
        encoding: "base64".into(),
        bytes: base64::engine::general_purpose::STANDARD.encode(text),
        sha256: apollo_core::sources::sha256_hex(text),
    };
    service
        .workspaces
        .create_document(wiki, "pre-doc", &create)
        .unwrap();
}

fn pick(page: &Page, purpose: &str, folder: &Path) -> Value {
    let answer = page.start_invoke("pick_folder", json!({ "purpose": purpose }));
    FileDialog::wait().choose(folder.to_str().unwrap());
    let pick = page.answer(answer)["ok"].take();
    assert!(pick["pick_id"].is_string(), "{pick}");
    pick
}

/// Create an intent, send it once and return the settled `data`.
fn settle(page: &Page, kind: &str, payload: Value) -> Value {
    let view = page.ok("intent_create", json!({ "kind": kind, "payload": payload }));
    assert_eq!(view["state"], "ready", "{view}");
    assert_no_path(&view["summary"]);
    let sent = page.ok("intent_send", json!({ "intent_id": view["intent_id"] }));
    assert_eq!(sent["state"], "settled", "{sent}");
    let again = page.ok("intent_send", json!({ "intent_id": view["intent_id"] }));
    assert_eq!(again, sent, "a settled intent answers without a request");
    page.ok("intent_discard", json!({ "intent_id": view["intent_id"] }));
    sent["data"].clone()
}

/// Intent summaries carry display names only.
fn assert_no_path(summary: &Value) {
    let text = summary.to_string();
    assert!(
        !text.contains(":\\\\"),
        "a path reached the renderer: {text}"
    );
}

fn wait_operation(page: &Page, operation_id: &Value) -> Value {
    let args = json!({ "operation_id": operation_id });
    let mut last = Value::Null;
    until("the operation settled", || {
        last = page.data("workspace_operation_get", args.clone());
        last["state"] != "running"
    });
    last
}

/// The CLI reads the same status through the same route.
fn cli_status(root: &Path) -> Value {
    let out = std::process::Command::new(apollo_exe())
        .arg("--data-dir")
        .arg(root)
        .args(["workspace", "status"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["data"].take()
}

fn same_binding(desktop: &Value, cli: &Value) {
    for field in [
        "state",
        "setup",
        "binding_rev",
        "workspace_id",
        "kind",
        "root",
        "previous",
    ] {
        assert_eq!(desktop[field], cli[field], "{field}: {desktop} vs {cli}");
    }
}

fn fresh_default(dir: &Path) {
    let (runtime, root, service) = runner(dir, None);
    let generation = runtime.block_on(attach(&root));
    let bridge = Bridge::new(generation);
    let data_root = root.clone();
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let view = page.ok("attach_get", json!({}));
        assert_eq!(view["features"]["workspace"], true, "{view}");
        assert_ne!(view["features"]["documents"], true, "Files stays gated");

        let status = page.data("workspace_get", json!({}));
        assert_eq!(
            (&status["state"], &status["setup"], &status["binding_rev"]),
            (&json!("unselected"), &json!("first_use"), &json!(0)),
            "{status}"
        );
        same_binding(&status, &cli_status(&data_root));
        assert!(
            !data_root.join("workspace").exists(),
            "a read creates nothing"
        );

        let portable = json!({ "kind": "portable_default" });
        let check = page.data("workspace_check", json!({ "target": portable }));
        assert_eq!(check["verdict"], "create", "{check}");
        assert!(
            !data_root.join("workspace").exists(),
            "a check creates nothing"
        );

        // A pick serves only its purpose, and a target never carries a path.
        let path = json!({ "kind": "external", "root": "C:\\elsewhere" });
        let refused = page.error("workspace_check", json!({ "target": path }));
        assert_eq!(refused["code"], "invalid_request");
        let unknown = json!({ "kind": "external", "pick_id": Uuid::new_v4() });
        let refused = page.error("workspace_check", json!({ "target": unknown }));
        assert_eq!(refused["code"], "pick_expired");

        // The one confirmation.
        let payload = json!({ "target": portable, "mode": "create", "expected_binding_rev": 0 });
        let selected = settle(&page, "workspace_select", payload.clone());
        assert_eq!(selected["binding_rev"], 1, "{selected}");
        let status = page.data("workspace_get", json!({}));
        assert_eq!(
            (&status["state"], &status["setup"], &status["kind"]),
            (
                &json!("ready"),
                &json!("complete"),
                &json!("portable_default")
            ),
            "{status}"
        );
        same_binding(&status, &cli_status(&data_root));

        // A stale binding revision is a definite refusal: the intent is gone and nothing changes.
        let view = page.ok(
            "intent_create",
            json!({ "kind": "workspace_select", "payload": payload }),
        );
        let sent = page.ok("intent_send", json!({ "intent_id": view["intent_id"] }));
        assert_eq!(sent["state"], "rejected", "{sent}");
        assert_eq!(sent["error"]["code"], "binding_conflict", "{sent}");
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
        assert_eq!(page.data("workspace_get", json!({}))["binding_rev"], 1);
    });
    runtime.block_on(shutdown_service(service));
}

fn missing_external(dir: &Path) {
    let first = protected(dir, "Sổ tay");
    let (runtime, root, service) = runner(dir, None);
    bind_with_document(&service, &first);
    let generation = runtime.block_on(attach(&root));
    let bridge = Bridge::new(generation);
    let data_root = root.clone();
    let moved = dir.join("Sổ tay mới");
    let project = protected(dir, "project");
    with_bridge(&root, bridge_context(), bridge, move |page| {
        // A returning profile enters with its binding and no first-use question.
        let status = page.data("workspace_get", json!({}));
        assert_eq!(
            (&status["state"], &status["setup"], &status["kind"]),
            (&json!("ready"), &json!("complete"), &json!("external")),
            "{status}"
        );
        assert_eq!(status["root"], first.to_str().unwrap());

        std::fs::rename(&first, &moved).unwrap();
        let status = page.data("workspace_get", json!({}));
        assert_eq!(
            (&status["state"], &status["reason"]),
            (&json!("unavailable"), &json!("missing")),
            "{status}"
        );
        same_binding(&status, &cli_status(&data_root));

        // Locate needs a workspace pick. A project pick does not serve it.
        let project_pick = pick(&page, "project", &project);
        let wrong = json!({ "kind": "workspace_locate",
            "payload": { "pick_id": project_pick["pick_id"], "expected_binding_rev": 1 } });
        assert_eq!(
            page.error("intent_create", wrong)["code"],
            "invalid_request"
        );
        let found = pick(&page, "workspace", &moved);
        assert_eq!(found["display_name"], "Sổ tay mới");
        let target = json!({ "kind": "external", "pick_id": found["pick_id"] });
        let check = page.data("workspace_check", json!({ "target": target }));
        assert_eq!(
            (&check["verdict"], &check["existing"]),
            (&json!("reuse"), &json!("own")),
            "{check}"
        );
        // A workspace pick does not register a project.
        let wrong = json!({ "kind": "register_project",
            "payload": { "project_id": "p", "pick_id": found["pick_id"], "grant_read": true } });
        assert_eq!(
            page.error("intent_create", wrong)["code"],
            "invalid_request"
        );

        let payload = json!({ "pick_id": found["pick_id"], "expected_binding_rev": 1 });
        settle(&page, "workspace_locate", payload);
        let status = page.data("workspace_get", json!({}));
        assert_eq!(status["state"], "ready", "{status}");
        let moved = canon(&moved);
        assert_eq!(status["root"], moved.to_str().unwrap());
        same_binding(&status, &cli_status(&data_root));
    });
    runtime.block_on(shutdown_service(service));
}

fn relocate_and_backup(dir: &Path) {
    let source = protected(dir, "source");
    let target = protected(dir, "target");
    let second = protected(dir, "second target");
    let backups = protected(dir, "backups");
    let pause = Arc::new(Pause::default());
    let hook: Arc<dyn OperationHook> = pause.clone();
    let (runtime, root, service) = runner(dir, Some(hook));
    bind_with_document(&service, &source);
    let generation = runtime.block_on(attach(&root));
    let bridge = Bridge::new(generation);
    let data_root = root.clone();
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let chosen = pick(&page, "workspace", &target);
        let to = json!({ "kind": "external", "pick_id": chosen["pick_id"] });
        let check = page.data("workspace_check", json!({ "target": to }));
        assert_eq!(check["verdict"], "create", "{check}");

        let payload = json!({ "target": to, "expected_binding_rev": 1 });
        let operation = settle(&page, "workspace_relocate", payload);
        assert_eq!(
            (&operation["kind"], &operation["state"]),
            (&json!("relocate"), &json!("running")),
            "{operation}"
        );
        pause.wait_entered();

        // Progress while the copy runs.
        let status = page.data("workspace_get", json!({}));
        assert_eq!(status["state"], "busy", "{status}");
        assert_eq!(
            status["operation"]["operation_id"],
            operation["operation_id"]
        );
        same_binding(&status, &cli_status(&data_root));
        let id = json!({ "operation_id": operation["operation_id"] });
        let running = page.data("workspace_operation_get", id.clone());
        assert_eq!(running["state"], "running", "{running}");
        assert!(running["phase"].is_string(), "{running}");

        // Cancellation waits for the copy to stop, then keeps the source.
        let cancel = page.start_invoke("workspace_operation_cancel", id.clone());
        std::thread::sleep(Duration::from_millis(200));
        pause.release();
        let cancelled = page.answer(cancel);
        assert_eq!(cancelled["ok"]["data"]["state"], "cancelled", "{cancelled}");
        let status = page.data("workspace_get", json!({}));
        assert_eq!(
            (&status["state"], &status["binding_rev"]),
            (&json!("ready"), &json!(1)),
            "{status}"
        );
        assert_eq!(status["root"], source.to_str().unwrap());

        // A cancelled target keeps its staging bytes, so it is not empty (documents 2.5 rule 8).
        let check = page.data("workspace_check", json!({ "target": to }));
        assert_eq!(
            (&check["verdict"], &check["reason"]),
            (&json!("rejected"), &json!("not_empty")),
            "{check}"
        );
        let chosen = pick(&page, "workspace", &second);
        let to = json!({ "kind": "external", "pick_id": chosen["pick_id"] });
        let payload = json!({ "target": to, "expected_binding_rev": 1 });
        let operation = settle(&page, "workspace_relocate", payload);
        let done = wait_operation(&page, &operation["operation_id"]);
        assert_eq!(done["state"], "committed", "{done}");
        let status = page.data("workspace_get", json!({}));
        assert_eq!(
            (&status["state"], &status["binding_rev"]),
            (&json!("ready"), &json!(2)),
            "{status}"
        );
        assert_eq!(status["root"], second.to_str().unwrap());
        same_binding(&status, &cli_status(&data_root));

        // A backup plan needs a backup destination pick, then the reviewed size.
        let wrong = page.error(
            "workspace_backup_plan",
            json!({ "pick_id": chosen["pick_id"] }),
        );
        assert_eq!(wrong["code"], "invalid_request");
        let destination = pick(&page, "backup_destination", &backups);
        let plan = page.data(
            "workspace_backup_plan",
            json!({ "pick_id": destination["pick_id"] }),
        );
        assert_eq!(plan["requires_review"], true, "{plan}");
        let payload = json!({ "plan_id": plan["plan_id"], "reviewed_bytes": plan["bytes"] });
        let operation = settle(&page, "workspace_backup", payload);
        let done = wait_operation(&page, &operation["operation_id"]);
        assert_eq!(done["state"], "committed", "{done}");
    });
    runtime.block_on(shutdown_service(service));
}

/// R1.0a: the Settings backup through the bridge against a real runner. The destination comes from
/// a `backup_destination` pick, the external workspace needs its reviewed size, and the operation
/// is followed with `profile_backup_get` until the manifest is written.
fn profile_backup(dir: &Path) {
    let source = protected(dir, "source");
    let backups = protected(dir, "profile backups");
    let (runtime, root, service) = runner(dir, None);
    bind_with_document(&service, &source);
    let generation = runtime.block_on(attach(&root));
    let bridge = Bridge::new(generation);
    let folder = backups.clone();
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let workspace_pick = pick(&page, "workspace", &source);
        let wrong = page.error(
            "profile_backup_plan",
            json!({ "pick_id": workspace_pick["pick_id"], "include_workspace": false }),
        );
        assert_eq!(wrong["code"], "invalid_request");
        let destination = pick(&page, "backup_destination", &folder);
        let without = page.data(
            "profile_backup_plan",
            json!({ "pick_id": destination["pick_id"], "include_workspace": false }),
        );
        assert_eq!(
            (&without["workspace"]["state"], &without["requires_review"]),
            (&json!("not_included"), &json!(false)),
            "{without}"
        );
        let plan = page.data(
            "profile_backup_plan",
            json!({ "pick_id": destination["pick_id"], "include_workspace": true }),
        );
        assert_eq!(plan["requires_review"], true, "{plan}");
        let payload = json!({ "plan_id": plan["plan_id"], "reviewed_bytes": plan["bytes"] });
        let operation = settle(&page, "profile_backup", payload);
        let args = json!({ "operation_id": operation["operation_id"] });
        let mut done = Value::Null;
        until("the profile backup settled", || {
            done = page.data("profile_backup_get", args.clone());
            done["state"] != "running"
        });
        assert_eq!(done["state"], "committed", "{done}");
        let name = done["backup_name"].as_str().unwrap();
        assert!(folder.join(name).join("profile-manifest.json").is_file());
        assert!(!folder.join(name).join("credentials").exists());
    });
    runtime.block_on(shutdown_service(service));
}
