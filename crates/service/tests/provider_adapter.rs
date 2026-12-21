#![cfg(windows)]

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apollo_client::ApiClient;
use apollo_core::sources::{sha256_hex, PinnedSource, MEDIA_TYPE_MARKDOWN};
use apollo_core::wire::{RunState, Submit};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::executor::ExecutorConfig;
use apollo_service::provider::{
    OpenAiResponsesAdapter, ProviderError, DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_PROVIDER_TIMEOUT,
    PINNED_OPENAI_MODEL_SNAPSHOT, PINNED_OPENAI_RESPONSES_ENDPOINT,
};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use base64::Engine as _;
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::Notify;
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

const SYNTH_API_KEY: &str = "sk-synth-secret-token-do-not-leak";
const UNGRANTED_SENTINEL: &str = "UNGRANTED_SENTINEL_DO_NOT_SEND_777";
const PROVIDER_ERR_BODY_SENTINEL: &str = "PROVIDER_ERR_SECRET_BODY_999";

#[derive(Clone, Debug)]
struct CapturedRequest {
    auth_header: Option<String>,
    content_type: Option<String>,
    raw_body: String,
    json_body: Value,
}

#[derive(Clone)]
enum ReplayBehavior {
    Static {
        status: StatusCode,
        location: Option<String>,
        body: String,
    },
    Delay {
        delay: Duration,
        status: StatusCode,
        body: String,
    },
    HoldUntilNotified {
        arrived: Arc<Notify>,
        release: Arc<Notify>,
        status: StatusCode,
        body: String,
    },
}

#[derive(Clone)]
struct ReplayState {
    behavior: Arc<Mutex<ReplayBehavior>>,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    request_count: Arc<AtomicUsize>,
}

struct LocalReplayServer {
    addr: SocketAddr,
    state: ReplayState,
    handle: tokio::task::JoinHandle<()>,
}

impl LocalReplayServer {
    async fn start(behavior: ReplayBehavior) -> Self {
        let state = ReplayState {
            behavior: Arc::new(Mutex::new(behavior)),
            captured: Arc::new(Mutex::new(Vec::new())),
            request_count: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/v1/responses", post(handle_replay))
            .with_state(state.clone());

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind local replay listener");
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            addr,
            state,
            handle,
        }
    }

    fn set_behavior(&self, behavior: ReplayBehavior) {
        *self.state.behavior.lock().unwrap() = behavior;
    }

    fn request_count(&self) -> usize {
        self.state.request_count.load(Ordering::SeqCst)
    }

    fn captured_requests(&self) -> Vec<CapturedRequest> {
        self.state.captured.lock().unwrap().clone()
    }
}

impl Drop for LocalReplayServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn handle_replay(
    State(state): State<ReplayState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.request_count.fetch_add(1, Ordering::SeqCst);
    let raw_body = String::from_utf8_lossy(&body).to_string();
    let json_body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state.captured.lock().unwrap().push(CapturedRequest {
        auth_header: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string),
        content_type: headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string),
        raw_body,
        json_body,
    });

    let behavior = state.behavior.lock().unwrap().clone();
    match behavior {
        ReplayBehavior::Static {
            status,
            location,
            body,
        } => {
            if let Some(loc) = location {
                (status, [("location", loc)], body).into_response()
            } else {
                (status, [("content-type", "application/json")], body).into_response()
            }
        }
        ReplayBehavior::Delay {
            delay,
            status,
            body,
        } => {
            tokio::time::sleep(delay).await;
            (status, [("content-type", "application/json")], body).into_response()
        }
        ReplayBehavior::HoldUntilNotified {
            arrived,
            release,
            status,
            body,
        } => {
            arrived.notify_waiters();
            release.notified().await;
            (status, [("content-type", "application/json")], body).into_response()
        }
    }
}

fn setup_synthetic_scope(scope: &Path) -> (Vec<u8>, Vec<u8>) {
    std::fs::create_dir_all(scope).unwrap();
    let v1 = b"# Release Notes\n\n- Target: Windows x64\n- Status: Draft\n".to_vec();
    let v2 = b"# Release Notes\n\n- Target: Windows x64\n- Status: Qualified\n- Gate: Offline\n"
        .to_vec();
    std::fs::write(scope.join("v1.md"), &v1).unwrap();
    std::fs::write(scope.join("v2.md"), &v2).unwrap();
    // Ungranted sibling file containing sentinel that must NEVER enter the provider payload.
    std::fs::write(
        scope.join("ungranted.md"),
        format!("# Private\n\nSecret: {UNGRANTED_SENTINEL}\n"),
    )
    .unwrap();
    (v1, v2)
}

