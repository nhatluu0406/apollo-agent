#![cfg(windows)]

//! C5.3a — the `cloud:openai` HTTPS transport through the real `apollo` binary and a foreground
//! `apollo serve`. The service reaches an offline TLS replay of `api.openai.com` only through the
//! test-only replay address and CA; proxy variables point at a counting listener that must stay
//! unused. Keys and inputs are synthetic.

#[path = "../../../crates/service/tests/openai_replay/mod.rs"]
mod openai_replay;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::profile;
use apollo_core::execution::AdapterKind;
use apollo_core::sources::sha256_hex;
use apollo_service::bootstrap::start_service;
use apollo_service::credentials::{install_connection_credential, remove_connection_credential};
use apollo_service::execution::openai::{REPLAY_ADDR_ENV, REPLAY_CA_ENV};
use base64::Engine as _;
use openai_replay::*;
use tempfile::tempdir;
use tokio::process::Command as AsyncCommand;

const PROXY_VARS: [&str; 6] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
];

struct ForegroundServe(Child);

impl ForegroundServe {
    fn spawn(root: &Path, replay: &Replay, ca: &Path, proxy: &str, logs: &Path, tag: &str) -> Self {
        let endpoint = root.join("runtime").join("endpoint.json");
        if endpoint.exists() {
            std::fs::remove_file(&endpoint).unwrap();
        }
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_apollo-runner"));
        cmd.args(["serve", "--data-dir"])
            .arg(root)
            .env(REPLAY_ADDR_ENV, replay.addr.to_string())
            .env(REPLAY_CA_ENV, ca)
            .env("RUST_LOG", "trace")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .stdin(Stdio::null())
            .stdout(File::create(logs.join(format!("{tag}.out"))).unwrap())
            .stderr(File::create(logs.join(format!("{tag}.err"))).unwrap());
        for var in PROXY_VARS {
            cmd.env(var, proxy);
        }
        let child = cmd.spawn().expect("spawn apollo serve");
        let deadline = Instant::now() + Duration::from_secs(30);
        while !(endpoint.exists() && profile::read_discovery(root).is_ok()) {
            assert!(Instant::now() < deadline, "discovery not published");
            std::thread::sleep(Duration::from_millis(50));
        }
        Self(child)
    }
}

impl Drop for ForegroundServe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `(exit code, first stdout JSON line, stdout + stderr text)`.
async fn apollo(root: &Path, args: &[&str]) -> (Option<i32>, serde_json::Value, String) {
    let mut cmd = AsyncCommand::new(env!("CARGO_BIN_EXE_apollo-runner"));
    cmd.arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("CLI timed out")
        .expect("CLI");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let json = serde_json::from_str(stdout.lines().next().unwrap_or("null"))
        .unwrap_or(serde_json::Value::Null);
    (
        out.status.code(),
        json,
        stdout + &String::from_utf8_lossy(&out.stderr),
    )
}

