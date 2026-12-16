#![cfg(windows)]
//! C5.3a — the `cloud:openai` adapter over the production HTTPS transport, qualified against an
//! offline TLS replay of `api.openai.com` signed by a test CA. Keys and inputs are synthetic.
//!
//! Matrix coverage for this transport: EX-09 (zero outbound on cold/unapproved/missing
//! credential), EX-10 (fail-closed typed outcomes, Stop, bounded timeout). EX-04/EX-06/EX-07
//! usage and binding invariants stay owned by the C6.2 fake-cloud suite; this suite adds the
//! HTTPS settlement, rotation-before-send, and restart-without-resend checks those rows require
//! of a real cloud adapter.

mod openai_replay;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::ApiClient;
use apollo_core::execution::{
    AdapterKind, CapabilityState, CostRates, ExecutionReceipt, ExecutionSelection, ProfileBounds,
    SignInState,
};
use apollo_core::runs::RunError;
use apollo_core::wire::{RunState, Snapshot, Submit};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::credentials::{install_connection_credential, remove_connection_credential};
use apollo_service::execution::openai::{OpenAiHttpsAdapter, OpenAiHttpsConfig};
use apollo_service::execution::{AdapterRegistry, ExecutionRuntime};
use apollo_service::executor::ExecutorConfig;
use apollo_service::store::exec::ProfileInput;
use apollo_service::store::StateStore;
use openai_replay::*;
use tempfile::TempDir;
use uuid::Uuid;

const PROFILE: &str = "openai";
const CONNECTION: &str = "openai-main";
const SCOPE: &str = "openai-scope";
const DESTINATION: &str = "openai.api.responses";

#[derive(Clone, Copy, Default)]
struct Caps {
    tokens: Option<i64>,
    cost: Option<i64>,
}

struct Rig {
    _dir: TempDir,
    root: PathBuf,
    svc: Option<RunningService>,
    client: ApiClient,
}

fn runtime(config: OpenAiHttpsConfig) -> ExecutionRuntime {
    let mut adapters = AdapterRegistry::default();
    adapters.register(Arc::new(OpenAiHttpsAdapter::new(config)));
    ExecutionRuntime {
        adapters,
        barriers: None,
    }
}

fn replay_config(replay: &Replay, rates: Option<CostRates>) -> OpenAiHttpsConfig {
    OpenAiHttpsConfig::qualification_replay(replay.addr, replay.ca_pem.as_bytes(), rates)
}

