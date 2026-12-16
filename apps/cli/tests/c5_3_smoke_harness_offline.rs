//! C5.3 offline harness: production CLI + service path against TLS replay only.

#[path = "../../../crates/service/tests/openai_replay/mod.rs"]
mod openai_replay;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use apollo_core::execution::AdapterKind;
use apollo_service::bootstrap::start_service;
use apollo_service::execution::openai::{REPLAY_ADDR_ENV, REPLAY_CA_ENV};
use c53_smoke_setup::{CONNECTION, DEST, PROFILE, PROJECT, SRC_V1, SRC_V2};
use openai_replay::*;
use tempfile::tempdir;

fn repo_fixture_scope() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/c5_3_smoke/scope")
        .canonicalize()
        .expect("c5_3 smoke scope fixture")
}

fn apollo(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_apollo"))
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
    Command::new(env!("CARGO_BIN_EXE_apollo"))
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c53_smoke_harness_offline_replay_journey() {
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
    let replay = Replay::start(Scenario::Ok).await;
    let ca = dir.path().join("replay-ca.pem");
    std::fs::write(&ca, &replay.ca_pem).unwrap();

    let bootstrap = start_service(&root).await.expect("bootstrap");
    use apollo_service::credentials::install_connection_credential;
    bootstrap
        .store
        .exec_put_budget_scope("openai-scope", 2, None, None, None)
        .unwrap();
    bootstrap
        .store
        .exec_put_connection(CONNECTION, DEST, "openai-scope", false)
        .unwrap();
    install_connection_credential(&bootstrap.store, &root, CONNECTION, SYNTHETIC_KEY).unwrap();
    bootstrap
        .store
        .register_fixture_project_with_scope(PROJECT, scope.as_path())
        .unwrap();
    for (id, file) in [(SRC_V1, "v1.md"), (SRC_V2, "v2.md")] {
        bootstrap
            .store
            .register_fixture_source(PROJECT, id, Some(file))
            .unwrap();
    }
    bootstrap.shutdown().await.unwrap();

    let mut serve = spawn_serve(&root, &replay, &ca, &logs);
    let deadline = Instant::now() + Duration::from_secs(20);
    while apollo(&root, &["status"]).0 != 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }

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

    let (_, adm) = {
        let (code, text) = apollo(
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
                "c53.harness.ok",
                "--profile",
                PROFILE,
            ],
        );
        assert_eq!(code, 0, "{text}");
        let json: serde_json::Value =
            serde_json::from_str(text.lines().next().unwrap_or("null")).unwrap();
        (code, json)
    };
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
    assert!(done["data"]["outcome"]["report"].is_object());

    let (show_code, show_text) = apollo(&root, &["show", run_id]);
    assert_eq!(show_code, 0);
    let show: serde_json::Value =
        serde_json::from_str(show_text.lines().next().unwrap_or("null")).unwrap();
    let execution = &show["data"]["execution"];
    assert_eq!(execution["resolved"]["model"], MODEL);
    assert_eq!(execution["usage"]["status"], "reconciled");
    assert_eq!(replay.request_count(), 1);
    assert_eq!(AdapterKind::CloudOpenai.canonical_destination(), DEST);

    let requests = replay.requests();
    let body = String::from_utf8_lossy(&requests[0].body);
    assert!(body.contains("Status: Draft") && body.contains("Gate: Offline"));
    for needle in [SYNTHETIC_KEY, UNGRANTED_SENTINEL] {
        assert!(!show_text.contains(needle), "{needle} leaked in CLI output");
    }

    let _ = serve.kill();
    let _ = serve.wait();
}

/// Exercises `c53-smoke-setup` library provision (DPAPI + execution rows) under Tokio.
#[tokio::test]
async fn c53_harness_setup_library_matches_service_bootstrap() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let key = dir.path().join("key");
    std::fs::write(&key, SYNTHETIC_KEY).unwrap();
    let scope = repo_fixture_scope();
    c53_smoke_setup::provision_profile(
        &root,
        Some(&key),
        c53_smoke_setup::ProvisionLimits {
            max_concurrency: 2,
            period_token_cap: None,
            period_request_cap: None,
            period_cost_micros_usd_cap: None,
        },
        Some(scope.as_path()),
    )
    .await
    .expect("provision_profile");
}