fn register_synthetic_project(svc: &RunningService, scope: &Path) {
    svc.store
        .register_fixture_project_with_scope("release-docs", scope)
        .unwrap();
    svc.store
        .register_fixture_source("release-docs", "src_v1", Some("v1.md"))
        .unwrap();
    svc.store
        .register_fixture_source("release-docs", "src_v2", Some("v2.md"))
        .unwrap();
}

fn valid_structured_payload_json() -> String {
    json!({
        "summary": {
            "shared_lines": 3,
            "removed_lines": 1,
            "added_lines": 2
        },
        "removed": [
            { "line_number": 4, "text": "- Status: Draft" }
        ],
        "added": [
            { "line_number": 4, "text": "- Status: Qualified" },
            { "line_number": 5, "text": "- Gate: Offline" }
        ],
        "citations": [
            { "source_id": "src_v1", "line_number": 1, "excerpt": "# Release Notes" },
            { "source_id": "src_v2", "line_number": 1, "excerpt": "# Release Notes" },
            { "source_id": "src_v1", "line_number": 4, "excerpt": "- Status: Draft" },
            { "source_id": "src_v2", "line_number": 4, "excerpt": "- Status: Qualified" },
            { "source_id": "src_v2", "line_number": 5, "excerpt": "- Gate: Offline" }
        ]
    })
    .to_string()
}

fn wrap_valid_responses_envelope(model: &str, inner_text: &str) -> String {
    json!({
        "id": "resp_c52_replay_0001",
        "object": "response",
        "status": "completed",
        "model": model,
        "error": null,
        "incomplete_details": null,
        "output": [
            {
                "id": "msg_c52_replay_0001",
                "type": "message",
                "status": "completed",
                "role": "assistant",
                "content": [
                    {
                        "type": "output_text",
                        "text": inner_text,
                        "annotations": []
                    }
                ]
            }
        ],
        "usage": {
            "input_tokens": 182,
            "output_tokens": 124,
            "total_tokens": 306
        }
    })
    .to_string()
}

fn build_apollo_cli() -> PathBuf {
    let build = std::process::Command::new(env!("CARGO"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "build",
            "--locked",
            "-p",
            "apollo-cli",
            "--bin",
            "apollo-runner",
            "--message-format=json",
        ])
        .output()
        .expect("spawn cargo build for apollo CLI");
    assert!(
        build.status.success(),
        "build apollo CLI failed: {}\n{}",
        String::from_utf8_lossy(&build.stderr),
        String::from_utf8_lossy(&build.stdout)
    );
    build
        .stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .filter(|message| {
            message["reason"] == "compiler-artifact" && message["target"]["name"] == "apollo-runner"
        })
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .expect("Cargo did not report the apollo executable")
}

async fn run_apollo_cli(exe: &Path, root: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new(exe);
    command
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(15), command.output())
        .await
        .expect("apollo CLI timed out")
        .expect("apollo CLI spawn")
}

#[derive(Clone, Default)]
struct LogCaptureWriter {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl LogCaptureWriter {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.buf.lock().unwrap()).to_string()
    }
}

struct SharedBufGuard(Arc<Mutex<Vec<u8>>>);

impl io::Write for SharedBufGuard {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogCaptureWriter {
    type Writer = SharedBufGuard;
    fn make_writer(&'a self) -> Self::Writer {
        SharedBufGuard(Arc::clone(&self.buf))
    }
}

#[test]
fn c5_2_adapter_pins_endpoint_model_loopback_and_redacts_debug() {
    let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 18080);
    let non_loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 443);

    assert_eq!(
        OpenAiResponsesAdapter::new_local_replay(
            non_loopback,
            SYNTH_API_KEY,
            PINNED_OPENAI_RESPONSES_ENDPOINT,
            PINNED_OPENAI_MODEL_SNAPSHOT,
            DEFAULT_PROVIDER_TIMEOUT,
            DEFAULT_MAX_RESPONSE_BYTES,
        )
        .unwrap_err(),
        ProviderError::Configuration("non_loopback_replay_rejected")
    );

    assert_eq!(
        OpenAiResponsesAdapter::new_local_replay(
            loopback,
            SYNTH_API_KEY,
            "https://example.com/v1/responses",
            PINNED_OPENAI_MODEL_SNAPSHOT,
            DEFAULT_PROVIDER_TIMEOUT,
            DEFAULT_MAX_RESPONSE_BYTES,
        )
        .unwrap_err(),
        ProviderError::Configuration("unpinned_endpoint")
    );

    assert_eq!(
        OpenAiResponsesAdapter::new_local_replay(
            loopback,
            SYNTH_API_KEY,
            PINNED_OPENAI_RESPONSES_ENDPOINT,
            "gpt-5.4-mini",
            DEFAULT_PROVIDER_TIMEOUT,
            DEFAULT_MAX_RESPONSE_BYTES,
        )
        .unwrap_err(),
        ProviderError::Configuration("unpinned_model_snapshot")
    );

    let adapter = OpenAiResponsesAdapter::new_local_replay(
        loopback,
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        DEFAULT_PROVIDER_TIMEOUT,
        DEFAULT_MAX_RESPONSE_BYTES,
    )
    .expect("valid pinned local replay adapter");

    let dbg = format!("{adapter:?}");
    assert!(dbg.contains("[REDACTED]"));
    assert!(!dbg.contains(SYNTH_API_KEY));
}