async fn wait_ready(root: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while apollo(root, &["status"]).await.0 != Some(0) {
        assert!(Instant::now() < deadline, "service not ready");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn submit_args(key: &str) -> Vec<&str> {
    vec![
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
        key,
        "--profile",
        "openai",
    ]
}

/// A listener that only counts connections; any accept means a proxy variable was honored.
async fn counting_proxy() -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (url, count)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c53a_openai_https_cli_journey_with_restart_and_redaction() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(scope.join("v1.md"), V1).unwrap();
    std::fs::write(scope.join("v2.md"), V2).unwrap();
    std::fs::write(
        scope.join("ungranted.md"),
        format!("# Private\n\n{UNGRANTED_SENTINEL}\n"),
    )
    .unwrap();
    let replay = Replay::start(Scenario::Ok).await;
    let ca: PathBuf = dir.path().join("replay-ca.pem");
    std::fs::write(&ca, &replay.ca_pem).unwrap();
    let (proxy, proxy_hits) = counting_proxy().await;
    let destination = AdapterKind::CloudOpenai.canonical_destination();

    // The connection, budget scope and key are installed through the library (no wire route).
    let bootstrap = start_service(&root).await.expect("provision");
    let store = bootstrap.store.clone();
    store
        .register_fixture_project_with_scope(PROJECT, &scope)
        .unwrap();
    store
        .register_fixture_source(PROJECT, SRC_V1, Some("v1.md"))
        .unwrap();
    store
        .register_fixture_source(PROJECT, SRC_V2, Some("v2.md"))
        .unwrap();
    store
        .exec_put_budget_scope("openai-scope", 2, None, None, None)
        .unwrap();
    store
        .exec_put_connection("openai-main", destination, "openai-scope", false)
        .unwrap();
    install_connection_credential(&store, &root, "openai-main", SYNTHETIC_KEY).unwrap();
    bootstrap.shutdown().await.unwrap();

    let serve = ForegroundServe::spawn(&root, &replay, &ca, &proxy, &logs, "serve1");
    wait_ready(&root).await;
    let mut transcript = String::new();

    let put = [
        "execution",
        "profile",
        "put",
        "openai",
        "--adapter",
        "cloud:openai",
        "--connection",
        "openai-main",
        "--model",
        MODEL,
        "--timeout-ms",
        "30000",
    ];
    let (code, profile, out) = apollo(&root, &put).await;
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(profile["data"]["destination_id"], destination);
    transcript += &out;

    // Unapproved destination exits 4 and cold readiness exits 5, both without a connection.
    let (code, _, out) = apollo(&root, &submit_args("c53a.cli.unapproved")).await;
    assert_eq!(code, Some(4), "{out}");
    let set = [
        "execution",
        "destination",
        "set",
        "--project",
        PROJECT,
        "--destination",
        destination,
        "--approve",
        "--note",
        "synthetic replay only",
    ];
    let (code, _, out) = apollo(&root, &set).await;
    assert_eq!(code, Some(0), "{out}");
    let (code, _, out) = apollo(&root, &submit_args("c53a.cli.cold")).await;
    assert_eq!(code, Some(5), "{out}");

    let (code, probe, out) = apollo(&root, &["execution", "probe", "openai"]).await;
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(probe["data"]["readiness_state"], "fresh");
    assert_eq!(probe["data"]["capability_state"], "ready");
    assert_eq!(probe["data"]["sign_in_state"], "signed_in");
    assert_eq!(probe["data"]["adapter_version"], "api:openai-responses/1");
    transcript += &out;
    assert_eq!(replay.accepts(), 0, "rejections and probe connect nowhere");

    // Success: submit, wait, show and reopen the report.
    let (code, adm, out) = apollo(&root, &submit_args("c53a.cli.ok")).await;
    assert_eq!(code, Some(0), "{out}");
    let run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, done, out) = apollo(&root, &["wait", &run]).await;
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(done["data"]["state"], "succeeded");
    transcript += &out;
    let report_ref = done["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .to_string();
    let report_sha = done["data"]["outcome"]["report"]["sha256"].clone();
    let (code, shown, out) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    transcript += &out;
    let execution = shown["data"]["execution"].clone();
    assert_eq!(execution["provider_request_id"], RESPONSE_ID);
    assert_eq!(execution["usage"]["status"], "reconciled");
    assert_eq!(execution["resolved"]["model_version"], MODEL);
    let (code, art, out) = apollo(&root, &["artifact", &run, &report_ref]).await;
    assert_eq!(code, Some(0));
    assert_eq!(art["data"]["sha256"], report_sha);
    transcript += &out;
    assert_eq!(replay.request_count(), 1);
    let request = &replay.requests()[0];
    assert_eq!(request.header("host"), Some("api.openai.com"));
    assert!(!String::from_utf8_lossy(&request.body).contains(UNGRANTED_SENTINEL));

    // Stop while the response is in flight: wait exits 8 and no report is published.
    replay.set(Scenario::HangResponse);
    let (code, adm, _) = apollo(&root, &submit_args("c53a.cli.stop")).await;
    assert_eq!(code, Some(0));
    let stop_run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(20);
    while replay.request_count() < 2 {
        assert!(Instant::now() < deadline, "request not in flight");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (code, _, out) = apollo(&root, &["stop", &stop_run]).await;
    assert_eq!(code, Some(0), "{out}");
    let (code, cancelled, out) = apollo(&root, &["wait", &stop_run]).await;
    assert_eq!(code, Some(8), "{out}");
    assert!(cancelled["data"]["outcome"]["report"].is_null());
    transcript += &out;

    // A provider 500 fails typed (wait exits 7) after exactly one request.
    replay.set(Scenario::Status(500));
    let (code, adm, _) = apollo(&root, &submit_args("c53a.cli.500")).await;
    assert_eq!(code, Some(0));
    let failed_run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, failed, out) = apollo(&root, &["wait", &failed_run]).await;
    assert_eq!(code, Some(7), "{out}");
    assert_eq!(failed["data"]["outcome"]["reason"], "provider_error");
    assert!(failed["data"]["outcome"]["report"].is_null());
    transcript += &out;
    assert_eq!(replay.request_count(), 3);

    // Restart: the receipt and report reopen unchanged and nothing is resent.
    drop(serve);
    let serve = ForegroundServe::spawn(&root, &replay, &ca, &proxy, &logs, "serve2");
    wait_ready(&root).await;
    let (code, reshown, out) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    assert_eq!(reshown["data"]["execution"], execution);
    transcript += &out;
    let (code, reopened, _) = apollo(&root, &["artifact", &run, &report_ref]).await;
    assert_eq!(code, Some(0));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(reopened["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(serde_json::json!(sha256_hex(&bytes)), report_sha);
    assert_eq!(replay.request_count(), 3, "restart never resends");

    // Removed credential: admission exits 4 with no connection.
    drop(serve);
    let offline = start_service(&root).await.unwrap();
    remove_connection_credential(&offline.store, &root, "openai-main").unwrap();
    offline.shutdown().await.unwrap();
    let _serve = ForegroundServe::spawn(&root, &replay, &ca, &proxy, &logs, "serve3");
    wait_ready(&root).await;
    let (code, probe, out) = apollo(&root, &["execution", "probe", "openai"]).await;
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(probe["data"]["sign_in_state"], "not_signed_in");
    let (code, _, out) = apollo(&root, &submit_args("c53a.cli.nocred")).await;
    assert_eq!(code, Some(4), "{out}");
    transcript += &out;

    assert_eq!(replay.accepts(), 3, "one connection per dispatched request");
    assert_eq!(
        proxy_hits.load(Ordering::SeqCst),
        0,
        "proxy variables ignored"
    );
    for needle in [SYNTHETIC_KEY, RAW_PAYLOAD_MARKER] {
        assert!(!transcript.contains(needle), "{needle} in CLI output");
    }
    drop(_serve);
    let mut logged = 0;
    for entry in std::fs::read_dir(&logs).unwrap().flatten() {
        let text = String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).to_string();
        logged += text.len();
        for needle in [SYNTHETIC_KEY, RAW_PAYLOAD_MARKER] {
            assert!(
                !text.contains(needle),
                "{needle} in {}",
                entry.path().display()
            );
        }
    }
    assert!(logged > 0, "trace-level service logs were captured");
    assert_no_leak_in_tree(&root);
}