async fn start(root: &std::path::Path, config: OpenAiHttpsConfig) -> RunningService {
    start_service_with_metrics(
        root,
        ListenerMetrics {
            executor_config: ExecutorConfig {
                execution: runtime(config),
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start service")
}

impl Rig {
    async fn start(config: OpenAiHttpsConfig, caps: Caps, timeout_ms: i64) -> Self {
        Self::start_with_model(config, caps, timeout_ms, MODEL).await
    }

    async fn start_with_model(
        config: OpenAiHttpsConfig,
        caps: Caps,
        timeout_ms: i64,
        model: &str,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        std::fs::create_dir_all(&scope).unwrap();
        std::fs::write(scope.join("v1.md"), V1).unwrap();
        std::fs::write(scope.join("v2.md"), V2).unwrap();
        std::fs::write(
            scope.join("ungranted.md"),
            format!("# Private\n\n{UNGRANTED_SENTINEL}\n"),
        )
        .unwrap();
        let svc = start(&root, config).await;
        let store = svc.store.clone();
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
            .exec_put_budget_scope(SCOPE, 4, caps.tokens, caps.cost, None)
            .unwrap();
        store
            .exec_put_connection(CONNECTION, DESTINATION, SCOPE, false)
            .unwrap();
        let connection =
            install_connection_credential(&store, &root, CONNECTION, SYNTHETIC_KEY).unwrap();
        assert!(connection.credential_configured);
        let mut input = ProfileInput::new(PROFILE, AdapterKind::CloudOpenai);
        input.connection_id = Some(CONNECTION.to_string());
        input.requested_model = Some(model.to_string());
        input.bounds.timeout_ms = timeout_ms;
        store.exec_put_profile(&input).unwrap();
        store
            .exec_set_destination_approval(PROJECT, DESTINATION, true, Some("synthetic only"))
            .unwrap();
        let client = ApiClient::connect(&root).await.unwrap();
        Self {
            _dir: dir,
            root,
            svc: Some(svc),
            client,
        }
    }

    fn store(&self) -> StateStore {
        self.svc.as_ref().unwrap().store.clone()
    }

    async fn restart(&mut self, config: OpenAiHttpsConfig) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.unwrap();
        }
        self.svc = Some(start(&self.root, config).await);
        self.client = ApiClient::connect(&self.root).await.unwrap();
    }

    async fn shutdown(mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.unwrap();
        }
    }

    async fn probe(&self) -> apollo_core::execution::ProfileStatus {
        self.client.probe_profile(PROFILE).await.unwrap().data
    }

    async fn submit(&self, key: &str) -> Result<Uuid, apollo_client::ClientError> {
        self.client
            .submit_task_selected(
                key,
                &Submit {
                    project_id: PROJECT.to_string(),
                    goal: "Compare release notes".to_string(),
                    source_ids: vec![SRC_V1.to_string(), SRC_V2.to_string()],
                },
                &ExecutionSelection {
                    profile_id: PROFILE.to_string(),
                    profile_revision: None,
                },
            )
            .await
            .map(|e| e.data.run_id)
    }

    async fn run(&self, key: &str) -> (Snapshot, ExecutionReceipt) {
        let run_id = self.submit(key).await.expect("admit");
        self.client.wait_for_run(run_id).await.unwrap();
        self.receipt(run_id).await
    }

    async fn receipt(&self, run_id: Uuid) -> (Snapshot, ExecutionReceipt) {
        let (snapshot, receipt) = self.client.get_run_execution(run_id).await.unwrap();
        (snapshot, receipt.expect("selected run has a receipt"))
    }

    fn per_run_dirs(&self) -> usize {
        std::fs::read_dir(self.root.join("tmp"))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("exec-"))
                    .count()
            })
            .unwrap_or(0)
    }

    fn credential_files(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.root.join("credentials"))
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }
}

fn reason(snapshot: &Snapshot) -> Option<String> {
    snapshot.outcome.as_ref().and_then(|o| o.reason.clone())
}

fn has_report(snapshot: &Snapshot) -> bool {
    snapshot
        .outcome
        .as_ref()
        .is_some_and(|o| o.report.is_some())
}

