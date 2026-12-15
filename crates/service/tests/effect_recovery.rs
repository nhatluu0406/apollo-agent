use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::ApiClient;
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{Content, RunState, Submit, TerminalOutcomeState};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::executor::{ExecutionHooks, ExecutorConfig};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use uuid::Uuid;

#[cfg(windows)]
#[test]
fn artifact_absence_requires_regular_parent_directories() {
    use apollo_service::sources::target_artifact_is_proven_absent;

    let profile = TempDir::new().expect("profile fixture");
    let other = TempDir::new().expect("empty junction destination");
    let artifacts = profile.path().join("artifacts");
    std::fs::create_dir(&artifacts).expect("create artifacts directory");
    let relative = "artifacts/attempt/report.md";
    assert!(target_artifact_is_proven_absent(profile.path(), relative));

    let junction = artifacts.join("attempt");
    let result = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(other.path())
        .output()
        .expect("create fixture junction");
    assert!(
        result.status.success(),
        "mklink failed: {:?}",
        result.stderr
    );
    let classified_as_absent = target_artifact_is_proven_absent(profile.path(), relative);
    std::fs::remove_dir(&junction).expect("remove fixture junction");
    assert!(!classified_as_absent);
}

fn decode_content_bytes(content: &Content) -> Vec<u8> {
    assert_eq!(content.encoding, "base64");
    base64::engine::general_purpose::STANDARD
        .decode(&content.bytes)
        .expect("decode base64 content")
}

const ENV_CHILD_MODE: &str = "APOLLO_C41_CHILD_MODE";
const ENV_DATA_ROOT: &str = "APOLLO_C41_DATA_ROOT";
const ENV_SCOPE_ROOT: &str = "APOLLO_C41_SCOPE_ROOT";
const ENV_SYNC_DIR: &str = "APOLLO_C41_SYNC_DIR";
const ENV_CRASH_POINT: &str = "APOLLO_C41_CRASH_POINT";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PausedMarker {
    run_id: Uuid,
    target_path: Option<String>,
}

struct CrashPauseHook {
    crash_point: String,
    sync_dir: PathBuf,
}

impl CrashPauseHook {
    fn pause_at(&self, point: &str, run_id: Uuid, target_path: Option<&Path>) {
        if self.crash_point != point {
            return;
        }
        let marker = PausedMarker {
            run_id,
            target_path: target_path.map(|p| p.to_string_lossy().to_string()),
        };
        let tmp = self.sync_dir.join("paused.json.tmp");
        let dst = self.sync_dir.join("paused.json");
        std::fs::write(&tmp, serde_json::to_vec(&marker).expect("encode marker"))
            .expect("write marker tmp");
        std::fs::rename(&tmp, &dst).expect("rename marker");

        // Block the executor thread at this exact boundary until the parent
        // abruptly terminates this process with TerminateProcess (`Child::kill`).
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}

impl ExecutionHooks for CrashPauseHook {
    fn before_intent(&self, run_id: Uuid) {
        self.pause_at("before_intent", run_id, None);
    }

    fn before_publish(&self, run_id: Uuid, target_path: &Path) {
        self.pause_at("before_publish", run_id, Some(target_path));
    }

    fn after_publish_before_ownership(&self, run_id: Uuid, target_path: &Path) {
        self.pause_at("after_publish_before_ownership", run_id, Some(target_path));
    }

    fn before_final_receipt(&self, run_id: Uuid) {
        self.pause_at("before_final_receipt", run_id, None);
    }

