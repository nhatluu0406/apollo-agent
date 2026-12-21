//! OpenAI Windows smoke offline harness: production CLI + service path against TLS replay only.

#[path = "../../../crates/service/tests/openai_replay/mod.rs"]
mod openai_replay;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use apollo_service::execution::openai::{REPLAY_ADDR_ENV, REPLAY_CA_ENV};
use base64::Engine;
use openai_replay::*;
use openai_smoke_setup::{
    provision_profile, ProvisionLimits, CONNECTION, DEST, PROFILE, PROJECT, SRC_V1, SRC_V2,
};
use tempfile::tempdir;

fn repo_fixture_scope() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/openai-smoke")
        .canonicalize()
        .expect("openai smoke fixture scope")
}

fn apollo(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_apollo-runner"))
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .output()
        .expect("apollo");
    let code = out.status.code().unwrap_or(-1);
    (
        code,
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr),
    )
}

fn spawn_serve(root: &Path, replay: &Replay, ca: &Path, logs: &Path) -> std::process::Child {
    let endpoint = root.join("runtime/endpoint.json");
    if endpoint.exists() {
        std::fs::remove_file(&endpoint).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_apollo-runner"))
        .args(["serve", "--data-dir"])
        .arg(root)
        .env(REPLAY_ADDR_ENV, replay.addr.to_string())
        .env(REPLAY_CA_ENV, ca)
        .stdin(Stdio::null())
        .stdout(File::create(logs.join("serve.out")).unwrap())
        .stderr(File::create(logs.join("serve.err")).unwrap())
        .spawn()
        .expect("serve")
}

fn wait_ready(root: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while apollo(root, &["status"]).0 != 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openai_smoke_harness_offline_replay_journey() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let scope = {
        let src = repo_fixture_scope();
        let dest = dir.path().join("scope");
        std::fs::create_dir_all(&dest).unwrap();
        for name in ["v1.md", "v2.md"] {
            std::fs::copy(src.join(name), dest.join(name)).unwrap();
        }
        dest
    };
    let key = dir.path().join("key");
    std::fs::write(&key, SYNTHETIC_KEY).unwrap();
    provision_profile(
        &root,
        Some(&key),
        ProvisionLimits::default(),
        Some(scope.as_path()),
    )
    .await
    .expect("provision_profile");

    let replay = Replay::start(Scenario::Ok).await;
    let ca = dir.path().join("replay-ca.pem");
    std::fs::write(&ca, &replay.ca_pem).unwrap();

    let mut serve = spawn_serve(&root, &replay, &ca, &logs);
    wait_ready(&root);

    let (dest_code, dest_out) = apollo(
        &root,
        &[
            "execution",
            "destination",
            "set",
            "--project",
            PROJECT,
            "--destination",
            DEST,
            "--approve",
            "--note",
            "offline harness synthetic replay only",
        ],
    );
    assert_eq!(dest_code, 0, "{dest_out}");

    let (put_code, put_out) = apollo(
        &root,
        &[
            "execution",
            "profile",
            "put",
            PROFILE,
            "--adapter",
            "cloud:openai",
            "--connection",
            CONNECTION,
            "--model",
            MODEL,
            "--timeout-ms",
            "120000",
        ],
    );
    assert_eq!(put_code, 0, "{put_out}");

    assert_eq!(apollo(&root, &["execution", "probe", PROFILE]).0, 0);
    assert_eq!(replay.accepts(), 0, "probe must not open outbound TCP");

    let (_, adm_text) = apollo(
        &root,
        &[
            "submit",
            "--project",
            PROJECT,
            "--goal",
            "Compare release notes",
            "--source",
            SRC_V1,
            "--source",
            SRC_V2,
            "--key",
            "openai.smoke.harness.ok",
            "--profile",
            PROFILE,
        ],
    );
    let adm: serde_json::Value =
        serde_json::from_str(adm_text.lines().next().unwrap_or("null")).unwrap();
    let run_id = adm["data"]["run_id"].as_str().unwrap();
    let (wait_code, wait_text) = apollo(&root, &["wait", run_id]);
    if wait_code != 0 {
        let err_log = std::fs::read_to_string(logs.join("serve.err")).unwrap_or_default();
        panic!(
            "wait failed ({wait_code}): {wait_text}\nreplay accepts={} requests={}\nserve.err:\n{err_log}",
            replay.accepts(),
            replay.request_count()
        );
    }
    let done: serde_json::Value =
        serde_json::from_str(wait_text.lines().next().unwrap_or("null")).unwrap();
    assert_eq!(done["data"]["state"], "succeeded");
    let report = done["data"]["outcome"]["report"]
        .as_object()
        .expect("report");
    let report_ref = report["ref_id"].as_str().expect("report ref_id");
    let report_sha = report["sha256"].as_str().expect("report sha256");
    let evidence = done["data"]["outcome"]["evidence"]
        .as_array()
        .expect("pinned evidence");
    assert_eq!(evidence.len(), 2);
    let markers = ["Status: Draft", "Gate: Offline"];

    let (show_code, show_text) = apollo(&root, &["show", run_id]);
    assert_eq!(show_code, 0);
    let show: serde_json::Value =
        serde_json::from_str(show_text.lines().next().unwrap_or("null")).unwrap();
    let execution_snapshot = show["data"]["execution"].clone();
    assert_eq!(execution_snapshot["resolved"]["model"], MODEL);
    assert_eq!(execution_snapshot["usage"]["status"], "reconciled");
    assert_eq!(replay.request_count(), 1);

    let _ = serve.kill();
    let _ = serve.wait();

    serve = spawn_serve(&root, &replay, &ca, &logs);
    wait_ready(&root);
    assert_eq!(replay.request_count(), 1, "restart must not resubmit");

    let (show2_code, show2_text) = apollo(&root, &["show", run_id]);
    assert_eq!(show2_code, 0);
    let show2: serde_json::Value =
        serde_json::from_str(show2_text.lines().next().unwrap_or("null")).unwrap();
    assert_eq!(show2["data"]["execution"], execution_snapshot);

    let (art_code, art_text) = apollo(&root, &["artifact", run_id, report_ref]);
    assert_eq!(art_code, 0, "{art_text}");
    let art: serde_json::Value =
        serde_json::from_str(art_text.lines().next().unwrap_or("null")).unwrap();
    assert_eq!(art["data"]["sha256"].as_str(), Some(report_sha));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(art["data"]["bytes"].as_str().expect("artifact bytes"))
        .expect("base64 artifact");
    let artifact_body = String::from_utf8_lossy(&bytes);
    assert!(
        artifact_body.contains("Status: Draft") && artifact_body.contains("Gate: Offline"),
        "artifact must match synthetic comparison"
    );
    let reopened_report = show2["data"]["outcome"]["report"]
        .as_object()
        .expect("report");
    assert_eq!(reopened_report["ref_id"].as_str(), Some(report_ref));
    assert_eq!(reopened_report["sha256"].as_str(), Some(report_sha));

    for (idx, ev) in evidence.iter().enumerate() {
        let ev_ref = ev["ref_id"].as_str().expect("evidence ref");
        let ev_sha = ev["sha256"].as_str().expect("evidence sha");
        let (ev_code, ev_text) = apollo(&root, &["evidence", run_id, ev_ref]);
        assert_eq!(ev_code, 0, "{ev_text}");
        let envelope: serde_json::Value =
            serde_json::from_str(ev_text.lines().next().unwrap_or("null")).unwrap();
        assert_eq!(envelope["data"]["sha256"].as_str(), Some(ev_sha));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(envelope["data"]["bytes"].as_str().expect("bytes"))
            .expect("evidence base64");
        let body = String::from_utf8_lossy(&bytes);
        assert!(
            body.contains(markers[idx]),
            "evidence[{idx}] missing marker {}",
            markers[idx]
        );
    }

    let requests = replay.requests();
    let body = String::from_utf8_lossy(&requests[0].body);
    assert!(body.contains("Status: Draft") && body.contains("Gate: Offline"));
    for needle in [SYNTHETIC_KEY, UNGRANTED_SENTINEL] {
        assert!(!show_text.contains(needle), "{needle} leaked in CLI output");
    }

    let _ = serve.kill();
    let _ = serve.wait();
}
