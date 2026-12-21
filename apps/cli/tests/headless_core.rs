#![cfg(windows)]

//! C4.2 — Headless CLI qualification against `apollo serve` (no in-process listener).

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::profile;
use apollo_core::sources::sha256_hex;
use apollo_service::bootstrap::{start_service, RunningService};
use base64::Engine as _;
use tempfile::tempdir;
use tokio::process::Command as AsyncCommand;
use uuid::Uuid;

fn apollo_exe() -> &'static str {
    env!("CARGO_BIN_EXE_apollo-runner")
}

fn wait_for_discovery(root: &Path, timeout: Duration) {
    let path = root.join("runtime").join("endpoint.json");
    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() && profile::read_discovery(root).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published within {:?}", timeout);
}

struct ForegroundServe {
    child: Child,
}

impl ForegroundServe {
    fn spawn(root: &Path) -> Self {
        let child = Command::new(apollo_exe())
            .args(["serve", "--data-dir"])
            .arg(root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn apollo serve");
        let serve = Self { child };
        wait_for_discovery(root, Duration::from_secs(30));
        serve
    }
}

impl ForegroundServe {
    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ForegroundServe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn wait_status_ready(root: &Path, profile_id: Uuid) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let out = apollo_cli(root, &["status"]).await;
        if out.status.code() == Some(0) {
            let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            if json["data"]["profile_id"] == profile_id.to_string() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("service did not become ready after restart");
}

fn setup_two_policy_docs(scope: &Path) -> (Vec<u8>, Vec<u8>) {
    std::fs::create_dir_all(scope).unwrap();
    let old_bytes = b"# Policy v1\n\nRetention: 30 days\nTransport: TLS 1.2\n".to_vec();
    let new_bytes = b"# Policy v2\n\nRetention: 90 days\nTransport: TLS 1.3\n".to_vec();
    std::fs::write(scope.join("old.md"), &old_bytes).unwrap();
    std::fs::write(scope.join("new.md"), &new_bytes).unwrap();
    (old_bytes, new_bytes)
}

fn register_scoped_sources(
    svc: &RunningService,
    project: &str,
    scope: &Path,
    sources: &[(&str, &str)],
) {
    svc.store
        .register_fixture_project_with_scope(project, scope)
        .unwrap();
    for (id, file) in sources {
        svc.store
            .register_fixture_source(project, id, Some(file))
            .unwrap();
    }
}

async fn provision_profile(root: &Path, scope: &Path) -> Uuid {
    let bootstrap = start_service(root).await.expect("provision profile");
    let profile_id = bootstrap.profile_id;
    register_scoped_sources(
        &bootstrap,
        "policies",
        scope,
        &[("policy-old", "old.md"), ("policy-new", "new.md")],
    );
    bootstrap.shutdown().await.expect("shutdown bootstrap");
    profile_id
}

async fn apollo_cli(root: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = AsyncCommand::new(apollo_exe());
    cmd.arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("apollo CLI timed out")
        .expect("apollo CLI")
}

fn sqlite_scalar(root: &Path, sql: &str, id: Uuid) -> i64 {
    let path = root.join("state.sqlite");
    let conn =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open sqlite read-only");
    conn.query_row(sql, rusqlite::params![id.to_string()], |row| row.get(0))
        .expect("scalar query")
}

#[tokio::test]
async fn c42_headless_core_qualification_gate() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (old_bytes, new_bytes) = setup_two_policy_docs(&scope);

    let profile_id = provision_profile(&root, &scope).await;

    let serve = ForegroundServe::spawn(&root);