    fn after_final_receipt(&self, run_id: Uuid) {
        self.pause_at("after_final_receipt", run_id, None);
    }
}

/// Child process entrypoint spawned by the parent C4.1 crash-recovery tests.
/// No-op unless `APOLLO_C41_CHILD_MODE=1` is set by the parent test harness.
#[tokio::test]
async fn effect_recovery_child_worker() {
    if std::env::var(ENV_CHILD_MODE).ok().as_deref() != Some("1") {
        return;
    }

    let data_root = PathBuf::from(std::env::var(ENV_DATA_ROOT).expect("data root env"));
    let scope_root = PathBuf::from(std::env::var(ENV_SCOPE_ROOT).expect("scope root env"));
    let sync_dir = PathBuf::from(std::env::var(ENV_SYNC_DIR).expect("sync dir env"));
    let crash_point = std::env::var(ENV_CRASH_POINT).expect("crash point env");

    let hook: Arc<dyn ExecutionHooks> = Arc::new(CrashPauseHook {
        crash_point,
        sync_dir: sync_dir.clone(),
    });
    let svc = start_service_with_metrics(
        &data_root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                hooks: Some(hook),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("child start service");

    let v1_str = scope_root
        .join("policy-v1.md")
        .to_string_lossy()
        .to_string();
    let v2_str = scope_root
        .join("policy-v2.md")
        .to_string_lossy()
        .to_string();

    svc.store
        .register_fixture_project_with_scope("policies", &scope_root)
        .expect("register project");
    svc.store
        .register_fixture_source("policies", "policy-v1", Some(&v1_str))
        .expect("register v1");
    svc.store
        .register_fixture_source("policies", "policy-v2", Some(&v2_str))
        .expect("register v2");

    let ready_tmp = sync_dir.join("ready.flag.tmp");
    let ready_dst = sync_dir.join("ready.flag");
    std::fs::write(&ready_tmp, b"ready").expect("write ready tmp");
    std::fs::rename(&ready_tmp, &ready_dst).expect("rename ready");

    // Keep service alive until parent kills the process abruptly.
    std::future::pending::<()>().await;
}

struct CrashChild(Child);

impl Drop for CrashChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct CrashHarness {
    _tmp: TempDir,
    data_root: PathBuf,
    scope_root: PathBuf,
    sync_dir: PathBuf,
    v1_bytes: Vec<u8>,
    v2_bytes: Vec<u8>,
}

impl CrashHarness {
    fn new(name: &str) -> Self {
        let tmp = tempfile::Builder::new()
            .prefix(&format!("apollo-c41-{name}-"))
            .tempdir()
            .expect("create temp dir");
        let data_root = tmp.path().join("data");
        let scope_root = tmp.path().join("scope");
        let sync_dir = tmp.path().join("sync");
        std::fs::create_dir_all(&scope_root).expect("create scope dir");
        std::fs::create_dir_all(&sync_dir).expect("create sync dir");

        let v1_bytes = b"# Policy v1\n\n- Retention: 30 days\n- Owner: Security\n".to_vec();
        let v2_bytes =
            b"# Policy v2\n\n- Retention: 90 days\n- Owner: Security\n- Audit: Quarterly\n"
                .to_vec();
        std::fs::write(scope_root.join("policy-v1.md"), &v1_bytes).expect("write v1");
        std::fs::write(scope_root.join("policy-v2.md"), &v2_bytes).expect("write v2");

        Self {
            _tmp: tmp,
            data_root,
            scope_root,
            sync_dir,
            v1_bytes,
            v2_bytes,
        }
    }

    fn spawn_child(&self, crash_point: &str) -> CrashChild {
        let exe = std::env::current_exe().expect("current test exe");
        let child = Command::new(exe)
            .args(["--exact", "effect_recovery_child_worker", "--nocapture"])
            .env(ENV_CHILD_MODE, "1")
            .env(ENV_DATA_ROOT, &self.data_root)
            .env(ENV_SCOPE_ROOT, &self.scope_root)
            .env(ENV_SYNC_DIR, &self.sync_dir)
            .env(ENV_CRASH_POINT, crash_point)
            .spawn()
            .expect("spawn child worker");
        CrashChild(child)
    }

    async fn wait_for_ready(&self, child: &mut CrashChild) {
        let ready = self.sync_dir.join("ready.flag");
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if ready.exists() {
                return;
            }
            if let Some(status) = child.0.try_wait().expect("poll child") {
                panic!("child exited prematurely before ready: {status}");
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed out waiting for child service ready");
    }

    async fn wait_for_pause(&self, child: &mut CrashChild) -> PausedMarker {
        let paused = self.sync_dir.join("paused.json");
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if paused.exists() {
                let raw = std::fs::read(&paused).expect("read paused marker");
                return serde_json::from_slice(&raw).expect("parse paused marker");
            }
            if let Some(status) = child.0.try_wait().expect("poll child") {
                panic!("child exited prematurely before pause marker: {status}");
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed out waiting for child pause marker");
    }

    fn kill_child_abruptly(mut child: CrashChild) {
        child.0.kill().expect("abruptly kill child process");
        let status = child.0.wait().expect("wait for killed child");
        assert!(
            !status.success(),
            "abruptly terminated child must exit non-zero, got {status}"
        );
    }

    fn mutate_sources_on_disk(&self) {
        std::fs::write(
            self.scope_root.join("policy-v1.md"),
            b"# Policy v1 MUTATED AFTER CRASH\n",
        )
        .expect("mutate v1");
        std::fs::write(
            self.scope_root.join("policy-v2.md"),
            b"# Policy v2 MUTATED AFTER CRASH\n",
        )
        .expect("mutate v2");
    }

    fn default_submit(goal: &str) -> Submit {
        Submit {
            project_id: "policies".into(),
            goal: goal.into(),
            source_ids: vec!["policy-v1".into(), "policy-v2".into()],
        }
    }
}

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("service shutdown timed out")
        .expect("service shutdown failed");
}

async fn wait_for_terminal(client: &ApiClient, run_id: Uuid) -> apollo_core::wire::Snapshot {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let snap = client.get_run(run_id).await.expect("get_run").data;
        if snap.state.is_terminal() {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for run {run_id} terminal state; last state={:?}",
            snap.state
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn query_run_count(svc: &RunningService) -> i64 {
    svc.store
        .with_connection(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))?))
        .expect("query run count")
}

fn query_artifact_count(svc: &RunningService, run_id: Uuid) -> i64 {
    svc.store
        .with_connection(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM run_artifacts WHERE run_id = ?1",
                rusqlite::params![run_id.to_string()],
                |r| r.get(0),
            )?)
        })
        .expect("query artifact count")
}

