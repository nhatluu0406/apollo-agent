#![cfg(windows)]
//! R1.0a: profile backup through the service and offline restore on disposable profiles
//! (`contracts/v1/profile-backup.md`). Fixtures are synthetic; no owner data is touched.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use apollo_client::ApiClient;
use apollo_core::backup::{
    ProfileBackupManifest, ProfileRestoreReport, RestoreRefusal, RestoredWorkspaceState,
    MANIFEST_NAME,
};
use apollo_core::documents::{
    CollectionRole, CreateDocument, SelectMode, SelectWorkspace, UnavailableReason, WorkspaceState,
    WorkspaceTarget,
};
use apollo_core::wire::{RunState, Submit};
use apollo_service::backup::{restore, BackupHook, RestoreRequest};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::executor::{ExecutionHooks, ExecutorConfig};
use apollo_service::workspace::fsops;
use base64::Engine as _;
use reqwest::Method;
use serde_json::{json, Value};
use uuid::Uuid;

const PROJECT: &str = "policies";

fn canon(p: &Path) -> PathBuf {
    let c = std::fs::canonicalize(p).unwrap();
    PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

struct Rig {
    _dir: tempfile::TempDir,
    base: PathBuf,
    data: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let protected = dir.path().join("root");
        apollo_client::profile::win::create_protected_directory(&protected).unwrap();
        let base = canon(&protected);
        std::fs::create_dir_all(base.join("backups")).unwrap();
        let scope = base.join("scope");
        std::fs::create_dir_all(&scope).unwrap();
        std::fs::write(scope.join("old.md"), "# Old\n\nRetention: 30 days\n").unwrap();
        std::fs::write(scope.join("new.md"), "# New\n\nRetention: 90 days\n").unwrap();
        Self {
            data: base.join("data"),
            base,
            _dir: dir,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.base.join(rel)
    }
}

/// Blocks a comparison run while it is `running`, so the profile has active work.
#[derive(Default)]
struct Gate {
    state: Mutex<(bool, bool)>,
    cv: Condvar,
}

impl Gate {
    fn release(&self) {
        self.state.lock().unwrap().1 = true;
        self.cv.notify_all();
    }
    fn entered(&self) -> bool {
        self.state.lock().unwrap().0
    }
}

struct Hooks(Arc<Gate>);

impl ExecutionHooks for Hooks {
    fn before_compare(&self, _run_id: Uuid) {
        let mut s = self.0.state.lock().unwrap();
        s.0 = true;
        self.0.cv.notify_all();
        while !s.1 {
            s = self.0.cv.wait(s).unwrap();
        }
    }
}

/// Holds the first backup after its first copied file until released.
#[derive(Default)]
struct HoldBackup {
    gate: Gate,
}

impl BackupHook for HoldBackup {
    fn after_backup_file(&self, _id: Uuid, _done: u64) {
        let mut s = self.gate.state.lock().unwrap();
        s.0 = true;
        while !s.1 {
            s = self.gate.cv.wait(s).unwrap();
        }
    }
}

struct FailAfter(u64);

impl BackupHook for FailAfter {
    fn after_restore_file(&self, done: u64) -> std::io::Result<()> {
        if done >= self.0 {
            return Err(std::io::Error::other("injected restore failure"));
        }
        Ok(())
    }
}

async fn start_gated(
    data: &Path,
    gate: Arc<Gate>,
    hold: Option<Arc<HoldBackup>>,
) -> RunningService {
    start_service_with_metrics(
        data,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                hooks: Some(Arc::new(Hooks(gate)) as Arc<dyn ExecutionHooks>),
                ..ExecutorConfig::default()
            },
            backup_hook: hold.map(|h| h as Arc<dyn BackupHook>),
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap()
}

fn provision(svc: &RunningService, rig: &Rig) {
    svc.store
        .register_fixture_project_with_scope(PROJECT, &rig.path("scope"))
        .unwrap();
    for (id, file) in [("old", "old.md"), ("new", "new.md")] {
        svc.store
            .register_fixture_source(PROJECT, id, Some(file))
            .unwrap();
    }
}

async fn call(
    client: &ApiClient,
    method: Method,
    path: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    client
        .raw_at_version(
            method,
            path,
            client.negotiated_version(),
            key,
            body.map(|b| serde_json::to_vec(&b).unwrap()),
        )
        .await
        .unwrap()
}

async fn plan(client: &ApiClient, destination: &Path, include: bool) -> (u16, Value) {
    call(
        client,
        Method::POST,
        "/v1/profile/backup-plans",
        None,
        Some(json!({ "destination_root": destination.to_string_lossy(), "include_workspace": include })),
    )
    .await
}

async fn create(
    client: &ApiClient,
    key: &str,
    plan: &Value,
    reviewed: Option<u64>,
) -> (u16, Value) {
    let mut body = json!({ "plan_id": plan["data"]["plan_id"] });
    if let Some(n) = reviewed {
        body["reviewed_bytes"] = json!(n);
    }
    call(
        client,
        Method::POST,
        "/v1/profile/backups",
        Some(key),
        Some(body),
    )
    .await
}

async fn wait_backup(client: &ApiClient, op: &Value) -> Value {
    let id = op["data"]["operation_id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (status, v) = call(
            client,
            Method::GET,
            &format!("/v1/profile/backups/{id}"),
            None,
            None,
        )
        .await;
        assert_eq!(status, 200, "{v}");
        if v["data"]["state"] != "running" {
            return v["data"].clone();
        }
        assert!(Instant::now() < deadline, "backup did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Plans and runs one backup, returning the backup folder.
async fn backup(client: &ApiClient, destination: &Path, include: bool, key: &str) -> PathBuf {
    let (status, p) = plan(client, destination, include).await;
    assert_eq!(status, 200, "{p}");
    let reviewed = p["data"]["requires_review"]
        .as_bool()
        .unwrap()
        .then(|| p["data"]["bytes"].as_u64().unwrap());
    let (status, op) = create(client, key, &p, reviewed).await;
    assert_eq!(status, 200, "{op}");
    let done = wait_backup(client, &op).await;
    assert_eq!(done["state"], "committed", "{done}");
    destination.join(done["backup_name"].as_str().unwrap())
}

fn manifest(folder: &Path) -> ProfileBackupManifest {
    serde_json::from_slice(&std::fs::read(folder.join(MANIFEST_NAME)).unwrap()).unwrap()
}

fn write_manifest(folder: &Path, m: &ProfileBackupManifest) {
    std::fs::write(
        folder.join(MANIFEST_NAME),
        serde_json::to_vec_pretty(m).unwrap(),
    )
    .unwrap();
}

fn listing(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let rel = e
                .path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
                out.insert(format!("{rel}/"));
            } else {
                out.insert(rel);
            }
        }
    }
    out
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

fn restore_into(
    backup: &Path,
    data: &Path,
    ws: Option<&Path>,
) -> Result<ProfileRestoreReport, RestoreRefusal> {
    restore(
        &RestoreRequest {
            backup,
            data_dir: data,
            workspace_root: ws,
        },
        None,
    )
    .map_err(|e| e.reason)
}

fn select(svc: &RunningService, target: WorkspaceTarget) {
    svc.workspaces
        .select(
            "ws",
            &SelectWorkspace {
                target,
                mode: SelectMode::Create,
                expected_binding_rev: 0,
            },
        )
        .unwrap();
}

fn wiki_doc(svc: &RunningService, path: &str, body: &str) -> Uuid {
    let wiki = svc
        .workspaces
        .list_collections()
        .unwrap()
        .items
        .into_iter()
        .find(|c| c.role == CollectionRole::Wiki)
        .unwrap()
        .collection_id;
    svc.workspaces
        .create_document(
            wiki,
            &format!("doc-{path}"),
            &CreateDocument {
                path: path.into(),
                slug: None,
                encoding: "base64".into(),
                bytes: base64::engine::general_purpose::STANDARD.encode(body.as_bytes()),
                sha256: fsops::sha256_hex(body.as_bytes()),
            },
        )
        .unwrap()
        .document_id
}

fn meta(data: &Path, key: &str) -> Option<String> {
    let conn = rusqlite::Connection::open(data.join("state.sqlite")).unwrap();
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_refuses_busy_work_then_restores_a_portable_profile_exactly() {
    let rig = Rig::new();
    let gate = Arc::new(Gate::default());
    let svc = start_gated(&rig.data, gate.clone(), None).await;
    provision(&svc, &rig);
    select(&svc, WorkspaceTarget::PortableDefault);
    let doc = wiki_doc(&svc, "home.md", "# Home\n\nRestored bytes.\n");
    // Material the backup must leave out, and the preference it must keep.
    for (rel, bytes) in [
        ("credentials/c1.bin", &b"dpapi"[..]),
        ("logs/runner.log", b"log line"),
        ("webview/EBWebView/x", b"webview"),
        ("staging/tmp.part", b"partial"),
    ] {
        let p = rig.data.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        write_setup(&p, bytes);
    }
    write_setup(
        &rig.data.join("diagnostics.pref"),
        b"{\"level\":\"standard\"}",
    );
    svc.store
        .exec_put_budget_scope("scope-a", 1, None, None, None)
        .unwrap();
    svc.store
        .exec_put_connection("conn-a", "openai.api.responses", "scope-a", true)
        .unwrap();
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .unwrap()
        .data;
    assert_eq!(caps.features.get("profile_backup"), Some(&true));

    // Active work: the backup is refused and nothing is written.
    let admitted = client
        .submit_task(
            "run-1",
            &Submit {
                project_id: PROJECT.into(),
                goal: "Compare retention".into(),
                source_ids: vec!["old".into(), "new".into()],
            },
        )
        .await
        .unwrap()
        .data
        .run_id;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !gate.entered() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let dest = rig.path("backups");
    let (status, p) = plan(&client, &dest, false).await;
    assert_eq!(status, 200, "{p}");
    assert_eq!(p["data"]["workspace"]["state"], "included");
    assert_eq!(p["data"]["workspace"]["kind"], "portable_default");
    assert_eq!(p["data"]["requires_review"], false);
    assert_eq!(
        p["data"]["excluded"],
        json!(["credentials", "logs", "runtime", "webview", "staging"])
    );
    let (status, busy) = create(&client, "b-1", &p, None).await;
    assert_eq!(status, 409, "{busy}");
    assert_eq!(busy["error"]["code"], "backup_busy");
    assert_eq!(busy["error"]["details"]["reason"], "active_runs");
    assert!(std::fs::read_dir(&dest).unwrap().next().is_none());
    // The run was not stopped by the refusal.
    assert_eq!(
        client.get_run(admitted).await.unwrap().data.state,
        RunState::Running
    );
    gate.release();
    let run = client.wait_for_run(admitted).await.unwrap();
    assert_eq!(run.state, RunState::Succeeded);
    let run = client.get_run(admitted).await.unwrap().data;
    let outcome = run.outcome.clone().unwrap();
    let report_ref = outcome.report.clone().unwrap().ref_id;
    let evidence_ref = outcome.evidence[0].ref_id;
    let artifact_path = format!("/v1/runs/{admitted}/artifacts/{report_ref}");
    let evidence_path = format!("/v1/runs/{admitted}/evidence/{evidence_ref}");
    let (_, artifact_before) = call(&client, Method::GET, &artifact_path, None, None).await;
    let (_, evidence_before) = call(&client, Method::GET, &evidence_path, None, None).await;
    let content_before = svc.workspaces.content(doc, 1, None).unwrap();

    // Idle: the backup runs, replays by key and refuses a reused key with another body.
    let folder = {
        let (_, p) = plan(&client, &dest, false).await;
        let (status, op) = create(&client, "b-2", &p, None).await;
        assert_eq!(status, 200, "{op}");
        let (status, again) = create(&client, "b-2", &p, None).await;
        assert_eq!(status, 200);
        assert_eq!(again["data"]["operation_id"], op["data"]["operation_id"]);
        let (status, conflict) = create(&client, "b-2", &p, Some(1)).await;
        assert_eq!(status, 409, "{conflict}");
        let done = wait_backup(&client, &op).await;
        assert_eq!(done["state"], "committed", "{done}");
        assert_eq!(done["bytes_done"], done["bytes_total"]);
        dest.join(done["backup_name"].as_str().unwrap())
    };
    let files = listing(&folder);
    for absent in [
        "credentials/",
        "logs/",
        "webview/",
        "staging/",
        "runtime/",
        "profile.json",
    ] {
        assert!(!files.contains(absent), "{absent} leaked: {files:?}");
    }
    assert!(files
        .iter()
        .all(|f| !f.ends_with("-wal") && !f.ends_with("-shm")));
    assert!(files.contains("diagnostics.pref"));
    assert!(files.contains("workspace/working/files/wiki/home.md"));
    let m = manifest(&folder);
    m.check().unwrap();
    let text = std::fs::read_to_string(folder.join(MANIFEST_NAME)).unwrap();
    let sid = apollo_client::profile::win::current_user_sid_string().unwrap();
    assert!(!text.contains(&sid), "the manifest records the account");
    assert!(!text.contains(&*rig.base.to_string_lossy().replace('\\', "\\\\")));
    let profile_id = svc.profile_id;
    let old_copy = svc.workspaces.status().unwrap().copy_id.unwrap();
    svc.shutdown().await.unwrap();

    // Restore into a fresh folder, then start a runner on it.
    let restored = rig.path("restored");
    let report = restore_into(&folder, &restored, None).unwrap();
    assert_eq!(report.profile_id, profile_id);
    assert_eq!(report.workspace.state, RestoredWorkspaceState::Restored);
    assert_eq!(report.credential_required, 1);
    assert_eq!(
        meta(&restored, "schedules_restore_state").as_deref(),
        Some("paused")
    );
    assert_eq!(
        meta(&restored, "restored_backup_id"),
        Some(m.backup_id.to_string())
    );
    assert_eq!(
        std::fs::read(restored.join("diagnostics.pref")).unwrap(),
        b"{\"level\":\"standard\"}"
    );
    for absent in ["credentials", "logs", "webview"] {
        assert!(!restored.join(absent).exists(), "{absent}");
    }
    let svc = start_service(&restored).await.unwrap();
    assert_eq!(svc.profile_id, profile_id);
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Ready);
    assert_ne!(status.copy_id, Some(old_copy));
    assert_eq!(
        status.root.as_deref(),
        Some(fsops::normalize(&restored.join("workspace")).as_str())
    );
    assert_eq!(
        svc.workspaces.content(doc, 1, None).unwrap(),
        content_before
    );
    let client = ApiClient::connect(&restored).await.unwrap();
    let (_, artifact_after) = call(&client, Method::GET, &artifact_path, None, None).await;
    let (_, evidence_after) = call(&client, Method::GET, &evidence_path, None, None).await;
    assert_eq!(artifact_after["data"], artifact_before["data"]);
    assert_eq!(evidence_after["data"], evidence_before["data"]);
    let conn = svc.store.exec_get_connection("conn-a").unwrap().unwrap();
    assert!(
        !conn.credential_configured,
        "a restored connection needs its credential again"
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_backup_refuses_a_second_and_workspace_writes_wait() {
    let rig = Rig::new();
    let hold = Arc::new(HoldBackup::default());
    let svc = start_gated(&rig.data, Arc::new(Gate::default()), Some(hold.clone())).await;
    select(&svc, WorkspaceTarget::PortableDefault);
    wiki_doc(&svc, "a.md", "# A\n");
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let dest = rig.path("backups");
    let (_, p) = plan(&client, &dest, false).await;
    let (status, op) = create(&client, "b-1", &p, None).await;
    assert_eq!(status, 200, "{op}");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !hold.gate.entered() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (_, p2) = plan(&client, &dest, false).await;
    let (status, busy) = create(&client, "b-2", &p2, None).await;
    assert_eq!(status, 409, "{busy}");
    assert_eq!(busy["error"]["details"]["reason"], "backup_running");
    // Copying happens after the consistency point: a document write is not blocked by it.
    wiki_doc(&svc, "b.md", "# B\n");
    hold.gate.release();
    let done = wait_backup(&client, &op).await;
    assert_eq!(done["state"], "committed");
    let m = manifest(&dest.join(done["backup_name"].as_str().unwrap()));
    assert!(m
        .files
        .iter()
        .any(|f| f.path == "workspace/working/files/wiki/a.md"));
    assert!(
        !m.files
            .iter()
            .any(|f| f.path == "workspace/working/files/wiki/b.md"),
        "work after the consistency point is not in the backup"
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_external_workspace_needs_review_and_a_new_root_and_never_writes_back() {
    let rig = Rig::new();
    let svc = start_service(&rig.data).await.unwrap();
    let external = rig.path("external-ws");
    select(
        &svc,
        WorkspaceTarget::External {
            root: external.to_string_lossy().into_owned(),
        },
    );
    let doc = wiki_doc(&svc, "notes.md", "# Notes\n");
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let dest = rig.path("backups");

    let (_, without) = plan(&client, &dest, false).await;
    assert_eq!(without["data"]["workspace"]["state"], "not_included");
    assert_eq!(without["data"]["requires_review"], false);
    let (_, with) = plan(&client, &dest, true).await;
    assert_eq!(with["data"]["workspace"]["state"], "included");
    assert_eq!(with["data"]["requires_review"], true);
    let (status, refused) = create(&client, "r-1", &with, None).await;
    assert_eq!(status, 400, "{refused}");
    let included = backup(&client, &dest, true, "r-2").await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let excluded = backup(&client, &dest, false, "r-3").await;
    let content = svc.workspaces.content(doc, 1, None).unwrap();
    svc.shutdown().await.unwrap();
    let before = listing(&external);

    // Included: a new root is required and receives the bytes.
    assert_eq!(
        restore_into(&included, &rig.path("r1"), None).unwrap_err(),
        RestoreRefusal::WorkspaceRootRequired
    );
    assert!(!rig.path("r1").exists());
    let new_root = rig.path("new-ws");
    let report = restore_into(&included, &rig.path("r1"), Some(&new_root)).unwrap();
    assert_eq!(report.workspace.state, RestoredWorkspaceState::Restored);
    let svc = start_service(&rig.path("r1")).await.unwrap();
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Ready);
    assert_eq!(
        status.root.as_deref(),
        Some(fsops::normalize(&new_root).as_str())
    );
    assert_eq!(svc.workspaces.content(doc, 1, None).unwrap(), content);
    svc.shutdown().await.unwrap();

    // Not included: the old root stays untouched and needs an explicit Locate.
    assert_eq!(
        restore_into(&excluded, &rig.path("r2"), Some(&rig.path("other"))).unwrap_err(),
        RestoreRefusal::WorkspaceRootInvalid
    );
    let report = restore_into(&excluded, &rig.path("r2"), None).unwrap();
    assert_eq!(report.workspace.state, RestoredWorkspaceState::NotIncluded);
    let svc = start_service(&rig.path("r2")).await.unwrap();
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Unavailable);
    assert_eq!(status.reason, Some(UnavailableReason::MarkerMismatch));
    svc.shutdown().await.unwrap();
    assert_eq!(
        listing(&external),
        before,
        "restore wrote to the original root"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restore_refuses_bad_backups_and_destinations_before_writing() {
    let rig = Rig::new();
    let svc = start_service(&rig.data).await.unwrap();
    select(&svc, WorkspaceTarget::PortableDefault);
    wiki_doc(&svc, "a.md", "# A\n\nbody\n");
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let good = backup(&client, &rig.path("backups"), false, "k").await;
    svc.shutdown().await.unwrap();

    let mut n = 0;
    let mut check = |name: &str, mutate: &dyn Fn(&Path), want: RestoreRefusal| {
        n += 1;
        let copy = rig.path(&format!("bad-{n}"));
        copy_tree(&good, &copy);
        mutate(&copy);
        let dest = rig.path(&format!("dest-{n}"));
        assert_eq!(
            restore_into(&copy, &dest, None).unwrap_err(),
            want,
            "{name}"
        );
        assert!(!dest.exists(), "{name} wrote to the destination");
    };
    check(
        "newer schema",
        &|c| {
            let mut m = manifest(c);
            m.schema_version = apollo_core::DB_SCHEMA_VERSION + 1;
            write_manifest(c, &m);
        },
        RestoreRefusal::NewerSchema,
    );
    check(
        "unknown format",
        &|c| {
            let mut m = manifest(c);
            m.format_version = 2;
            write_manifest(c, &m);
        },
        RestoreRefusal::UnknownFormat,
    );
    check(
        "duplicate key",
        &|c| {
            let text = std::fs::read_to_string(c.join(MANIFEST_NAME)).unwrap();
            let text = text.replacen('{', "{\"format\": \"apollo.profile-backup\",", 1);
            std::fs::write(c.join(MANIFEST_NAME), text).unwrap();
        },
        RestoreRefusal::MalformedManifest,
    );
    check(
        "escaping path",
        &|c| {
            let mut m = manifest(c);
            m.files[1].path = "evidence/../credentials/x".into();
            write_manifest(c, &m);
        },
        RestoreRefusal::MalformedPath,
    );
    check(
        "unexpected file",
        &|c| std::fs::write(c.join("extra.md"), b"x").unwrap(),
        RestoreRefusal::UnexpectedFile,
    );
    check(
        "missing file",
        &|c| std::fs::remove_file(c.join("workspace/working/files/wiki/a.md")).unwrap(),
        RestoreRefusal::MissingFile,
    );
    check(
        "digest",
        &|c| {
            let p = c.join("workspace/working/files/wiki/a.md");
            let mut b = std::fs::read(&p).unwrap();
            b[0] ^= 1;
            std::fs::write(p, b).unwrap();
        },
        RestoreRefusal::DigestMismatch,
    );
    check(
        "corrupt store with a matching digest",
        &|c| {
            let p = c.join("state.sqlite");
            let mut b = std::fs::read(&p).unwrap();
            // Break the database header: the digest is updated, the store is not readable.
            for x in &mut b[..16] {
                *x = 0xff;
            }
            std::fs::write(&p, &b).unwrap();
            let mut m = manifest(c);
            let f = m
                .files
                .iter_mut()
                .find(|f| f.path == "state.sqlite")
                .unwrap();
            f.sha256 = fsops::sha256_hex(&b);
            write_manifest(c, &m);
        },
        RestoreRefusal::IntegrityFailed,
    );
    check(
        "mismatched pair",
        &|c| {
            let mut m = manifest(c);
            m.workspace.copy_id = Some(Uuid::new_v4());
            write_manifest(c, &m);
        },
        RestoreRefusal::MismatchedPair,
    );
    check(
        "reparse point",
        &|c| {
            let target = c.parent().unwrap().join("junction-target");
            std::fs::create_dir_all(&target).unwrap();
            let link = c.join("workspace").join("link");
            let ok = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "junction");
        },
        RestoreRefusal::ReparsePoint,
    );

    // Destinations: a non-empty folder and a folder overlapping the backup.
    let full = rig.path("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("keep.txt"), b"owner file").unwrap();
    assert_eq!(
        restore_into(&good, &full, None).unwrap_err(),
        RestoreRefusal::DestinationNotEmpty
    );
    assert_eq!(std::fs::read(full.join("keep.txt")).unwrap(), b"owner file");
    assert_eq!(
        restore_into(&good, &good.join("inside"), None).unwrap_err(),
        RestoreRefusal::DestinationInvalid
    );
    assert_eq!(
        restore_into(&good, Path::new("relative\\data"), None).unwrap_err(),
        RestoreRefusal::DestinationInvalid
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_restore_leaves_no_usable_profile_and_keeps_existing_folders() {
    let rig = Rig::new();
    let svc = start_service(&rig.data).await.unwrap();
    select(&svc, WorkspaceTarget::PortableDefault);
    wiki_doc(&svc, "a.md", "# A\n");
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let good = backup(&client, &rig.path("backups"), false, "k").await;
    svc.shutdown().await.unwrap();
    let before = listing(&good);

    // A preexisting empty destination stays, and stays empty.
    let open = rig.path("open-dest");
    std::fs::create_dir_all(&open).unwrap();
    assert_eq!(
        restore_into(&good, &open, None).unwrap_err(),
        RestoreRefusal::DestinationInvalid,
        "an existing folder must already be private"
    );
    let dest = rig.path("empty-dest");
    apollo_client::profile::win::create_protected_directory(&dest).unwrap();
    for after in [1, 3] {
        let err = restore(
            &RestoreRequest {
                backup: &good,
                data_dir: &dest,
                workspace_root: None,
            },
            Some(&FailAfter(after)),
        )
        .unwrap_err();
        assert_eq!(err.reason, RestoreRefusal::WriteFailed);
        assert!(dest.is_dir());
        assert!(
            std::fs::read_dir(&dest).unwrap().next().is_none(),
            "a half restore was left behind: {:?}",
            listing(&dest)
        );
    }
    assert_eq!(listing(&good), before, "the backup changed");
    // Recovery: the same destination restores cleanly afterwards.
    restore_into(&good, &dest, None).unwrap();
    let svc = start_service(&dest).await.unwrap();
    assert_eq!(
        svc.workspaces.status().unwrap().state,
        WorkspaceState::Ready
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_schema_backup_restores_and_migrates_on_first_start() {
    let rig = Rig::new();
    let svc = start_service(&rig.data).await.unwrap();
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let good = backup(&client, &rig.path("backups"), false, "k").await;
    let profile_id = svc.profile_id;
    svc.shutdown().await.unwrap();

    // Replace the snapshot with a genuine v8 store built by the real migrations.
    let older = rig.path("older");
    copy_tree(&good, &older);
    let v8 = rig.path("v8.sqlite");
    {
        let mut conn = rusqlite::Connection::open(&v8).unwrap();
        apollo_service::store::migrate_through(&mut conn, profile_id, 8).unwrap();
        conn.execute_batch("PRAGMA journal_mode = DELETE;").unwrap();
    }
    std::fs::copy(&v8, older.join("state.sqlite")).unwrap();
    let bytes = std::fs::read(older.join("state.sqlite")).unwrap();
    let mut m = manifest(&older);
    m.schema_version = 8;
    let f = m
        .files
        .iter_mut()
        .find(|f| f.path == "state.sqlite")
        .unwrap();
    f.sha256 = fsops::sha256_hex(&bytes);
    f.bytes = bytes.len() as u64;
    write_manifest(&older, &m);

    let dest = rig.path("restored-v8");
    let report = restore_into(&older, &dest, None).unwrap();
    assert_eq!(report.schema_version, 8);
    assert_eq!(meta(&dest, "db_schema_version").as_deref(), Some("8"));
    let svc = start_service(&dest).await.unwrap();
    assert_eq!(
        meta(&dest, "db_schema_version").as_deref(),
        Some(apollo_core::DB_SCHEMA_VERSION.to_string().as_str())
    );
    assert_eq!(
        meta(&dest, "schedules_restore_state").as_deref(),
        Some("paused")
    );
    svc.shutdown().await.unwrap();
}

/// Writes a setup file, retrying a sharing violation: a system scanner may briefly hold a file
/// that was just created in the profile while the full suite runs.
fn write_setup(path: &Path, bytes: &[u8]) {
    for _ in 0..40 {
        match std::fs::write(path, bytes) {
            Ok(()) => return,
            Err(e) if e.raw_os_error() == Some(32) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("write {}: {e}", path.display()),
        }
    }
    panic!("{} stayed locked", path.display());
}

/// Finds `name` below `root`, without following links.
fn find_file(root: &Path, name: &str) -> PathBuf {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let meta = std::fs::symlink_metadata(entry.path()).unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else if entry.file_name() == name {
                return entry.path();
            }
        }
    }
    panic!("{name} not found");
}

/// Plans and runs one backup that must fail, returning its error code.
async fn failed_backup(client: &ApiClient, destination: &Path, key: &str) -> String {
    let (status, p) = plan(client, destination, true).await;
    assert_eq!(status, 200, "{p}");
    let reviewed = p["data"]["requires_review"]
        .as_bool()
        .unwrap()
        .then(|| p["data"]["bytes"].as_u64().unwrap());
    let (status, op) = create(client, key, &p, reviewed).await;
    assert_eq!(status, 200, "{op}");
    let done = wait_backup(client, &op).await;
    assert_eq!(done["state"], "failed", "{done}");
    done["error"]["code"].as_str().unwrap().to_string()
}

/// True when any file below `root` holds `needle`.
fn holds_bytes(root: &Path, needle: &[u8]) -> bool {
    if !root.exists() {
        return false;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let meta = std::fs::symlink_metadata(entry.path()).unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else if let Ok(bytes) = std::fs::read(entry.path()) {
                if bytes.windows(needle.len()).any(|w| w == needle) {
                    return true;
                }
            }
        }
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_never_reads_through_a_reparse_point_in_the_workspace() {
    let rig = Rig::new();
    let svc = start_service(&rig.data).await.unwrap();
    let external = rig.path("external-ws");
    select(
        &svc,
        WorkspaceTarget::External {
            root: external.to_string_lossy().into_owned(),
        },
    );
    wiki_doc(&svc, "notes.md", "# Notes\n");
    let client = ApiClient::connect(&rig.data).await.unwrap();
    let dest = rig.path("backups");
    let working = find_file(&external, "notes.md");
    let folder = working.parent().unwrap().to_path_buf();
    let secret: &[u8] = b"outside-secret-bytes";
    let outside = rig.path("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("notes.md"), secret).unwrap();

    // A folder between the root and a working file becomes a junction.
    let aside = folder.with_file_name("wiki-aside");
    std::fs::rename(&folder, &aside).unwrap();
    let ok = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&folder)
        .arg(&outside)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "junction");
    assert_eq!(failed_backup(&client, &dest, "j-1").await, "reparse_point");
    assert!(
        !holds_bytes(&dest, secret),
        "the backup read through a junction"
    );
    std::fs::remove_dir(&folder).unwrap();
    std::fs::rename(&aside, &folder).unwrap();

    // The working file itself becomes a symbolic link. Creating one needs the symbolic-link
    // right, which a standard account may lack; the junction case above always runs.
    std::fs::rename(&working, folder.join("notes-aside.md")).unwrap();
    let linked = Command::new("cmd")
        .args(["/C", "mklink"])
        .arg(&working)
        .arg(outside.join("notes.md"))
        .output()
        .unwrap()
        .status
        .success();
    if linked {
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(failed_backup(&client, &dest, "l-1").await, "reparse_point");
        assert!(
            !holds_bytes(&dest, secret),
            "the backup read through a link"
        );
        std::fs::remove_file(&working).unwrap();
    } else {
        eprintln!("file symbolic links are not permitted here; the leaf case was skipped");
    }
    std::fs::rename(folder.join("notes-aside.md"), &working).unwrap();

    // With the links gone the same workspace backs up.
    // A failed backup keeps its partial folder, and folder names have one-second resolution.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    backup(&client, &dest, true, "ok-1").await;
    svc.shutdown().await.unwrap();
}