    // --- Two sources: zero decisions, succeeded, idempotent submit ---
    let submit_two = [
        "submit",
        "--project",
        "policies",
        "--goal",
        "C4.2 headless two-source comparison",
        "--source",
        "policy-old",
        "--source",
        "policy-new",
        "--key",
        "c42.headless.two:001",
    ];
    let first = apollo_cli(&root, &submit_two).await;
    assert_eq!(
        first.status.code(),
        Some(0),
        "submit stderr={}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_json: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first_json["data"]["replayed"], false);
    let run_two: Uuid = first_json["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let wait_two = apollo_cli(&root, &["wait", &run_two.to_string()]).await;
    assert_eq!(
        wait_two.status.code(),
        Some(0),
        "wait two-source stderr={}",
        String::from_utf8_lossy(&wait_two.stderr)
    );
    let wait_two_json: serde_json::Value = serde_json::from_slice(&wait_two.stdout).unwrap();
    assert_eq!(wait_two_json["data"]["state"], "succeeded");
    assert!(wait_two_json["data"]["decision"].is_null());

    let report_ref_first: Uuid = wait_two_json["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let report_sha_first = wait_two_json["data"]["outcome"]["report"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();

    let replay = apollo_cli(&root, &submit_two).await;
    assert_eq!(replay.status.code(), Some(0));
    let replay_json: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_json["data"]["replayed"], true);
    assert_eq!(replay_json["data"]["run_id"], run_two.to_string());

    assert_eq!(
        sqlite_scalar(
            &root,
            "SELECT COUNT(*) FROM runs WHERE profile_id = ?1",
            profile_id
        ),
        1,
        "idempotent replay must not create another attempt"
    );
    assert_eq!(
        sqlite_scalar(
            &root,
            "SELECT COUNT(*) FROM run_artifacts WHERE profile_id = ?1",
            profile_id
        ),
        1,
        "idempotent replay must not create another report receipt"
    );
    assert_eq!(
        sqlite_scalar(
            &root,
            "SELECT COUNT(*) FROM run_decisions WHERE profile_id = ?1",
            profile_id
        ),
        0,
        "two authorized sources must complete without creating a decision"
    );
    assert_eq!(
        sqlite_scalar(
            &root,
            "SELECT attempt_number FROM runs WHERE run_id = ?1",
            run_two
        ),
        1
    );

    let art_first = apollo_cli(
        &root,
        &[
            "artifact",
            &run_two.to_string(),
            &report_ref_first.to_string(),
        ],
    )
    .await;
    assert_eq!(art_first.status.code(), Some(0));

    // --- Deterministic Stop while waiting_for_input: typed exit 8 ---
    let stop_run_submit = apollo_cli(
        &root,
        &[
            "submit",
            "--project",
            "policies",
            "--goal",
            "C4.2 headless stop target",
            "--source",
            "policy-old",
            "--key",
            "c42.headless.stop:001",
        ],
    )
    .await;
    assert_eq!(stop_run_submit.status.code(), Some(0));
    let run_stop: Uuid = serde_json::from_slice::<serde_json::Value>(&stop_run_submit.stdout)
        .unwrap()["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let wait_stop_input = apollo_cli(&root, &["wait", &run_stop.to_string()]).await;
    assert_eq!(wait_stop_input.status.code(), Some(6));

    let stop = apollo_cli(&root, &["stop", &run_stop.to_string()]).await;
    assert_eq!(
        stop.status.code(),
        Some(0),
        "stop stderr={}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let wait_cancel = apollo_cli(&root, &["wait", &run_stop.to_string()]).await;
    assert_eq!(wait_cancel.status.code(), Some(8));

    // --- One source: decision on same run, typed wait exits ---
    let submit_one = [
        "submit",
        "--project",
        "policies",
        "--goal",
        "C4.2 headless missing second source",
        "--source",
        "policy-old",
        "--key",
        "c42.headless.one:001",
    ];
    let submit_one_out = apollo_cli(&root, &submit_one).await;
    assert_eq!(submit_one_out.status.code(), Some(0));
    let run_one: Uuid = serde_json::from_slice::<serde_json::Value>(&submit_one_out.stdout)
        .unwrap()["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let wait_decision = apollo_cli(&root, &["wait", &run_one.to_string()]).await;
    assert_eq!(wait_decision.status.code(), Some(6));
    let wait_dec_json: serde_json::Value = serde_json::from_slice(&wait_decision.stdout).unwrap();
    assert_eq!(wait_dec_json["data"]["state"], "waiting_for_input");
    let decision_id: Uuid = wait_dec_json["data"]["decision"]["decision_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let decide = apollo_cli(
        &root,
        &[
            "decide",
            &run_one.to_string(),
            &decision_id.to_string(),
            "--option",
            "policy-new",
        ],
    )
    .await;
    assert_eq!(
        decide.status.code(),
        Some(0),
        "decide stderr={}",
        String::from_utf8_lossy(&decide.stderr)
    );
    let decide_json: serde_json::Value = serde_json::from_slice(&decide.stdout).unwrap();
    assert_eq!(decide_json["data"]["replayed"], false);

    let decide_replay = apollo_cli(
        &root,
        &[
            "decide",
            &run_one.to_string(),
            &decision_id.to_string(),
            "--option",
            "policy-new",
        ],
    )
    .await;
    assert_eq!(decide_replay.status.code(), Some(0));
    let decide_replay_json: serde_json::Value =
        serde_json::from_slice(&decide_replay.stdout).unwrap();
    assert_eq!(decide_replay_json["data"]["replayed"], true);
    assert_eq!(
        sqlite_scalar(
            &root,
            "SELECT COUNT(*) FROM run_decisions WHERE run_id = ?1",
            run_one
        ),
        1,
        "replay decide must not create another decision row"
    );

    let wait_success = apollo_cli(&root, &["wait", &run_one.to_string()]).await;
    assert_eq!(wait_success.status.code(), Some(0));
    let success_json: serde_json::Value = serde_json::from_slice(&wait_success.stdout).unwrap();
    assert_eq!(success_json["data"]["run_id"], run_one.to_string());
    assert_eq!(
        sqlite_scalar(
            &root,
            "SELECT attempt_number FROM runs WHERE run_id = ?1",
            run_one
        ),
        1,
        "decision must resume the original run"
    );

    let report_ref: Uuid = success_json["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let report_sha = success_json["data"]["outcome"]["report"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let ev0_ref: Uuid = success_json["data"]["outcome"]["evidence"][0]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let ev1_ref: Uuid = success_json["data"]["outcome"]["evidence"][1]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // --- Service restart via foreground serve respawn ---
    serve.stop();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let endpoint = root.join("runtime").join("endpoint.json");
    if endpoint.exists() {
        std::fs::remove_file(&endpoint).expect("clear stale discovery before respawn");
    }
    let _serve2 = ForegroundServe::spawn(&root);
    wait_status_ready(&root, profile_id).await;

    let show = apollo_cli(&root, &["show", &run_one.to_string()]).await;
    assert_eq!(show.status.code(), Some(0));
    let show_json: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(show_json["data"]["state"], "succeeded");
    assert_eq!(show_json["data"]["attempt_number"], 1);

    // Tamper live sources; retained evidence and report must remain exact.
    std::fs::write(scope.join("old.md"), b"# TAMPERED\n").unwrap();
    std::fs::remove_file(scope.join("new.md")).unwrap();

    let art = apollo_cli(
        &root,
        &["artifact", &run_one.to_string(), &report_ref.to_string()],
    )
    .await;
    assert_eq!(art.status.code(), Some(0));
    let art_json: serde_json::Value = serde_json::from_slice(&art.stdout).unwrap();
    assert_eq!(art_json["data"]["sha256"], report_sha);
    let decoded_report = base64::engine::general_purpose::STANDARD
        .decode(art_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(sha256_hex(&decoded_report), report_sha);
    let report_md = std::str::from_utf8(&decoded_report).unwrap();
    assert!(report_md.contains("C4.2 headless missing second source"));

    let ev0 = apollo_cli(
        &root,
        &["evidence", &run_one.to_string(), &ev0_ref.to_string()],
    )
    .await;
    assert_eq!(ev0.status.code(), Some(0));
    let ev0_json: serde_json::Value = serde_json::from_slice(&ev0.stdout).unwrap();
    let ev0_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev0_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev0_bytes, old_bytes);

    let ev1 = apollo_cli(
        &root,
        &["evidence", &run_one.to_string(), &ev1_ref.to_string()],
    )
    .await;
    assert_eq!(ev1.status.code(), Some(0));
    let ev1_json: serde_json::Value = serde_json::from_slice(&ev1.stdout).unwrap();
    let ev1_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev1_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev1_bytes, new_bytes);

    // First two-source report still reachable after restart and source edits.
    let art_two = apollo_cli(
        &root,
        &[
            "artifact",
            &run_two.to_string(),
            &report_ref_first.to_string(),
        ],
    )
    .await;
    assert_eq!(art_two.status.code(), Some(0));
    let art_two_json: serde_json::Value = serde_json::from_slice(&art_two.stdout).unwrap();
    assert_eq!(art_two_json["data"]["sha256"], report_sha_first);
}