#[tokio::test]
async fn c5_2_offline_success_verifies_exact_payload_sentinel_and_cli_exact_reads() {
    let exe = build_apollo_cli();
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let (v1_bytes, v2_bytes) = setup_synthetic_scope(&scope);

    let replay = LocalReplayServer::start(ReplayBehavior::Static {
        status: StatusCode::OK,
        location: None,
        body: wrap_valid_responses_envelope(
            PINNED_OPENAI_MODEL_SNAPSHOT,
            &valid_structured_payload_json(),
        ),
    })
    .await;

    let adapter = OpenAiResponsesAdapter::new_local_replay(
        replay.addr,
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        DEFAULT_PROVIDER_TIMEOUT,
        DEFAULT_MAX_RESPONSE_BYTES,
    )
    .unwrap();

    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                provider: Some(adapter),
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap();
    register_synthetic_project(&svc, &scope);

    // Submit and wait through the real apollo CLI.
    let goal = "Compare synthetic release notes v1 and v2";
    let submit = run_apollo_cli(
        &exe,
        &root,
        &[
            "submit",
            "--project",
            "release-docs",
            "--goal",
            goal,
            "--source",
            "src_v1",
            "--source",
            "src_v2",
            "--key",
            "c52.cli.ok:001",
        ],
    )
    .await;
    assert_eq!(
        submit.status.code(),
        Some(0),
        "submit stderr={}",
        String::from_utf8_lossy(&submit.stderr)
    );
    let submit_json: Value = serde_json::from_slice(&submit.stdout).unwrap();
    let task_id: Uuid = submit_json["data"]["task_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let run_id: Uuid = submit_json["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let wait = run_apollo_cli(&exe, &root, &["wait", &run_id.to_string()]).await;
    assert_eq!(
        wait.status.code(),
        Some(0),
        "wait stderr={}",
        String::from_utf8_lossy(&wait.stderr)
    );
    let wait_json: Value = serde_json::from_slice(&wait.stdout).unwrap();
    assert_eq!(wait_json["data"]["task_id"], task_id.to_string());
    assert_eq!(wait_json["data"]["run_id"], run_id.to_string());
    assert_eq!(wait_json["data"]["state"], "succeeded");
    assert_eq!(
        wait_json["data"]["outcome"]["checks"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    let report_ref_id: Uuid = wait_json["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let report_sha = wait_json["data"]["outcome"]["report"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let ev0_ref_id: Uuid = wait_json["data"]["outcome"]["evidence"][0]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let ev1_ref_id: Uuid = wait_json["data"]["outcome"]["evidence"][1]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Assert exact outbound payload at the transport boundary.
    assert_eq!(replay.request_count(), 1, "must perform exactly one call");
    let captured = replay.captured_requests();
    assert_eq!(captured.len(), 1);
    let req = &captured[0];
    assert_eq!(
        req.auth_header.as_deref(),
        Some("Bearer sk-synth-secret-token-do-not-leak")
    );
    assert_eq!(req.content_type.as_deref(), Some("application/json"));

    let obj = req.json_body.as_object().expect("JSON request object");
    let actual_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    let expected_keys: BTreeSet<&str> = [
        "model",
        "instructions",
        "input",
        "text",
        "tools",
        "tool_choice",
        "parallel_tool_calls",
        "store",
        "service_tier",
        "max_output_tokens",
        "reasoning",
    ]
    .into_iter()
    .collect();
    assert_eq!(actual_keys, expected_keys, "fixed request field set");

    assert_eq!(obj["model"], PINNED_OPENAI_MODEL_SNAPSHOT);
    assert_eq!(obj["tools"], json!([]));
    assert_eq!(obj["tool_choice"], "none");
    assert_eq!(obj["parallel_tool_calls"], false);
    assert_eq!(obj["store"], false);
    assert_eq!(obj["service_tier"], "default");
    assert_eq!(obj["text"]["format"]["type"], "json_schema");
    assert_eq!(obj["text"]["format"]["name"], "apollo_comparison_v1");
    assert_eq!(obj["text"]["format"]["strict"], true);

    let prompt = obj["input"][0]["content"].as_str().unwrap();
    assert!(prompt.contains(goal));
    assert!(prompt.contains("src_v1"));
    assert!(prompt.contains(&sha256_hex(&v1_bytes)));
    assert!(prompt.contains("src_v2"));
    assert!(prompt.contains(&sha256_hex(&v2_bytes)));
    assert!(
        !req.raw_body.contains(UNGRANTED_SENTINEL),
        "ungranted sentinel must never enter provider request"
    );
    assert!(
        !req.raw_body.contains(&ev0_ref_id.to_string())
            && !req.raw_body.contains(&ev1_ref_id.to_string()),
        "internal revision UUIDs must not enter provider request"
    );
    assert!(
        !req.raw_body.contains(&scope.to_string_lossy().to_string())
            && !req.raw_body.contains("v1.md")
            && !req.raw_body.contains("v2.md"),
        "local paths must not enter provider request"
    );

    // Mutate source on disk and prove exact post-publication CLI reads preserve original IDs and bytes.
    std::fs::write(scope.join("v1.md"), b"# Mutated after run\n").unwrap();

    let show = run_apollo_cli(&exe, &root, &["show", &run_id.to_string()]).await;
    assert_eq!(show.status.code(), Some(0));
    let show_json: Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(show_json["data"]["task_id"], task_id.to_string());
    assert_eq!(show_json["data"]["run_id"], run_id.to_string());

    let art = run_apollo_cli(
        &exe,
        &root,
        &["artifact", &run_id.to_string(), &report_ref_id.to_string()],
    )
    .await;
    assert_eq!(art.status.code(), Some(0));
    let art_json: Value = serde_json::from_slice(&art.stdout).unwrap();
    let report_bytes = base64::engine::general_purpose::STANDARD
        .decode(art_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(sha256_hex(&report_bytes), report_sha);
    let report_md = std::str::from_utf8(&report_bytes).unwrap();
    assert!(report_md.contains("# Comparison Report"));
    assert!(report_md.contains(goal));
    assert!(!report_md.contains(UNGRANTED_SENTINEL));

    let ev0 = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &run_id.to_string(), &ev0_ref_id.to_string()],
    )
    .await;
    assert_eq!(ev0.status.code(), Some(0));
    let ev0_json: Value = serde_json::from_slice(&ev0.stdout).unwrap();
    let ev0_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev0_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev0_bytes, v1_bytes);

    let ev1 = run_apollo_cli(
        &exe,
        &root,
        &["evidence", &run_id.to_string(), &ev1_ref_id.to_string()],
    )
    .await;
    assert_eq!(ev1.status.code(), Some(0));
    let ev1_json: Value = serde_json::from_slice(&ev1.stdout).unwrap();
    let ev1_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev1_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev1_bytes, v2_bytes);

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn c5_2_provider_unavailable_redirect_timeout_oversize_and_redacted_diagnostics() {
    let log_writer = LogCaptureWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log_writer.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    setup_synthetic_scope(&scope);

    let replay = LocalReplayServer::start(ReplayBehavior::Static {
        status: StatusCode::SERVICE_UNAVAILABLE,
        location: None,
        body: format!(
            "{{\"error\":{{\"message\":\"{PROVIDER_ERR_BODY_SENTINEL}\",\"type\":\"server_error\"}}}}"
        ),
    })
    .await;

    let adapter = OpenAiResponsesAdapter::new_local_replay(
        replay.addr,
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        Duration::from_millis(250),
        4096,
    )
    .unwrap();

    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                provider: Some(adapter),
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap();
    register_synthetic_project(&svc, &scope);

    let client = ApiClient::connect(&root).await.unwrap();

    // 1. Provider 503 unavailable -> fails closed, zero retries, retained evidence, redacted diagnostics.
    let adm1 = client
        .submit_task(
            "c52.unavail:001",
            &Submit {
                project_id: "release-docs".into(),
                goal: "Unavailable check".into(),
                source_ids: vec!["src_v1".into(), "src_v2".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let snap1 = client.wait_for_run(adm1.run_id).await.unwrap();
    assert_eq!(snap1.state, RunState::Failed);
    let out1 = snap1.outcome.as_ref().unwrap();
    assert_eq!(out1.reason.as_deref(), Some("provider_unavailable"));
    assert!(out1.report.is_none());
    assert_eq!(out1.evidence.len(), 2);
    assert_eq!(replay.request_count(), 1, "zero automatic retries on 503");

    // 2. 302 redirect -> rejected without following.
    replay.set_behavior(ReplayBehavior::Static {
        status: StatusCode::FOUND,
        location: Some(format!("http://{}/v1/responses", replay.addr)),
        body: String::new(),
    });
    let adm2 = client
        .submit_task(
            "c52.redirect:001",
            &Submit {
                project_id: "release-docs".into(),
                goal: "Redirect check".into(),
                source_ids: vec!["src_v1".into(), "src_v2".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let snap2 = client.wait_for_run(adm2.run_id).await.unwrap();
    assert_eq!(snap2.state, RunState::Failed);
    assert_eq!(
        snap2.outcome.as_ref().unwrap().reason.as_deref(),
        Some("provider_unavailable")
    );
    assert!(snap2.outcome.as_ref().unwrap().report.is_none());
    assert_eq!(replay.request_count(), 2, "redirect must not be followed");

    // 3. Timeout -> fails closed with provider_timeout and zero retries.
    replay.set_behavior(ReplayBehavior::Delay {
        delay: Duration::from_secs(2),
        status: StatusCode::OK,
        body: wrap_valid_responses_envelope(
            PINNED_OPENAI_MODEL_SNAPSHOT,
            &valid_structured_payload_json(),
        ),
    });
    let adm3 = client
        .submit_task(
            "c52.timeout:001",
            &Submit {
                project_id: "release-docs".into(),
                goal: "Timeout check".into(),
                source_ids: vec!["src_v1".into(), "src_v2".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let snap3 = client.wait_for_run(adm3.run_id).await.unwrap();
    assert_eq!(snap3.state, RunState::Failed);
    assert_eq!(
        snap3.outcome.as_ref().unwrap().reason.as_deref(),
        Some("provider_timeout")
    );
    assert!(snap3.outcome.as_ref().unwrap().report.is_none());
    assert_eq!(snap3.outcome.as_ref().unwrap().evidence.len(), 2);
    assert_eq!(replay.request_count(), 3, "zero retries on timeout");

    // 4. Oversized response (> 4096 bytes) -> fails closed with provider_invalid_output.
    replay.set_behavior(ReplayBehavior::Static {
        status: StatusCode::OK,
        location: None,
        body: "x".repeat(8192),
    });
    let adm4 = client
        .submit_task(
            "c52.oversize:001",
            &Submit {
                project_id: "release-docs".into(),
                goal: "Oversize check".into(),
                source_ids: vec!["src_v1".into(), "src_v2".into()],
            },
        )
        .await
        .unwrap()
        .data;
    let snap4 = client.wait_for_run(adm4.run_id).await.unwrap();
    assert_eq!(snap4.state, RunState::Failed);
    assert_eq!(
        snap4.outcome.as_ref().unwrap().reason.as_deref(),
        Some("provider_invalid_output")
    );
    assert!(snap4.outcome.as_ref().unwrap().report.is_none());

    // Assert redacted diagnostics across logs, API snapshots, and SQLite events.
    let logs = log_writer.contents();
    let snap_dump = serde_json::to_string(&[&snap1, &snap2, &snap3, &snap4]).unwrap();
    let db_events: Vec<String> = svc
        .store
        .with_connection(|c| {
            let mut stmt = c.prepare("SELECT payload_json FROM run_events")?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .unwrap();
    let db_dump = db_events.join("\n");

    for surface in [&logs, &snap_dump, &db_dump] {
        assert!(
            !surface.contains(SYNTH_API_KEY),
            "bearer token leaked into diagnostics"
        );
        assert!(
            !surface.contains(PROVIDER_ERR_BODY_SENTINEL),
            "provider error body leaked into diagnostics"
        );
        assert!(
            !surface.contains(UNGRANTED_SENTINEL),
            "ungranted sentinel leaked into diagnostics"
        );
        assert!(
            !surface.contains("- Target: Windows x64"),
            "raw source content leaked into diagnostics"
        );
    }

    svc.shutdown().await.unwrap();
    let mut jsonl = String::new();
    if let Ok(entries) = std::fs::read_dir(root.join("logs")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
                jsonl.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
    }
    assert!(
        jsonl.contains("provider_failure"),
        "production JSONL missing provider_failure"
    );
    assert!(
        jsonl.contains("provider_unavailable") || jsonl.contains("provider_timeout"),
        "production JSONL missing typed provider code"
    );
    assert!(!jsonl.contains(SYNTH_API_KEY));
    assert!(!jsonl.contains(PROVIDER_ERR_BODY_SENTINEL));
}

#[tokio::test]
async fn c5_2_fail_closed_on_invalid_outputs_and_incorrect_claims() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    setup_synthetic_scope(&scope);

    let replay = LocalReplayServer::start(ReplayBehavior::Static {
        status: StatusCode::OK,
        location: None,
        body: "not valid json".into(),
    })
    .await;

    let adapter = OpenAiResponsesAdapter::new_local_replay(
        replay.addr,
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        DEFAULT_PROVIDER_TIMEOUT,
        DEFAULT_MAX_RESPONSE_BYTES,
    )
    .unwrap();

    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                provider: Some(adapter),
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap();
    register_synthetic_project(&svc, &scope);

    let client = ApiClient::connect(&root).await.unwrap();

    let cases: Vec<(&str, String, &str)> = vec![
        (
            "malformed_json",
            "not valid json".into(),
            "provider_invalid_output",
        ),
        (
            "duplicate_property",
            wrap_valid_responses_envelope(
                PINNED_OPENAI_MODEL_SNAPSHOT,
                r##"{"summary":{"shared_lines":3,"shared_lines":3,"removed_lines":1,"added_lines":2},"removed":[{"line_number":4,"text":"- Status: Draft"}],"added":[{"line_number":4,"text":"- Status: Qualified"},{"line_number":5,"text":"- Gate: Offline"}],"citations":[{"source_id":"src_v1","line_number":1,"excerpt":"# Release Notes"},{"source_id":"src_v2","line_number":1,"excerpt":"# Release Notes"}]}"##,
            ),
            "provider_invalid_output",
        ),
        (
            "unknown_property",
            wrap_valid_responses_envelope(
                PINNED_OPENAI_MODEL_SNAPSHOT,
                &json!({
                    "summary": { "shared_lines": 3, "removed_lines": 1, "added_lines": 2 },
                    "removed": [{ "line_number": 4, "text": "- Status: Draft" }],
                    "added": [
                        { "line_number": 4, "text": "- Status: Qualified" },
                        { "line_number": 5, "text": "- Gate: Offline" }
                    ],
                    "citations": [
                        { "source_id": "src_v1", "line_number": 1, "excerpt": "# Release Notes" },
                        { "source_id": "src_v2", "line_number": 1, "excerpt": "# Release Notes" }
                    ],
                    "unexpected_extra": true
                })
                .to_string(),
            ),
            "provider_invalid_output",
        ),
        (
            "wrong_snapshot",
            wrap_valid_responses_envelope("gpt-5.4-mini", &valid_structured_payload_json()),
            "provider_invalid_output",
        ),
        (
            "truncated_incomplete",
            json!({
                "id": "resp_trunc",
                "object": "response",
                "status": "incomplete",
                "model": PINNED_OPENAI_MODEL_SNAPSHOT,
                "error": null,
                "incomplete_details": { "reason": "max_output_tokens" },
                "output": []
            })
            .to_string(),
            "provider_invalid_output",
        ),
        (
            "refusal",
            json!({
                "id": "resp_refusal",
                "object": "response",
                "status": "completed",
                "model": PINNED_OPENAI_MODEL_SNAPSHOT,
                "error": null,
                "incomplete_details": null,
                "output": [{
                    "id": "msg_refusal",
                    "type": "message",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{ "type": "refusal", "refusal": "Cannot comply." }]
                }]
            })
            .to_string(),
            "provider_invalid_output",
        ),
        (
            "tool_call",
            json!({
                "id": "resp_tool",
                "object": "response",
                "status": "completed",
                "model": PINNED_OPENAI_MODEL_SNAPSHOT,
                "error": null,
                "incomplete_details": null,
                "output": [{
                    "id": "fc_1",
                    "type": "function_call",
                    "name": "read_file",
                    "arguments": "{}"
                }]
            })
            .to_string(),
            "provider_invalid_output",
        ),
        (
            "unexpected_item",
            json!({
                "id": "resp_unexpected",
                "object": "response",
                "status": "completed",
                "model": PINNED_OPENAI_MODEL_SNAPSHOT,
                "error": null,
                "incomplete_details": null,
                "output": [
                    { "id": "rs_1", "type": "reasoning", "summary": [] },
                    {
                        "id": "msg_1",
                        "type": "message",
                        "status": "completed",
                        "role": "assistant",
                        "content": [{
                            "type": "output_text",
                            "text": valid_structured_payload_json(),
                            "annotations": []
                        }]
                    }
                ]
            })
            .to_string(),
            "provider_invalid_output",
        ),
        (
            "schema_valid_incorrect_claims",
            wrap_valid_responses_envelope(
                PINNED_OPENAI_MODEL_SNAPSHOT,
                &json!({
                    "summary": { "shared_lines": 4, "removed_lines": 0, "added_lines": 1 },
                    "removed": [],
                    "added": [{ "line_number": 5, "text": "- Gate: Offline" }],
                    "citations": [
                        { "source_id": "src_v1", "line_number": 1, "excerpt": "# Release Notes" },
                        { "source_id": "src_v2", "line_number": 1, "excerpt": "# Release Notes" }
                    ]
                })
                .to_string(),
            ),
            "check_failed",
        ),
    ];

    for (idx, (name, body, expected_reason)) in cases.into_iter().enumerate() {
        replay.set_behavior(ReplayBehavior::Static {
            status: StatusCode::OK,
            location: None,
            body,
        });
        let adm = client
            .submit_task(
                &format!("c52.bad.{idx}:{name}"),
                &Submit {
                    project_id: "release-docs".into(),
                    goal: format!("Reject case {name}"),
                    source_ids: vec!["src_v1".into(), "src_v2".into()],
                },
            )
            .await
            .unwrap()
            .data;
        let snap = client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Failed, "case {name} must fail");
        let outcome = snap.outcome.as_ref().unwrap();
        assert_eq!(
            outcome.reason.as_deref(),
            Some(expected_reason),
            "case {name} reason mismatch"
        );
        assert!(
            outcome.report.is_none(),
            "case {name} must not publish a report"
        );
        assert_eq!(
            outcome.evidence.len(),
            2,
            "case {name} must retain pinned source evidence"
        );
        if expected_reason == "check_failed" {
            let claims_check = outcome
                .checks
                .iter()
                .find(|c| c.code == "comparison_claims_valid")
                .expect("comparison_claims_valid check recorded");
            assert_eq!(claims_check.status, "failed");
        }
    }

    let art_count: i64 = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
        })
        .unwrap();
    assert_eq!(art_count, 0, "no invalid case may publish any artifact");

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn c5_2_stop_during_provider_call_discards_late_output_and_retains_evidence() {
    let exe = build_apollo_cli();
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    setup_synthetic_scope(&scope);

    let arrived = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let replay = LocalReplayServer::start(ReplayBehavior::HoldUntilNotified {
        arrived: Arc::clone(&arrived),
        release: Arc::clone(&release),
        status: StatusCode::OK,
        body: wrap_valid_responses_envelope(
            PINNED_OPENAI_MODEL_SNAPSHOT,
            &valid_structured_payload_json(),
        ),
    })
    .await;

    let adapter = OpenAiResponsesAdapter::new_local_replay(
        replay.addr,
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        DEFAULT_PROVIDER_TIMEOUT,
        DEFAULT_MAX_RESPONSE_BYTES,
    )
    .unwrap();

    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                provider: Some(adapter),
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap();
    register_synthetic_project(&svc, &scope);

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c52.stop:001",
            &Submit {
                project_id: "release-docs".into(),
                goal: "Stop while provider call is in flight".into(),
                source_ids: vec!["src_v1".into(), "src_v2".into()],
            },
        )
        .await
        .unwrap()
        .data;

    // Wait until the provider HTTP request is actually in flight at the replay server.
    tokio::time::timeout(Duration::from_secs(5), arrived.notified())
        .await
        .expect("provider request must reach replay server");

    // Issue Stop through the CLI while the provider is blocked.
    let stop = run_apollo_cli(&exe, &root, &["stop", &adm.run_id.to_string()]).await;
    assert!(stop.status.success(), "{:?}", stop);

    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    let outcome = snap.outcome.as_ref().unwrap();
    assert_eq!(outcome.reason.as_deref(), Some("stop_requested"));
    assert!(outcome.report.is_none());
    assert_eq!(outcome.evidence.len(), 2);

    // Release late valid provider response and confirm it cannot publish or create a duplicate attempt.
    release.notify_waiters();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let final_snap = client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(final_snap.state, RunState::Cancelled);
    assert!(final_snap.outcome.as_ref().unwrap().report.is_none());

    let (art_count, run_count): (i64, i64) = svc
        .store
        .with_connection(|c| {
            let arts: i64 = c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?;
            let runs: i64 = c.query_row(
                "SELECT COUNT(*) FROM runs WHERE task_id = ?1",
                [adm.task_id.to_string()],
                |r| r.get(0),
            )?;
            Ok((arts, runs))
        })
        .unwrap();
    assert_eq!(
        art_count, 0,
        "no report or receipt may be created after Stop"
    );
    assert_eq!(run_count, 1, "no duplicate attempt may be created");

    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn c5_2_timeout_closes_socket_with_incomplete_response_body() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let adapter = OpenAiResponsesAdapter::new_local_replay(
        listener.local_addr().unwrap(),
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        Duration::from_secs(1),
        DEFAULT_MAX_RESPONSE_BYTES,
    )
    .unwrap();
    let peer = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut content_length = None;
        loop {
            let mut header = String::new();
            assert_ne!(socket.read_line(&mut header).await.unwrap(), 0);
            if header == "\r\n" {
                break;
            }
            if let Some(value) = header.strip_prefix("content-length:") {
                content_length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        socket
            .read_exact(&mut vec![0; content_length.unwrap()])
            .await
            .unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{")
            .await
            .unwrap();
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    });

    let bytes = b"# Synthetic input\n".to_vec();
    let left = PinnedSource {
        ref_id: Uuid::new_v4(),
        source_id: "src_v1".into(),
        source_order: 0,
        sha256: sha256_hex(&bytes),
        media_type: MEDIA_TYPE_MARKDOWN.into(),
        bytes,
        file_identity: None,
    };
    let right = PinnedSource {
        ref_id: Uuid::new_v4(),
        source_id: "src_v2".into(),
        source_order: 1,
        ..left.clone()
    };
    let result = adapter
        .compare_pinned_sources(
            Uuid::new_v4(),
            "Compare",
            &left,
            &right,
            std::future::pending(),
        )
        .await;
    assert_eq!(result, Err(ProviderError::Timeout));
    tokio::time::timeout(Duration::from_secs(2), peer)
        .await
        .expect("timed-out provider socket must close promptly")
        .unwrap();
}

#[tokio::test]
async fn c5_2_grant_revocation_before_receipt_cutoff_blocks_publication() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    setup_synthetic_scope(&scope);

    let arrived = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let replay = LocalReplayServer::start(ReplayBehavior::HoldUntilNotified {
        arrived: Arc::clone(&arrived),
        release: Arc::clone(&release),
        status: StatusCode::OK,
        body: wrap_valid_responses_envelope(
            PINNED_OPENAI_MODEL_SNAPSHOT,
            &valid_structured_payload_json(),
        ),
    })
    .await;

    let adapter = OpenAiResponsesAdapter::new_local_replay(
        replay.addr,
        SYNTH_API_KEY,
        PINNED_OPENAI_RESPONSES_ENDPOINT,
        PINNED_OPENAI_MODEL_SNAPSHOT,
        DEFAULT_PROVIDER_TIMEOUT,
        DEFAULT_MAX_RESPONSE_BYTES,
    )
    .unwrap();

    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                provider: Some(adapter),
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .unwrap();
    register_synthetic_project(&svc, &scope);

    let client = ApiClient::connect(&root).await.unwrap();
    let adm = client
        .submit_task(
            "c52.revoke:001",
            &Submit {
                project_id: "release-docs".into(),
                goal: "Revoke grant while provider call is in flight".into(),
                source_ids: vec!["src_v1".into(), "src_v2".into()],
            },
        )
        .await
        .unwrap()
        .data;

    tokio::time::timeout(Duration::from_secs(5), arrived.notified())
        .await
        .expect("provider request must reach replay server");

    // Revoke source grant while provider is executing, then allow valid response to complete.
    svc.store
        .revoke_fixture_source("release-docs", "src_v2")
        .unwrap();
    release.notify_waiters();

    let snap = client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Failed);
    let outcome = snap.outcome.as_ref().unwrap();
    assert_eq!(outcome.reason.as_deref(), Some("grant_revoked"));
    assert!(outcome.report.is_none());
    assert_eq!(outcome.evidence.len(), 2);

    let art_count: i64 = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
        })
        .unwrap();
    assert_eq!(art_count, 0, "revoked run must not expose any report");

    svc.shutdown().await.unwrap();
}