fn query_journal_phase_and_target(
    svc: &RunningService,
    run_id: Uuid,
) -> Option<(String, Option<String>, Option<String>)> {
    svc.store
        .with_connection(|conn| {
            use rusqlite::OptionalExtension;
            Ok(conn
                .query_row(
                    "SELECT phase, target_id, target_rel_path FROM run_journal WHERE run_id = ?1",
                    rusqlite::params![run_id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?)
        })
        .expect("query journal")
}

#[tokio::test]
async fn crash_before_intent_recovers_cleanly_preserves_evidence_and_allows_retry() {
    let harness = CrashHarness::new("before-intent");
    let mut child = harness.spawn_child("before_intent");
    harness.wait_for_ready(&mut child).await;

    let client1 = ApiClient::connect(&harness.data_root)
        .await
        .expect("connect child");
    let adm = client1
        .submit_task(
            "c41.before_intent:1",
            &CrashHarness::default_submit("Crash before intent"),
        )
        .await
        .expect("submit")
        .data;

    let marker = harness.wait_for_pause(&mut child).await;
    assert_eq!(marker.run_id, adm.run_id);

    // Abrupt OS termination (TerminateProcess) before publication intent is written.
    CrashHarness::kill_child_abruptly(child);
    // Mutate source files on disk while down to prove retained evidence does not fall back to disk.
    harness.mutate_sources_on_disk();

    let svc2 = start_service(&harness.data_root)
        .await
        .expect("restart service after crash");
    assert_eq!(
        query_run_count(&svc2),
        1,
        "restart must not create attempts"
    );
    assert_eq!(query_artifact_count(&svc2, adm.run_id), 0);

    let client2 = ApiClient::connect(&harness.data_root)
        .await
        .expect("connect restarted service");
    let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
    assert_eq!(snap.state, RunState::Interrupted);
    let outcome = snap.outcome.as_ref().expect("outcome");
    assert_eq!(outcome.state, TerminalOutcomeState::Interrupted);
    assert_eq!(outcome.reason.as_deref(), Some("service_restarted"));
    assert!(!outcome.reconciliation_required);
    assert!(outcome.report.is_none());
    assert_eq!(
        outcome.evidence.len(),
        2,
        "pinned source snapshots must be retained in recovered outcome"
    );

    // Reopen exact retained evidence bytes (must match original pre-crash bytes).
    let ev0 = client2
        .get_evidence(adm.run_id, outcome.evidence[0].ref_id)
        .await
        .expect("get evidence 0")
        .data;
    let ev1 = client2
        .get_evidence(adm.run_id, outcome.evidence[1].ref_id)
        .await
        .expect("get evidence 1")
        .data;
    assert_eq!(decode_content_bytes(&ev0), harness.v1_bytes);
    assert_eq!(decode_content_bytes(&ev1), harness.v2_bytes);

    // Retry is allowed because effect was proven absent.
    let retry_adm = client2
        .retry_run(adm.run_id, "c41.before_intent.retry:1")
        .await
        .expect("retry must succeed")
        .data;
    assert_ne!(retry_adm.run_id, adm.run_id);
    let snap2 = wait_for_terminal(&client2, retry_adm.run_id).await;
    assert_eq!(snap2.state, RunState::Succeeded);
    assert_eq!(snap2.attempt_number, 2);
    assert_eq!(snap2.parent_run_id, Some(adm.run_id));
    let report2 = snap2
        .outcome
        .as_ref()
        .and_then(|o| o.report.as_ref())
        .expect("retry report");
    let report2_bytes = client2
        .get_artifact(retry_adm.run_id, report2.ref_id)
        .await
        .expect("reopen retry report")
        .data;
    assert_eq!(
        Some(sha256_hex(&decode_content_bytes(&report2_bytes))),
        report2.sha256
    );

    shutdown_with_deadline(svc2).await;
}

#[tokio::test]
async fn crash_before_intent_with_stop_settles_cancelled_and_allows_retry() {
    let harness = CrashHarness::new("before-intent-stop");
    let mut child = harness.spawn_child("before_intent");
    harness.wait_for_ready(&mut child).await;

    let client1 = ApiClient::connect(&harness.data_root)
        .await
        .expect("connect child");
    let adm = client1
        .submit_task(
            "c41.before_intent_stop:1",
            &CrashHarness::default_submit("Crash before intent with Stop"),
        )
        .await
        .expect("submit")
        .data;

    let marker = harness.wait_for_pause(&mut child).await;
    assert_eq!(marker.run_id, adm.run_id);

    // Persist Stop while verifying before intent, then crash abruptly.
    let stop_snap = client1.stop_run(adm.run_id).await.expect("stop_run").data;
    assert_eq!(stop_snap.state, RunState::Verifying);
    assert!(stop_snap.cancel_requested);

    CrashHarness::kill_child_abruptly(child);

    let svc2 = start_service(&harness.data_root)
        .await
        .expect("restart service");
    assert_eq!(query_run_count(&svc2), 1);
    assert_eq!(query_artifact_count(&svc2, adm.run_id), 0);

    let client2 = ApiClient::connect(&harness.data_root)
        .await
        .expect("connect restarted");
    let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
    assert_eq!(snap.state, RunState::Cancelled);
    let outcome = snap.outcome.as_ref().expect("outcome");
    assert_eq!(outcome.state, TerminalOutcomeState::Cancelled);
    assert_eq!(outcome.reason.as_deref(), Some("stop_requested"));
    assert!(!outcome.reconciliation_required);
    assert!(outcome.report.is_none());
    assert_eq!(outcome.evidence.len(), 2);

    // Subsequent Stop on terminal run returns 409 already_terminal.
    let stop_err = client2
        .stop_run(adm.run_id)
        .await
        .expect_err("stop on terminal must return already_terminal");
    assert_eq!(stop_err.code(), "already_terminal");
    assert_eq!(
        stop_err.already_terminal_snapshot().unwrap().state,
        RunState::Cancelled
    );

    // Retry is allowed.
    let retry_adm = client2
        .retry_run(adm.run_id, "c41.before_intent_stop.retry:1")
        .await
        .expect("retry allowed")
        .data;
    let snap2 = wait_for_terminal(&client2, retry_adm.run_id).await;
    assert_eq!(snap2.state, RunState::Succeeded);

    shutdown_with_deadline(svc2).await;
}

#[tokio::test]
async fn crash_after_intent_before_publish_proves_absent_and_honors_stop() {
    // Subcase A: No Stop -> interrupted(service_restarted), checks + evidence retained, retry allowed.
    {
        let harness = CrashHarness::new("after-intent");
        let mut child = harness.spawn_child("before_publish");
        harness.wait_for_ready(&mut child).await;

        let client1 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect child");
        let adm = client1
            .submit_task(
                "c41.after_intent:1",
                &CrashHarness::default_submit("Crash after intent before publish"),
            )
            .await
            .expect("submit")
            .data;

        let marker = harness.wait_for_pause(&mut child).await;
        assert_eq!(marker.run_id, adm.run_id);
        let target_path = PathBuf::from(marker.target_path.expect("target path"));
        assert!(
            !target_path.exists(),
            "destination must not exist before publish"
        );

        CrashHarness::kill_child_abruptly(child);

        let svc2 = start_service(&harness.data_root)
            .await
            .expect("restart service");
        assert_eq!(query_run_count(&svc2), 1);
        assert_eq!(query_artifact_count(&svc2, adm.run_id), 0);
        let (phase, target_id, _) =
            query_journal_phase_and_target(&svc2, adm.run_id).expect("journal row");
        assert_eq!(
            phase, "none",
            "proven-absent intent resolves to effect_absent"
        );
        let target_uuid = Uuid::parse_str(target_id.as_deref().unwrap()).unwrap();

        let client2 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect restarted");
        let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
        assert_eq!(snap.state, RunState::Interrupted);
        let outcome = snap.outcome.as_ref().expect("outcome");
        assert_eq!(outcome.reason.as_deref(), Some("service_restarted"));
        assert!(!outcome.reconciliation_required);
        assert!(outcome.report.is_none());
        assert!(!outcome.checks.is_empty(), "verified checks retained");
        assert_eq!(outcome.evidence.len(), 2);

        let art_err = client2
            .get_artifact(adm.run_id, target_uuid)
            .await
            .expect_err("no artifact receipt exists");
        assert_eq!(art_err.code(), "not_found");

        let retry_adm = client2
            .retry_run(adm.run_id, "c41.after_intent.retry:1")
            .await
            .expect("retry allowed when target proven absent")
            .data;
        let snap2 = wait_for_terminal(&client2, retry_adm.run_id).await;
        assert_eq!(snap2.state, RunState::Succeeded);

        shutdown_with_deadline(svc2).await;
    }

    // Subcase B: Stop requested before crash at before_publish -> cancelled(stop_requested), retry allowed.
    {
        let harness = CrashHarness::new("after-intent-stop");
        let mut child = harness.spawn_child("before_publish");
        harness.wait_for_ready(&mut child).await;

        let client1 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect child");
        let adm = client1
            .submit_task(
                "c41.after_intent_stop:1",
                &CrashHarness::default_submit("Crash after intent with Stop"),
            )
            .await
            .expect("submit")
            .data;

        let marker = harness.wait_for_pause(&mut child).await;
        assert_eq!(marker.run_id, adm.run_id);
        let stop_snap = client1.stop_run(adm.run_id).await.expect("stop").data;
        assert!(stop_snap.cancel_requested);

        CrashHarness::kill_child_abruptly(child);

        let svc2 = start_service(&harness.data_root)
            .await
            .expect("restart service");
        assert_eq!(query_run_count(&svc2), 1);
        assert_eq!(query_artifact_count(&svc2, adm.run_id), 0);

        let client2 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect restarted");
        let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
        assert_eq!(snap.state, RunState::Cancelled);
        let outcome = snap.outcome.as_ref().expect("outcome");
        assert_eq!(outcome.reason.as_deref(), Some("stop_requested"));
        assert!(!outcome.reconciliation_required);
        assert!(outcome.report.is_none());

        let retry_adm = client2
            .retry_run(adm.run_id, "c41.after_intent_stop.retry:1")
            .await
            .expect("retry allowed after clean cancelled")
            .data;
        let snap2 = wait_for_terminal(&client2, retry_adm.run_id).await;
        assert_eq!(snap2.state, RunState::Succeeded);

        shutdown_with_deadline(svc2).await;
    }
}

#[tokio::test]
async fn crash_in_gap_after_move_before_ownership_marks_ambiguous_even_with_stop_and_blocks_retry()
{
    // Subcase A: Crash right after MoveFileExW succeeds and BEFORE record_published_ownership.
    // Even though the file on disk matches expected_sha256, digest match alone does not establish
    // ownership -> must settle interrupted(reconciliation_required=true), quarantine target,
    // retain evidence, and block retry.
    for with_stop in [false, true] {
        let name = if with_stop {
            "gap-move-ownership-stop"
        } else {
            "gap-move-ownership"
        };
        let harness = CrashHarness::new(name);
        let mut child = harness.spawn_child("after_publish_before_ownership");
        harness.wait_for_ready(&mut child).await;

        let client1 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect child");
        let adm = client1
            .submit_task(
                &format!("c41.{name}:1"),
                &CrashHarness::default_submit("Crash in move-to-ownership gap"),
            )
            .await
            .expect("submit")
            .data;

        let marker = harness.wait_for_pause(&mut child).await;
        assert_eq!(marker.run_id, adm.run_id);
        let target_path = PathBuf::from(marker.target_path.expect("target path"));
        assert!(
            target_path.exists(),
            "report file must already exist at destination after MoveFileExW"
        );

        if with_stop {
            let stop_snap = client1.stop_run(adm.run_id).await.expect("stop_run").data;
            assert!(stop_snap.cancel_requested);
        }

        // Abrupt OS termination right in the gap before record_published_ownership commits.
        CrashHarness::kill_child_abruptly(child);

        // Mutate sources while down to verify retained evidence stays exact.
        harness.mutate_sources_on_disk();

        let svc2 = start_service(&harness.data_root)
            .await
            .expect("restart service");
        assert_eq!(
            query_run_count(&svc2),
            1,
            "restart must not create attempts"
        );
        assert_eq!(
            query_artifact_count(&svc2, adm.run_id),
            0,
            "unowned destination must stay quarantined (zero run_artifacts rows)"
        );
        let (phase, target_id, _) =
            query_journal_phase_and_target(&svc2, adm.run_id).expect("journal row");
        assert_eq!(
            phase, "ambiguous",
            "crash in move-to-ownership gap must downgrade journal to ambiguous"
        );
        let target_uuid = Uuid::parse_str(target_id.as_deref().unwrap()).unwrap();

        let client2 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect restarted");
        let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
        assert_eq!(
            snap.state,
            RunState::Interrupted,
            "ambiguous ownership must settle interrupted even when with_stop={with_stop}"
        );
        let outcome = snap.outcome.as_ref().expect("outcome");
        assert_eq!(outcome.state, TerminalOutcomeState::Interrupted);
        assert_eq!(outcome.reason.as_deref(), Some("reconciliation_required"));
        assert!(
            outcome.reconciliation_required,
            "reconciliation_required must be true"
        );
        assert!(outcome.report.is_none());
        assert!(!outcome.checks.is_empty());
        assert_eq!(outcome.evidence.len(), 2);

        // Target remains inaccessible through the API.
        let art_err = client2
            .get_artifact(adm.run_id, target_uuid)
            .await
            .expect_err("quarantined target must not be readable via API");
        assert_eq!(art_err.code(), "not_found");

        // Retained evidence remains exact and readable.
        let ev0 = client2
            .get_evidence(adm.run_id, outcome.evidence[0].ref_id)
            .await
            .expect("reopen evidence 0")
            .data;
        assert_eq!(decode_content_bytes(&ev0), harness.v1_bytes);

        // Retry MUST be blocked on ambiguous identity.
        let retry_err = client2
            .retry_run(adm.run_id, &format!("c41.{name}.retry:1"))
            .await
            .expect_err("retry must be blocked when ownership is ambiguous");
        assert_eq!(retry_err.code(), "reconciliation_required");

        shutdown_with_deadline(svc2).await;
    }
}

#[tokio::test]
async fn crash_after_owned_publication_before_receipt_recovers_success_stop_and_tamper_ambiguity() {
    // Subcase A: Intact owned destination, no Stop -> startup recovery proves ownership and
    // commits final receipt (succeeded), allowing exact report & evidence reopening.
    {
        let harness = CrashHarness::new("after-owned-ok");
        let mut child = harness.spawn_child("before_final_receipt");
        harness.wait_for_ready(&mut child).await;

        let client1 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect child");
        let adm = client1
            .submit_task(
                "c41.owned_ok:1",
                &CrashHarness::default_submit("Crash after owned publish before receipt"),
            )
            .await
            .expect("submit")
            .data;

        let marker = harness.wait_for_pause(&mut child).await;
        assert_eq!(marker.run_id, adm.run_id);

        CrashHarness::kill_child_abruptly(child);
        harness.mutate_sources_on_disk();

        let svc2 = start_service(&harness.data_root)
            .await
            .expect("restart service");
        assert_eq!(query_run_count(&svc2), 1);
        assert_eq!(query_artifact_count(&svc2, adm.run_id), 1);
        let (phase, _, _) = query_journal_phase_and_target(&svc2, adm.run_id).expect("journal row");
        assert_eq!(phase, "receipt_committed");

        let client2 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect restarted");
        let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
        assert_eq!(snap.state, RunState::Succeeded);
        let outcome = snap.outcome.as_ref().expect("outcome");
        assert_eq!(outcome.state, TerminalOutcomeState::Succeeded);
        assert!(!outcome.reconciliation_required);
        let report = outcome.report.as_ref().expect("recovered report ref");

        // Exact reopening of recovered report and retained evidence.
        let report_bytes = client2
            .get_artifact(adm.run_id, report.ref_id)
            .await
            .expect("reopen recovered report")
            .data;
        assert_eq!(
            Some(sha256_hex(&decode_content_bytes(&report_bytes))),
            report.sha256
        );
        let ev0 = client2
            .get_evidence(adm.run_id, outcome.evidence[0].ref_id)
            .await
            .expect("reopen evidence 0")
            .data;
        assert_eq!(decode_content_bytes(&ev0), harness.v1_bytes);

        // Late Stop and Retry both return already_terminal.
        assert_eq!(
            client2
                .stop_run(adm.run_id)
                .await
                .expect_err("stop after succeeded")
                .code(),
            "already_terminal"
        );
        assert_eq!(
            client2
                .retry_run(adm.run_id, "c41.owned_ok.retry:1")
                .await
                .expect_err("retry after succeeded")
                .code(),
            "already_terminal"
        );

        shutdown_with_deadline(svc2).await;
    }

    // Subcase B: Intact owned destination + Stop requested before crash -> Stop wins before
    // receipt -> settles cancelled(stop_requested), owned blob quarantined, retry allowed.
    {
        let harness = CrashHarness::new("after-owned-stop");
        let mut child = harness.spawn_child("before_final_receipt");
        harness.wait_for_ready(&mut child).await;

        let client1 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect child");
        let adm = client1
            .submit_task(
                "c41.owned_stop:1",
                &CrashHarness::default_submit("Crash after owned publish with Stop"),
            )
            .await
            .expect("submit")
            .data;

        let marker = harness.wait_for_pause(&mut child).await;
        assert_eq!(marker.run_id, adm.run_id);
        let stop_snap = client1.stop_run(adm.run_id).await.expect("stop").data;
        assert!(stop_snap.cancel_requested);

        CrashHarness::kill_child_abruptly(child);

        let svc2 = start_service(&harness.data_root)
            .await
            .expect("restart service");
        assert_eq!(query_run_count(&svc2), 1);
        assert_eq!(
            query_artifact_count(&svc2, adm.run_id),
            0,
            "owned blob must stay quarantined when Stop wins"
        );
        let (_, target_id, _) =
            query_journal_phase_and_target(&svc2, adm.run_id).expect("journal row");
        let target_uuid = Uuid::parse_str(target_id.as_deref().unwrap()).unwrap();

        let client2 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect restarted");
        let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
        assert_eq!(snap.state, RunState::Cancelled);
        let outcome = snap.outcome.as_ref().expect("outcome");
        assert_eq!(outcome.reason.as_deref(), Some("stop_requested"));
        assert!(!outcome.reconciliation_required);
        assert!(outcome.report.is_none());

        assert_eq!(
            client2
                .get_artifact(adm.run_id, target_uuid)
                .await
                .expect_err("quarantined artifact must return 404")
                .code(),
            "not_found"
        );

        let retry_adm = client2
            .retry_run(adm.run_id, "c41.owned_stop.retry:1")
            .await
            .expect("retry allowed after clean cancelled")
            .data;
        let snap2 = wait_for_terminal(&client2, retry_adm.run_id).await;
        assert_eq!(snap2.state, RunState::Succeeded);

        shutdown_with_deadline(svc2).await;
    }

    // Subcase C: Destination replaced before restart EVEN WITH Stop requested -> ownership
    // classification runs first, downgrades to ambiguous, blocks retry.
    {
        let harness = CrashHarness::new("after-owned-tamper-stop");
        let mut child = harness.spawn_child("before_final_receipt");
        harness.wait_for_ready(&mut child).await;

        let client1 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect child");
        let adm = client1
            .submit_task(
                "c41.owned_tamper_stop:1",
                &CrashHarness::default_submit("Crash after owned publish then tamper with Stop"),
            )
            .await
            .expect("submit")
            .data;

        let marker = harness.wait_for_pause(&mut child).await;
        assert_eq!(marker.run_id, adm.run_id);
        client1.stop_run(adm.run_id).await.expect("stop");

        CrashHarness::kill_child_abruptly(child);

        // Replace the published file under artifacts/<run_id>/ with a new file (different Windows file ID).
        let run_art_dir = harness
            .data_root
            .join("artifacts")
            .join(adm.run_id.to_string());
        let mut replaced = 0usize;
        for entry in std::fs::read_dir(&run_art_dir).expect("read artifact dir") {
            let p = entry.expect("dir entry").path();
            let orig_bytes = std::fs::read(&p).expect("read original artifact");
            // Create a brand-new NTFS file while the original still exists so MFT file index
            // is guaranteed distinct even though the bytes and SHA-256 digest are identical.
            let sibling = p.with_extension("md.replaced");
            std::fs::write(&sibling, orig_bytes).expect("write replacement artifact");
            std::fs::remove_file(&p).expect("remove original artifact");
            std::fs::rename(&sibling, &p).expect("rename replacement artifact");
            replaced += 1;
        }
        assert_eq!(replaced, 1, "expected exactly one published artifact file");

        let svc2 = start_service(&harness.data_root)
            .await
            .expect("restart service");
        assert_eq!(query_run_count(&svc2), 1);
        assert_eq!(query_artifact_count(&svc2, adm.run_id), 0);
        let (phase, _, _) = query_journal_phase_and_target(&svc2, adm.run_id).expect("journal row");
        assert_eq!(phase, "ambiguous");

        let client2 = ApiClient::connect(&harness.data_root)
            .await
            .expect("connect restarted");
        let snap = client2.get_run(adm.run_id).await.expect("get_run").data;
        assert_eq!(
            snap.state,
            RunState::Interrupted,
            "lost ownership proof must settle interrupted(reconciliation_required) even when Stop was requested"
        );
        let outcome = snap.outcome.as_ref().expect("outcome");
        assert_eq!(outcome.reason.as_deref(), Some("reconciliation_required"));
        assert!(outcome.reconciliation_required);
        assert!(outcome.report.is_none());

        let retry_err = client2
            .retry_run(adm.run_id, "c41.owned_tamper_stop.retry:1")
            .await
            .expect_err("retry must be blocked on ambiguous destination");
        assert_eq!(retry_err.code(), "reconciliation_required");

        shutdown_with_deadline(svc2).await;
    }
}

#[tokio::test]
async fn crash_after_final_receipt_preserves_succeeded_report_evidence_and_stop_ordering() {
    let harness = CrashHarness::new("after-receipt");
    let mut child = harness.spawn_child("after_final_receipt");
    harness.wait_for_ready(&mut child).await;

    let client1 = ApiClient::connect(&harness.data_root)
        .await
        .expect("connect child");
    let adm = client1
        .submit_task(
            "c41.after_receipt:1",
            &CrashHarness::default_submit("Crash immediately after final receipt"),
        )
        .await
        .expect("submit")
        .data;

    let marker = harness.wait_for_pause(&mut child).await;
    assert_eq!(marker.run_id, adm.run_id);

    // Snapshot before crash confirms receipt already committed.
    let pre_snap = client1
        .get_run(adm.run_id)
        .await
        .expect("pre-crash get_run")
        .data;
    assert_eq!(pre_snap.state, RunState::Succeeded);
    let pre_report = pre_snap
        .outcome
        .as_ref()
        .and_then(|o| o.report.as_ref())
        .expect("pre-crash report")
        .clone();

    CrashHarness::kill_child_abruptly(child);
    harness.mutate_sources_on_disk();

    let svc2 = start_service(&harness.data_root)
        .await
        .expect("restart service");
    assert_eq!(
        query_run_count(&svc2),
        1,
        "restart must not create attempts"
    );
    assert_eq!(query_artifact_count(&svc2, adm.run_id), 1);

    let client2 = ApiClient::connect(&harness.data_root)
        .await
        .expect("connect restarted");
    let post_snap = client2
        .get_run(adm.run_id)
        .await
        .expect("post-crash get_run")
        .data;
    assert_eq!(post_snap.state, RunState::Succeeded);
    assert_eq!(post_snap.cursor_seq, pre_snap.cursor_seq);
    let post_outcome = post_snap.outcome.as_ref().expect("post outcome");
    let post_report = post_outcome.report.as_ref().expect("post report");
    assert_eq!(post_report.ref_id, pre_report.ref_id);
    assert_eq!(post_report.sha256, pre_report.sha256);

    // Exact report and evidence reopening survive abrupt crash + source mutation.
    let report_bytes = client2
        .get_artifact(adm.run_id, post_report.ref_id)
        .await
        .expect("reopen report after crash")
        .data;
    assert_eq!(
        Some(sha256_hex(&decode_content_bytes(&report_bytes))),
        post_report.sha256
    );
    let ev0 = client2
        .get_evidence(adm.run_id, post_outcome.evidence[0].ref_id)
        .await
        .expect("reopen evidence 0 after crash")
        .data;
    let ev1 = client2
        .get_evidence(adm.run_id, post_outcome.evidence[1].ref_id)
        .await
        .expect("reopen evidence 1 after crash")
        .data;
    assert_eq!(decode_content_bytes(&ev0), harness.v1_bytes);
    assert_eq!(decode_content_bytes(&ev1), harness.v2_bytes);

    // Late Stop returns 409 already_terminal with Succeeded snapshot and preserves report access.
    let stop_err = client2
        .stop_run(adm.run_id)
        .await
        .expect_err("late Stop after receipt must return already_terminal");
    assert_eq!(stop_err.code(), "already_terminal");
    assert_eq!(
        stop_err.already_terminal_snapshot().unwrap().state,
        RunState::Succeeded
    );
    let report_bytes_after_stop = client2
        .get_artifact(adm.run_id, post_report.ref_id)
        .await
        .expect("report remains readable after late Stop")
        .data;
    assert_eq!(report_bytes_after_stop.bytes, report_bytes.bytes);

    shutdown_with_deadline(svc2).await;
}