fn patch_stored_max_output_tokens(
    root: &std::path::Path,
    profile_id: &str,
    max_output_tokens: i64,
) {
    let conn = rusqlite::Connection::open(root.join("state.sqlite")).unwrap();
    let bounds = serde_json::json!({
        "timeout_ms": 30_000,
        "max_output_tokens": max_output_tokens
    });
    conn.execute(
        "UPDATE exec_profiles SET bounds_json = ?1
         WHERE profile_id = ?2 AND profile_revision = (
             SELECT MAX(profile_revision) FROM exec_profiles WHERE profile_id = ?2
         )",
        rusqlite::params![bounds.to_string(), profile_id],
    )
    .unwrap();
}

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn c53a_openai_max_output_token_bounds() {
    let replay = Replay::start(Scenario::Ok).await;
    let rig = Rig::start(replay_config(&replay, None), Caps::default(), 30_000).await;

    let mut bad = ProfileInput::new("openai-submin", AdapterKind::CloudOpenai);
    bad.connection_id = Some(CONNECTION.to_string());
    bad.requested_model = Some(MODEL.to_string());
    bad.bounds.timeout_ms = 30_000;
    bad.bounds.max_output_tokens = Some(15);
    let err = rig.store().exec_put_profile(&bad).unwrap_err();
    assert!(matches!(err, RunError::InvalidRequest(_)), "{err:?}");

    rig.probe().await;
    patch_stored_max_output_tokens(&rig.root, PROFILE, 15);
    let status = rig.probe().await;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    let err = rig.submit("c53a.submin.stored").await.unwrap_err();
    assert_eq!(err.code(), "capability_unavailable");
    assert_eq!(
        replay.accepts(),
        0,
        "sub-minimum bound opened no connection"
    );

    let mut at_min = ProfileInput::new(PROFILE, AdapterKind::CloudOpenai);
    at_min.connection_id = Some(CONNECTION.to_string());
    at_min.requested_model = Some(MODEL.to_string());
    at_min.bounds = ProfileBounds {
        timeout_ms: 30_000,
        max_output_tokens: Some(16),
        ..ProfileBounds::default()
    };
    rig.store().exec_put_profile(&at_min).unwrap();
    rig.probe().await;

    let (snapshot, receipt) = rig.run("c53a.submin.sixteen").await;
    assert_eq!(
        snapshot.state,
        RunState::Succeeded,
        "{:?}",
        reason(&snapshot)
    );
    assert_eq!(receipt.usage.reserved.output_tokens, Some(16));
    let body: serde_json::Value =
        serde_json::from_slice(&replay.requests().last().unwrap().body).unwrap();
    assert_eq!(body["max_output_tokens"], 16);
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_success_reopens_exact_report_and_receipt_after_restart() {
    let replay = Replay::start(Scenario::Ok).await;
    let mut rig = Rig::start(replay_config(&replay, None), Caps::default(), 30_000).await;

    let status = rig.probe().await;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert_eq!(status.sign_in_state, SignInState::SignedIn);
    assert!(status.credential_configured);
    assert_eq!(replay.accepts(), 0, "probe opens no connection");

    let (snapshot, receipt) = rig.run("c53a.ok").await;
    assert_eq!(
        snapshot.state,
        RunState::Succeeded,
        "{:?}",
        reason(&snapshot)
    );
    let report = snapshot.outcome.as_ref().unwrap().report.clone().unwrap();
    assert_eq!(receipt.provider_request_id.as_deref(), Some(RESPONSE_ID));
    assert_eq!(
        receipt.resolved.endpoint.as_deref(),
        Some("https://api.openai.com/v1/responses")
    );
    assert_eq!(receipt.resolved.model.as_deref(), Some(MODEL));
    assert_eq!(receipt.resolved.model_version.as_deref(), Some(MODEL));
    assert_eq!(
        receipt.resolved.adapter_version.as_deref(),
        Some("api:openai-responses/1")
    );
    assert!(receipt.resolved.unknown_fields.is_empty());
    assert_eq!(receipt.requested.connection_id.as_deref(), Some(CONNECTION));
    assert_eq!(receipt.usage.status.as_str(), "reconciled");
    assert_eq!(receipt.usage.measurement_status.as_str(), "reported");
    let actual = receipt.usage.actual.clone().unwrap();
    assert_eq!(
        (
            actual.input_tokens,
            actual.output_tokens,
            actual.total_tokens
        ),
        (Some(USAGE.0), Some(USAGE.1), Some(USAGE.2))
    );
    assert_eq!(actual.cost_micros_usd, None, "no rates: cost unknown");
    let ledger = rig
        .store()
        .exec_ledger(SCOPE, &receipt.usage.period_key)
        .unwrap();
    assert_eq!((ledger.tokens, ledger.requests), (USAGE.2, 1));

    // Exactly one request with the pinned host, the credential and only the pinned inputs.
    let requests = replay.requests();
    assert_eq!((replay.accepts(), requests.len()), (1, 1));
    let request = &requests[0];
    assert_eq!(request.request_line, "POST /v1/responses HTTP/1.1");
    assert_eq!(request.header("host"), Some("api.openai.com"));
    assert_eq!(
        request.header("authorization").map(str::to_string),
        Some(format!("Bearer {SYNTHETIC_KEY}"))
    );
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["model"], MODEL);
    assert_eq!(body["store"], false);
    assert_eq!(body["tools"], serde_json::json!([]));
    assert_eq!(body["tool_choice"], "none");
    assert_eq!(body["max_output_tokens"], 4096);
    let text = String::from_utf8_lossy(&request.body);
    assert!(text.contains("Status: Draft") && text.contains("Gate: Offline"));
    assert!(!text.contains(UNGRANTED_SENTINEL));
    assert!(!text.contains(&rig.root.display().to_string()));
    assert_eq!(rig.per_run_dirs(), 0);

    let artifact = rig
        .client
        .get_artifact(snapshot.run_id, report.ref_id)
        .await
        .unwrap();
    let artifact = serde_json::to_value(&artifact).unwrap();
    let api_text = serde_json::to_string(&rig.client.get_run(snapshot.run_id).await.unwrap())
        .unwrap()
        + &serde_json::to_string(&status).unwrap();
    for needle in [SYNTHETIC_KEY, RAW_PAYLOAD_MARKER, "credential_binding_id"] {
        assert!(!api_text.contains(needle), "{needle} on the API");
    }

    // Restart: the exact receipt and report reopen without a new request.
    rig.restart(replay_config(&replay, None)).await;
    let (reopened, reopened_receipt) = rig.receipt(snapshot.run_id).await;
    assert_eq!(reopened.state, RunState::Succeeded);
    assert_eq!(reopened_receipt, receipt);
    let again = rig
        .client
        .get_artifact(snapshot.run_id, report.ref_id)
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(&again).unwrap(), artifact);
    assert_eq!(replay.request_count(), 1, "restart never resends");
    assert_no_leak_in_tree(&rig.root);
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_usage_settles_actual_cost_and_unknown_cost() {
    let rates = CostRates {
        input_micros_per_mtok: 1_000_000,
        output_micros_per_mtok: 2_000_000,
    };
    let replay = Replay::start(Scenario::Ok).await;
    let rig = Rig::start(
        replay_config(&replay, Some(rates)),
        Caps {
            tokens: None,
            cost: Some(10_000_000),
        },
        30_000,
    )
    .await;
    rig.probe().await;

    // Reported tokens settle at the declared rates exactly once.
    let (snapshot, receipt) = rig.run("c53a.cost").await;
    assert_eq!(
        snapshot.state,
        RunState::Succeeded,
        "{:?}",
        reason(&snapshot)
    );
    let expected = (USAGE.0 * 1_000_000 + USAGE.1 * 2_000_000 + 999_999) / 1_000_000;
    assert_eq!(receipt.usage.status.as_str(), "reconciled");
    assert!(receipt.usage.reserved.cost_micros_usd.is_some());
    assert_eq!(
        receipt.usage.actual.as_ref().unwrap().cost_micros_usd,
        Some(expected)
    );
    let ledger = rig
        .store()
        .exec_ledger(SCOPE, &receipt.usage.period_key)
        .unwrap();
    assert_eq!((ledger.cost_micros_usd, ledger.tokens), (expected, USAGE.2));

    // No usage in the response: the conservative reservation is retained.
    replay.set(Scenario::OkWithoutUsage);
    let (snapshot, receipt) = rig.run("c53a.nousage").await;
    assert_eq!(
        snapshot.state,
        RunState::Succeeded,
        "{:?}",
        reason(&snapshot)
    );
    assert_eq!(receipt.usage.status.as_str(), "reconciled_estimated");
    assert_eq!(receipt.usage.measurement_status.as_str(), "missing");
    assert!(receipt.usage.actual.is_none());
    let after = rig
        .store()
        .exec_ledger(SCOPE, &receipt.usage.period_key)
        .unwrap();
    assert_eq!(
        after.cost_micros_usd - ledger.cost_micros_usd,
        receipt.usage.reserved.cost_micros_usd.unwrap()
    );
    assert_eq!(
        after.tokens - ledger.tokens,
        receipt.usage.reserved.total_tokens.unwrap()
    );
    assert_eq!(replay.request_count(), 2);
    rig.shutdown().await;

    // Without declared rates the actual cost stays unknown and the reserved (unknown) cost is
    // charged as zero only because no cost cap applies.
    let replay = Replay::start(Scenario::Ok).await;
    let rig = Rig::start(replay_config(&replay, None), Caps::default(), 30_000).await;
    rig.probe().await;
    let (snapshot, receipt) = rig.run("c53a.unknown_cost").await;
    assert_eq!(snapshot.state, RunState::Succeeded);
    assert_eq!(receipt.usage.reserved.cost_micros_usd, None);
    assert_eq!(receipt.usage.actual.as_ref().unwrap().cost_micros_usd, None);
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_rejections_make_zero_outbound_connections() {
    let replay = Replay::start(Scenario::Ok).await;

    // A cost cap with no declared rates cannot be reserved; a tiny token cap cannot either.
    for (label, caps) in [
        (
            "cost",
            Caps {
                tokens: None,
                cost: Some(1_000_000),
            },
        ),
        (
            "tokens",
            Caps {
                tokens: Some(10),
                cost: None,
            },
        ),
    ] {
        let rig = Rig::start(replay_config(&replay, None), caps, 30_000).await;
        rig.probe().await;
        let err = rig.submit(&format!("c53a.cap.{label}")).await.unwrap_err();
        assert_eq!(err.code(), "usage_cap_reached", "{label}");
        rig.shutdown().await;
    }

    let mut rig = Rig::start(replay_config(&replay, None), Caps::default(), 30_000).await;
    rig.probe().await;

    // Unapproved destination.
    rig.store()
        .exec_set_destination_approval(PROJECT, DESTINATION, false, None)
        .unwrap();
    let err = rig.submit("c53a.dest").await.unwrap_err();
    assert_eq!(err.code(), "destination_not_approved");
    rig.store()
        .exec_set_destination_approval(PROJECT, DESTINATION, true, None)
        .unwrap();

    // Removed credential: the probe reports not signed in and admission refuses.
    let store = rig.store();
    remove_connection_credential(&store, &rig.root, CONNECTION).unwrap();
    assert!(rig.credential_files().is_empty());
    let status = rig.probe().await;
    assert_eq!(status.sign_in_state, SignInState::NotSignedIn);
    assert!(!status.credential_configured);
    let err = rig.submit("c53a.nocred").await.unwrap_err();
    assert_eq!(err.code(), "not_signed_in");

    // Blob deleted after a ready probe: resolved after may_dispatch, refused before any socket.
    let rotated =
        install_connection_credential(&store, &rig.root, CONNECTION, SYNTHETIC_KEY).unwrap();
    assert!(
        rotated.credential_revision >= 3,
        "install rotates the revision"
    );
    assert_eq!(rig.probe().await.sign_in_state, SignInState::SignedIn);
    for file in rig.credential_files() {
        std::fs::remove_file(file).unwrap();
    }
    let (snapshot, receipt) = rig.run("c53a.blob_gone").await;
    assert_eq!(snapshot.state, RunState::Failed);
    assert_eq!(reason(&snapshot).as_deref(), Some("not_signed_in"));
    assert_eq!(receipt.usage.status.as_str(), "released");
    assert!(!has_report(&snapshot));

    // A blob that does not decrypt for this binding (copied from another connection) is unusable.
    install_connection_credential(&store, &rig.root, CONNECTION, SYNTHETIC_KEY).unwrap();
    rig.probe().await;
    let files = rig.credential_files();
    assert_eq!(files.len(), 1);
    let mut bytes = std::fs::read(&files[0]).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    std::fs::write(&files[0], bytes).unwrap();
    let (snapshot, receipt) = rig.run("c53a.blob_corrupt").await;
    assert_eq!(reason(&snapshot).as_deref(), Some("not_signed_in"));
    assert_eq!(receipt.usage.status.as_str(), "released");

    // Readiness drift: different rates after restart fail the dispatch gate.
    install_connection_credential(&store, &rig.root, CONNECTION, SYNTHETIC_KEY).unwrap();
    rig.probe().await;
    let drifted = CostRates {
        input_micros_per_mtok: 1,
        output_micros_per_mtok: 1,
    };
    rig.restart(replay_config(&replay, Some(drifted))).await;
    let (snapshot, receipt) = rig.run("c53a.drift").await;
    assert_eq!(reason(&snapshot).as_deref(), Some("readiness_stale"));
    assert_eq!(receipt.usage.status.as_str(), "released");

    assert_eq!(rig.per_run_dirs(), 0);
    assert_eq!(replay.accepts(), 0, "no rejection opened a connection");
    assert_no_leak_in_tree(&rig.root);
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_tls_identity_mismatch_and_untrusted_ca_send_nothing() {
    for scenario in [Scenario::WrongIdentity, Scenario::UntrustedCa] {
        let replay = Replay::start(scenario.clone()).await;
        let rig = Rig::start(replay_config(&replay, None), Caps::default(), 30_000).await;
        rig.probe().await;
        let (snapshot, receipt) = rig.run("c53a.tls").await;
        assert_eq!(snapshot.state, RunState::Failed, "{scenario:?}");
        assert_eq!(reason(&snapshot).as_deref(), Some("provider_error"));
        assert!(!has_report(&snapshot));
        assert_eq!(receipt.usage.status.as_str(), "released", "{scenario:?}");
        assert_eq!(replay.accepts(), 1, "{scenario:?}: one connection attempt");
        assert_eq!(replay.request_count(), 0, "{scenario:?}: no request sent");
        rig.shutdown().await;
    }
}

#[tokio::test]
async fn c53a_unpinned_model_and_non_loopback_replay_are_unavailable() {
    let replay = Replay::start(Scenario::Ok).await;
    let rig = Rig::start_with_model(
        replay_config(&replay, None),
        Caps::default(),
        30_000,
        "gpt-5.4-mini",
    )
    .await;
    assert_eq!(
        rig.probe().await.capability_state,
        CapabilityState::UnsupportedVersion
    );
    let err = rig.submit("c53a.unpinned").await.unwrap_err();
    assert_eq!(err.code(), "capability_unavailable");
    rig.shutdown().await;

    let remote = OpenAiHttpsConfig::qualification_replay(
        "192.0.2.10:443".parse().unwrap(),
        replay.ca_pem.as_bytes(),
        None,
    );
    let rig = Rig::start(remote, Caps::default(), 30_000).await;
    assert_eq!(
        rig.probe().await.capability_state,
        CapabilityState::NotInstalled
    );
    let err = rig.submit("c53a.remote").await.unwrap_err();
    assert_eq!(err.code(), "capability_unavailable");
    assert_eq!(replay.accepts(), 0);
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_provider_failures_are_typed_single_attempt_and_redacted() {
    let replay = Replay::start(Scenario::Ok).await;
    let rig = Rig::start(replay_config(&replay, None), Caps::default(), 30_000).await;
    rig.probe().await;
    let cases = [
        (
            Scenario::Status(400),
            "provider_error",
            "reconciled_unknown",
        ),
        (
            Scenario::Status(401),
            "provider_error",
            "reconciled_unknown",
        ),
        (
            Scenario::Status(429),
            "provider_error",
            "reconciled_unknown",
        ),
        (
            Scenario::Status(500),
            "provider_error",
            "reconciled_unknown",
        ),
        (Scenario::Redirect, "provider_error", "reconciled_unknown"),
        (
            Scenario::Malformed,
            "output_invalid",
            "reconciled_estimated",
        ),
        (Scenario::Oversize, "output_invalid", "reconciled_unknown"),
        (Scenario::ToolCall, "tool_call_rejected", "reconciled"),
        (Scenario::Refusal, "output_invalid", "reconciled"),
        (Scenario::WrongModel, "output_invalid", "reconciled"),
    ];
    let mut api_text = String::new();
    for (i, (scenario, expected, usage)) in cases.iter().enumerate() {
        replay.set(scenario.clone());
        let (snapshot, receipt) = rig.run(&format!("c53a.fail.{i}")).await;
        assert_eq!(snapshot.state, RunState::Failed, "{scenario:?}");
        assert_eq!(
            reason(&snapshot).as_deref(),
            Some(*expected),
            "{scenario:?}"
        );
        assert!(!has_report(&snapshot), "{scenario:?}");
        assert_eq!(receipt.usage.status.as_str(), *usage, "{scenario:?}");
        assert_eq!(
            replay.accepts(),
            i + 1,
            "{scenario:?}: no retry or redirect"
        );
        assert_eq!(replay.request_count(), i + 1, "{scenario:?}: one request");
        if *scenario == Scenario::WrongModel {
            assert_eq!(receipt.resolved.model.as_deref(), Some("gpt-5.4-mini"));
            assert_eq!(receipt.resolved.model_version, None);
        }
        api_text += &serde_json::to_string(&snapshot).unwrap();
        api_text += &serde_json::to_string(&receipt).unwrap();
    }
    for needle in [SYNTHETIC_KEY, RAW_PAYLOAD_MARKER] {
        assert!(!api_text.contains(needle), "{needle} on the API");
    }
    assert_eq!(rig.per_run_dirs(), 0);
    assert_no_leak_in_tree(&rig.root);
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_handshake_response_and_body_are_bounded() {
    let replay = Replay::start(Scenario::HangHandshake).await;
    let rig = Rig::start(replay_config(&replay, None), Caps::default(), 1_500).await;
    rig.probe().await;
    for (i, (scenario, requests, usage)) in [
        (Scenario::HangHandshake, 0, "released"),
        (Scenario::HangResponse, 1, "reconciled_unknown"),
        (Scenario::Drip, 2, "reconciled_unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        replay.set(scenario.clone());
        let started = Instant::now();
        let (snapshot, receipt) = rig.run(&format!("c53a.bound.{i}")).await;
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "{scenario:?} took {:?}",
            started.elapsed()
        );
        assert_eq!(snapshot.state, RunState::Failed, "{scenario:?}");
        assert_eq!(
            reason(&snapshot).as_deref(),
            Some("execution_timeout"),
            "{scenario:?}"
        );
        assert!(!has_report(&snapshot));
        assert_eq!(receipt.usage.status.as_str(), usage, "{scenario:?}");
        assert_eq!(replay.request_count(), requests, "{scenario:?}");
        assert_eq!(replay.accepts(), i + 1, "{scenario:?}: single attempt");
    }
    wait_until("held response socket closed", || {
        replay.closed_while_held() == 1
    })
    .await;
    rig.shutdown().await;
}

#[tokio::test]
async fn c53a_stop_in_flight_closes_socket_and_publishes_nothing() {
    let replay = Replay::start(Scenario::HangResponse).await;
    let mut rig = Rig::start(replay_config(&replay, None), Caps::default(), 60_000).await;
    rig.probe().await;
    let run_id = rig.submit("c53a.stop").await.unwrap();
    wait_until("request in flight", || replay.request_count() == 1).await;
    let stopped_at = Instant::now();
    rig.client.stop_run(run_id).await.unwrap();
    let snapshot = rig.client.wait_for_run(run_id).await.unwrap();
    assert!(stopped_at.elapsed() < Duration::from_secs(5));
    assert_eq!(snapshot.state, RunState::Cancelled);
    assert_eq!(reason(&snapshot).as_deref(), Some("stop_requested"));
    assert!(!has_report(&snapshot));
    wait_until("socket closed on Stop", || replay.closed_while_held() == 1).await;
    let (_, receipt) = rig.receipt(run_id).await;
    assert_eq!(receipt.usage.status.as_str(), "reconciled_unknown");

    rig.restart(replay_config(&replay, None)).await;
    let (after, _) = rig.receipt(run_id).await;
    assert_eq!(after.state, RunState::Cancelled);
    assert!(!has_report(&after));
    assert_eq!(replay.accepts(), 1, "Stop and restart never resend");
    assert_eq!(rig.per_run_dirs(), 0);
    assert_no_leak_in_tree(&rig.root);
    rig.shutdown().await;
}
