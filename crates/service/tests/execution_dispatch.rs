#![cfg(windows)]
//! C6.2 offline acceptance: negotiation (EX-02), atomic dispatch authority (EX-03),
//! account continuity (EX-08) and readiness / approval rejections (EX-09).

mod exec_support;

use std::sync::{Arc, Mutex};

use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, SignInState,
};
use apollo_core::protocol::Version;
use apollo_core::wire::{RunState, TerminalOutcomeState};
use apollo_service::execution::DispatchPoint;
use apollo_service::runtime::ManualClock;
use apollo_service::store::exec::ProfileInput;
use chrono::{Duration as ChronoDuration, Utc};
use exec_support::{outcome_reason, receipt, Rig, NEW, OLD, PROJECT};
use reqwest::Method;
use serde_json::{json, Value};

const V10: Version = Version { major: 1, minor: 0 };
const V11: Version = Version { major: 1, minor: 1 };
const CODEX: AdapterKind = AdapterKind::CliCodex;

fn selected_body(profile: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "project_id": PROJECT,
        "goal": "Compare policy revisions",
        "source_ids": [OLD, NEW],
        "execution": {"profile_id": profile},
    }))
    .unwrap()
}

fn plain_body() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "project_id": PROJECT,
        "goal": "Compare policy revisions",
        "source_ids": [OLD, NEW],
    }))
    .unwrap()
}

fn error_code(body: &Value) -> String {
    body["error"]["code"].as_str().unwrap_or("").to_string()
}

async fn post_tasks(rig: &Rig, v: Version, key: &str, body: Vec<u8>) -> (u16, Value) {
    rig.client
        .raw_at_version(Method::POST, "/v1/tasks", v, Some(key), Some(body))
        .await
        .expect("raw post")
}

async fn get_json(rig: &Rig, v: Version, path: &str) -> (u16, Value) {
    rig.client
        .raw_at_version(Method::GET, path, v, None, None)
        .await
        .expect("raw get")
}

const V10_SNAPSHOT_KEYS: [&str; 11] = [
    "task_id",
    "run_id",
    "attempt_number",
    "parent_run_id",
    "state",
    "cancel_requested",
    "cursor_seq",
    "min_retained_seq",
    "decision",
    "outcome",
    "profile_id",
];

#[tokio::test]
async fn ex02_negotiation_projection_and_sse_continuity() {
    let rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    assert_eq!(rig.client.negotiated_version(), V11);

    // Capabilities: frozen v1.0 map at 1.0, additive execution features at 1.1.
    let (status, caps10) = get_json(&rig, V10, "/v1/capabilities").await;
    assert_eq!(status, 200);
    assert!(caps10["data"]["features"]
        .get("execution_selection")
        .is_none());
    assert!(caps10["data"]["features"]
        .get("execution_readiness")
        .is_none());
    let (_, caps11) = get_json(&rig, V11, "/v1/capabilities").await;
    assert_eq!(caps11["data"]["features"]["execution_selection"], true);
    assert_eq!(caps11["data"]["features"]["execution_readiness"], true);

    // 1.0 submit rejects `execution`; nothing is admitted.
    let (status, body) = post_tasks(&rig, V10, "ex02.v10.exec", selected_body("p1")).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "invalid_request")
    );
    assert_eq!(rig.row_counts().0, 0);

    // 1.1 explicit `execution: null` is rejected.
    let null_body = serde_json::to_vec(&json!({
        "project_id": PROJECT, "goal": "g", "source_ids": [OLD, NEW], "execution": null,
    }))
    .unwrap();
    let (status, body) = post_tasks(&rig, V11, "ex02.v11.null", null_body).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "invalid_request")
    );
    assert_eq!(rig.row_counts().0, 0);

    // 1.0 omitted execution and 1.1 omitted execution both run the deterministic workflow.
    let (status, a10) = post_tasks(&rig, V10, "ex02.v10.plain", plain_body()).await;
    assert_eq!(status, 200);
    let run10: uuid::Uuid = a10["data"]["run_id"].as_str().unwrap().parse().unwrap();
    let snap10 = rig.client.wait_for_run(run10).await.unwrap();
    assert_eq!(snap10.state, RunState::Succeeded);
    let (status, a11) = post_tasks(&rig, V11, "ex02.v11.plain", plain_body()).await;
    assert_eq!(status, 200);
    let run11: uuid::Uuid = a11["data"]["run_id"].as_str().unwrap().parse().unwrap();
    let snap11 = rig.client.wait_for_run(run11).await.unwrap();
    assert_eq!(snap11.state, RunState::Succeeded);
    assert_eq!(
        rig.adapter(CODEX).executions(),
        0,
        "deterministic runs never reach an adapter"
    );
    let (_, raw11) = get_json(&rig, V11, &format!("/v1/runs/{run11}")).await;
    assert!(
        raw11["data"].as_object().unwrap().contains_key("execution"),
        "v1.1 snapshot always carries `execution`"
    );
    assert!(raw11["data"]["execution"].is_null());
    let (_, raw10) = get_json(&rig, V10, &format!("/v1/runs/{run11}")).await;
    assert!(!raw10["data"].as_object().unwrap().contains_key("execution"));

    // 1.1 selected run: v1.0 show projects without `execution`; v1.1 show carries the receipt.
    let adm = rig
        .submit("ex02.selected", Some(("p1", None)))
        .await
        .unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    assert_eq!(rig.adapter(CODEX).executions(), 1);
    let (_, sel10) = get_json(&rig, V10, &format!("/v1/runs/{}", adm.run_id)).await;
    let keys10: Vec<&String> = sel10["data"].as_object().unwrap().keys().collect();
    assert!(!keys10.iter().any(|k| k.as_str() == "execution"));
    for key in &keys10 {
        assert!(
            V10_SNAPSHOT_KEYS.contains(&key.as_str()) || key.as_str() == "task_id",
            "unexpected v1.0 snapshot key {key}"
        );
    }
    let (_, sel11) = get_json(&rig, V11, &format!("/v1/runs/{}", adm.run_id)).await;
    assert!(sel11["data"]["execution"].is_object());
    let text = sel11.to_string();
    assert!(!text.contains("credential_binding_id") && !text.contains("credential_ref"));

    // 1.0 retry of a profile-selected run is unavailable.
    let (status, body) = rig
        .client
        .raw_at_version(
            Method::POST,
            &format!("/v1/runs/{}/retry", adm.run_id),
            V10,
            Some("ex02.retry.v10"),
            None,
        )
        .await
        .unwrap();
    assert!(
        (status, error_code(&body).as_str()) == (409, "capability_unavailable")
            || (status, error_code(&body).as_str()) == (409, "already_terminal"),
        "unexpected retry outcome {status} {body}"
    );

    // SSE: only the six frozen durable event types, contiguous seq, clean reconnect everywhere.
    let allowed = [
        "admitted",
        "state_changed",
        "cancel_requested",
        "decision_requested",
        "decision_resolved",
        "settled",
    ];
    let mut full = Vec::new();
    let mut watcher = rig.client.watch_run(adm.run_id, Some(0));
    while let Some(item) = watcher.next_item().await.unwrap() {
        if let apollo_client::WatchItem::Event(ev) = item {
            full.push((ev.seq, ev.event_type));
        }
    }
    assert!(
        full.iter().all(|(_, t)| allowed.contains(&t.as_str())),
        "{full:?}"
    );
    for (i, (seq, _)) in full.iter().enumerate() {
        assert_eq!(*seq, i as i64 + 1, "gapless seq");
    }
    assert_eq!(full.last().map(|(_, t)| t.as_str()), Some("settled"));
    for after in 0..full.len() as i64 {
        let mut seen = Vec::new();
        let mut watcher = rig.client.watch_run(adm.run_id, Some(after));
        while let Some(item) = watcher.next_item().await.unwrap() {
            if let apollo_client::WatchItem::Event(ev) = item {
                seen.push((ev.seq, ev.event_type));
            }
        }
        assert_eq!(
            seen,
            full[after as usize..].to_vec(),
            "reconnect after {after}"
        );
    }
    rig.shutdown().await;
}

#[tokio::test]
async fn compat_idempotency_replay_and_changed_selection() {
    let rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    let first = rig.submit("compat.k1", Some(("p1", None))).await.unwrap();
    rig.client.wait_for_run(first.run_id).await.unwrap();
    let replay = rig.submit("compat.k1", Some(("p1", None))).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run_id, first.run_id);
    assert_eq!(rig.adapter(CODEX).executions(), 1);
    // Same key with a pinned revision, or without selection, is a semantic change.
    let err = rig
        .submit("compat.k1", Some(("p1", Some(1))))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "idempotency_conflict");
    let err = rig.submit("compat.k1", None).await.unwrap_err();
    assert_eq!(err.code(), "idempotency_conflict");
    assert_eq!(rig.adapter(CODEX).executions(), 1);
    rig.shutdown().await;
}

#[derive(Clone, Copy, Debug)]
enum Inject {
    Stop,
    Grant,
    Destination,
}

#[derive(Clone, Copy, Debug)]
enum Boundary {
    PreCommit,
    PostCommit,
    PostMaterialization,
    InsideTx,
}

fn expected(inject: Inject) -> (RunState, &'static str) {
    match inject {
        Inject::Stop => (RunState::Cancelled, "stop_requested"),
        Inject::Grant => (RunState::Failed, "grant_revoked"),
        Inject::Destination => (RunState::Failed, "destination_not_approved"),
    }
}

async fn ex03_case(boundary: Boundary, inject: Inject) {
    let label = format!("{boundary:?}/{inject:?}");
    let mut rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    let store = rig.store();
    let caller = rig.caller();
    let root = rig.root.clone();
    let dir_seen = Arc::new(Mutex::new(None::<bool>));
    let injector = {
        let store = store.clone();
        move |run_id: uuid::Uuid| match inject {
            Inject::Stop => {
                let _ = store.stop_run(caller, run_id);
            }
            Inject::Grant => store.revoke_fixture_source(PROJECT, OLD).unwrap(),
            Inject::Destination => {
                store
                    .exec_set_destination_approval(
                        PROJECT,
                        CODEX.canonical_destination(),
                        false,
                        None,
                    )
                    .unwrap();
            }
        }
    };
    let record_dir = {
        let dir_seen = dir_seen.clone();
        let root = root.clone();
        move |run_id: uuid::Uuid| {
            *dir_seen.lock().unwrap() =
                Some(root.join("tmp").join(format!("exec-{run_id}")).exists());
        }
    };
    match boundary {
        Boundary::PreCommit => rig
            .barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |id| {
                record_dir(id);
                injector(id);
            }),
        Boundary::PostCommit => rig
            .barrier
            .on(DispatchPoint::AfterDispatchCommit, move |id| {
                record_dir(id);
                injector(id);
            }),
        Boundary::PostMaterialization => {
            rig.barrier
                .on(DispatchPoint::AfterMaterialization, move |id| {
                    record_dir(id);
                    injector(id);
                })
        }
        Boundary::InsideTx => {
            // The revocation arrives while the dispatch transaction is open; it serializes
            // strictly after the marker commit, so the post-commit re-read must catch it.
            let pending = Arc::new(Mutex::new(Vec::new()));
            let injector = Arc::new(injector);
            {
                let pending = pending.clone();
                let injector = injector.clone();
                rig.barrier.on(DispatchPoint::InsideDispatchTx, move |id| {
                    let injector = injector.clone();
                    pending
                        .lock()
                        .unwrap()
                        .push(std::thread::spawn(move || injector(id)));
                });
            }
            rig.barrier
                .on(DispatchPoint::AfterDispatchCommit, move |id| {
                    record_dir(id);
                    for handle in pending.lock().unwrap().drain(..) {
                        handle.join().unwrap();
                    }
                });
        }
    }

    let adm = rig.submit("ex03.k", Some(("p1", None))).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    let (state, reason) = expected(inject);
    assert_eq!(snap.state, state, "{label}");
    assert_eq!(outcome_reason(&snap).as_deref(), Some(reason), "{label}");
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(outcome.report.is_none(), "{label}: no report");
    assert_ne!(outcome.state, TerminalOutcomeState::Succeeded);

    let adapter = rig.adapter(CODEX);
    assert_eq!(adapter.executions(), 0, "{label}: zero spawns");
    assert!(
        rig.per_run_dirs().is_empty(),
        "{label}: per-run dir cleaned"
    );
    let artifacts = rig.root.join("artifacts");
    assert!(
        !artifacts.exists()
            || std::fs::read_dir(&artifacts).unwrap().next().is_none()
            || std::fs::read_dir(artifacts.join(adm.run_id.to_string()))
                .map(|mut d| d.next().is_none())
                .unwrap_or(true),
        "{label}: nothing published"
    );
    let dir_at_barrier = dir_seen.lock().unwrap().expect("barrier reached");
    assert_eq!(
        dir_at_barrier,
        matches!(boundary, Boundary::PostMaterialization),
        "{label}: per-run files exist only after materialization"
    );

    let (marker, aborted): (Option<String>, Option<String>) = store
        .with_connection(|c| {
            Ok(c.query_row(
                "SELECT may_dispatch_at, dispatch_aborted_at FROM run_executions WHERE run_id = ?1",
                [adm.run_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    match boundary {
        Boundary::PreCommit => {
            assert!(
                marker.is_none() && aborted.is_none(),
                "{label}: no marker before commit"
            );
        }
        _ => {
            assert!(marker.is_some(), "{label}: marker committed");
            assert!(
                aborted.is_some(),
                "{label}: dispatch_aborted refinement committed"
            );
        }
    }

    let exec = receipt(&snap).expect("receipt");
    assert_eq!(exec.usage.status.as_str(), "released", "{label}");
    assert!(exec.usage.actual.is_none());
    assert!(exec.resolved.unknown_fields.contains(&"model".to_string()));
    let ledger = store
        .exec_ledger(&exec.budget_scope, &exec.usage.period_key)
        .unwrap();
    assert_eq!(
        (ledger.requests, ledger.tokens, ledger.active_slots),
        (0, 0, 0),
        "{label}"
    );

    // Restart: no automatic redispatch, durable state unchanged.
    let before = serde_json::to_value(&snap).unwrap();
    rig.restart(&[CODEX]).await;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    assert_eq!(
        rig.adapter(CODEX).executions(),
        0,
        "{label}: no redispatch on restart"
    );
    let after = rig.client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(
        serde_json::to_value(&after).unwrap(),
        before,
        "{label}: stable after restart"
    );
    assert!(rig.per_run_dirs().is_empty());
    rig.shutdown().await;
}

#[tokio::test]
async fn ex03_pre_commit_revocations_have_zero_effects() {
    for inject in [Inject::Stop, Inject::Grant, Inject::Destination] {
        ex03_case(Boundary::PreCommit, inject).await;
    }
}

#[tokio::test]
async fn ex03_post_commit_before_input_write_tears_down() {
    for inject in [Inject::Stop, Inject::Grant, Inject::Destination] {
        ex03_case(Boundary::PostCommit, inject).await;
    }
}

#[tokio::test]
async fn ex03_post_materialization_before_spawn_tears_down() {
    for inject in [Inject::Stop, Inject::Grant, Inject::Destination] {
        ex03_case(Boundary::PostMaterialization, inject).await;
    }
}

#[tokio::test]
async fn ex03_revocation_inside_dispatch_transaction_serializes_after_marker() {
    for inject in [Inject::Stop, Inject::Grant, Inject::Destination] {
        ex03_case(Boundary::InsideTx, inject).await;
    }
}

#[tokio::test]
async fn ex03_live_stop_tears_down_running_adapter_without_publication() {
    let rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    rig.adapter(CODEX)
        .configure(|b| b.output = apollo_service::execution::FakeOutput::Hold);
    let adm = rig.submit("ex03.live", Some(("p1", None))).await.unwrap();
    let adapter = rig.adapter(CODEX);
    exec_support::wait_until("adapter started", || adapter.executions() == 1).await;
    assert!(
        rig.client
            .stop_run(adm.run_id)
            .await
            .unwrap()
            .data
            .cancel_requested
    );
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    assert!(snap.outcome.as_ref().unwrap().report.is_none());
    assert!(rig.per_run_dirs().is_empty());
    let exec = receipt(&snap).unwrap();
    // The effect started: conservative reservation is retained, never reported as released.
    assert_eq!(exec.usage.status.as_str(), "reconciled_unknown");
    assert_eq!(exec.usage.measurement_status.as_str(), "unknown");
    assert_eq!(exec.usage.actual.as_ref().and_then(|a| a.requests), Some(1));
    let ledger = rig
        .store()
        .exec_ledger(&exec.budget_scope, &exec.usage.period_key)
        .unwrap();
    assert_eq!((ledger.requests, ledger.active_slots), (1, 0));
    rig.shutdown().await;
}

#[tokio::test]
async fn ex08_account_identity_continuity_and_unverified_adapters() {
    let rig = Rig::start(&[CODEX]).await;
    let adapter = rig.adapter(CODEX);
    let fp_x = "a".repeat(32);
    let fp_y = "b".repeat(32);
    adapter.configure(|b| b.probe.account_identity = AccountIdentity::verified(fp_x.clone()));
    rig.ready_cli("p1", CODEX).await;

    // Unverified adapters record `unknown`/null and never claim continuity.
    let rig_unverified = Rig::start(&[AdapterKind::CliAgy]).await;
    rig_unverified.ready_cli("agy", AdapterKind::CliAgy).await;
    let snap = rig_unverified.run_to_terminal("ex08.unv", "agy").await;
    assert_eq!(snap.state, RunState::Succeeded);
    let r = receipt(&snap).unwrap();
    assert_eq!(r.account_identity, AccountIdentity::unknown());
    rig_unverified.shutdown().await;

    // Verified at admission, different fingerprint at may_dispatch: fail closed, zero spawns.
    {
        let store = rig.store();
        let adapter = adapter.clone();
        let fp_y = fp_y.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                adapter.configure(|b| {
                    b.probe.account_identity = AccountIdentity::verified(fp_y.clone())
                });
                // An explicit probe refreshes readiness with the new identity.
                store
                    .exec_record_probe("p1", &adapter_probe(&adapter))
                    .unwrap();
            });
    }
    let adm = rig
        .submit("ex08.dispatch", Some(("p1", None)))
        .await
        .unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Failed);
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("execution_binding_changed")
    );
    assert_eq!(adapter.executions(), 0);
    let r = receipt(&snap).unwrap();
    assert_eq!(r.account_identity, AccountIdentity::verified(fp_x.clone()));
    assert_eq!(r.usage.status.as_str(), "released");

    // Retry with changed (or lost) identity fails closed at admission.
    rig.barrier.clear();
    let err = rig
        .client
        .retry_run(adm.run_id, "ex08.retry.y")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");
    adapter.configure(|b| b.probe.account_identity = AccountIdentity::unknown());
    rig.client.probe_profile("p1").await.unwrap();
    let err = rig
        .client
        .retry_run(adm.run_id, "ex08.retry.unknown")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");
    assert_eq!(adapter.executions(), 0);

    // Restoring the original verified identity allows an explicit retry.
    adapter.configure(|b| b.probe.account_identity = AccountIdentity::verified(fp_x.clone()));
    rig.client.probe_profile("p1").await.unwrap();
    let retry = rig
        .client
        .retry_run(adm.run_id, "ex08.retry.x")
        .await
        .unwrap()
        .data;
    let snap = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    assert_eq!(adapter.executions(), 1);
    rig.shutdown().await;
}

fn adapter_probe(
    adapter: &Arc<apollo_service::execution::FakeAdapter>,
) -> apollo_service::execution::ProbeObservation {
    use apollo_service::execution::{ExecutionAdapter, ProbeInput};
    let profile = apollo_service::execution::ProfileRecord {
        profile_id: "p1".into(),
        profile_revision: 1,
        display_name: "p1".into(),
        role_label: "general".into(),
        adapter_kind: CODEX,
        destination_id: CODEX.canonical_destination().to_string(),
        connection_id: None,
        requested_model: None,
        budget_scope: "cli:codex".into(),
        tool_policy: "disabled".into(),
        bounds: Default::default(),
        enabled: true,
    };
    adapter.probe(&ProbeInput {
        profile,
        credential_configured: false,
    })
}

#[tokio::test]
async fn ex09_cold_stale_unapproved_signin_and_control_rejections_have_zero_effects() {
    let clock = ManualClock::new(Utc::now());
    let rig = Rig::start_with(&[CODEX], Some(clock.clone()), None).await;
    let adapter = rig.adapter(CODEX);
    let store = rig.store();
    store
        .exec_put_profile(&ProfileInput::new("p1", CODEX))
        .unwrap();
    rig.approve(CODEX, true);

    let reject = |key: &'static str, status: u16, code: &'static str| {
        let rig = &rig;
        let adapter = adapter.clone();
        async move {
            let before = rig.row_counts();
            let (s, body) = post_tasks(rig, V11, key, selected_body("p1")).await;
            assert_eq!(
                (s, error_code(&body).as_str()),
                (status, code),
                "{key}: {body}"
            );
            assert_eq!(
                rig.row_counts(),
                before,
                "{key}: no task, run or reservation created"
            );
            assert_eq!(adapter.executions(), 0, "{key}: zero spawns/HTTP");
            assert!(rig.per_run_dirs().is_empty(), "{key}: zero per-run files");
        }
    };

    // Never probed.
    reject("ex09.cold", 409, "readiness_unknown").await;
    // Explicit probe: refreshes readiness, takes no project input and creates no run.
    let status = rig.client.probe_profile("p1").await.unwrap().data;
    assert_eq!(
        status.readiness_state,
        apollo_core::execution::ReadinessState::Fresh
    );
    assert_eq!(rig.row_counts(), (0, 0));
    assert_eq!(adapter.executions(), 0);

    // Unapproved destination (checked before readiness freshness).
    rig.approve(CODEX, false);
    reject("ex09.dest", 403, "destination_not_approved").await;
    rig.approve(CODEX, true);

    // Signed out / unknown sign-in.
    adapter.configure(|b| b.probe.sign_in_state = SignInState::NotSignedIn);
    rig.client.probe_profile("p1").await.unwrap();
    reject("ex09.signed_out", 409, "not_signed_in").await;
    adapter.configure(|b| b.probe.sign_in_state = SignInState::AuthUnknown);
    rig.client.probe_profile("p1").await.unwrap();
    reject("ex09.auth_unknown", 409, "auth_status_unknown").await;
    adapter.configure(|b| b.probe.sign_in_state = SignInState::SignedIn);

    // Unverified required control, degraded capability.
    adapter.configure(|b| {
        b.probe.required_controls.tool_disable_verified = ControlVerification::Unverified
    });
    rig.client.probe_profile("p1").await.unwrap();
    reject("ex09.control", 409, "control_unverified").await;
    adapter.configure(|b| {
        b.probe.required_controls = apollo_service::execution::all_verified_controls();
        b.probe.capability_state = CapabilityState::Degraded;
    });
    rig.client.probe_profile("p1").await.unwrap();
    reject("ex09.degraded", 409, "capability_unavailable").await;
    adapter.configure(|b| b.probe.capability_state = CapabilityState::Ready);

    // Stale readiness after the TTL.
    rig.client.probe_profile("p1").await.unwrap();
    clock.advance(ChronoDuration::minutes(16));
    reject("ex09.stale", 409, "readiness_stale").await;

    // Missing profile and bad revision.
    let (s, body) = post_tasks(&rig, V11, "ex09.nop", selected_body("nope")).await;
    assert_eq!((s, error_code(&body).as_str()), (404, "profile_not_found"));
    rig.client.probe_profile("p1").await.unwrap();
    let err = rig
        .submit("ex09.rev", Some(("p1", Some(9))))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "profile_revision_mismatch");
    assert_eq!(rig.row_counts(), (0, 0));

    // With everything repaired the same profile runs.
    let snap = rig.run_to_terminal("ex09.ok", "p1").await;
    assert_eq!(snap.state, RunState::Succeeded);
    assert_eq!(adapter.executions(), 1);
    rig.shutdown().await;
}

/// Contract 1.3a: the profile list reads active revisions and readiness without probing.
#[tokio::test]
async fn the_profile_list_reads_active_revisions_and_freshness() {
    let rig = Rig::start(&[CODEX, AdapterKind::CloudOpenai]).await;
    let (status, body) = get_json(&rig, V11, "/v1/execution/profiles").await;
    assert_eq!(
        (status, &body["data"]["items"]),
        (200, &json!([])),
        "{body}"
    );

    rig.ready_cli("b-codex", CODEX).await;
    rig.ready_cloud("a-cloud", AdapterKind::CloudOpenai, "conn-a")
        .await;
    let mut unprobed = ProfileInput::new("c-cold", CODEX);
    unprobed.display_name = "Cold".into();
    rig.store().exec_put_profile(&unprobed).unwrap();
    unprobed.display_name = "Cold, renamed".into();
    rig.store().exec_put_profile(&unprobed).unwrap();

    let (status, body) = get_json(&rig, V11, "/v1/execution/profiles").await;
    assert_eq!(status, 200, "{body}");
    let items = body["data"]["items"].as_array().unwrap();
    let ids: Vec<_> = items.iter().map(|i| &i["profile"]["profile_id"]).collect();
    assert_eq!(
        ids,
        [&json!("a-cloud"), &json!("b-codex"), &json!("c-cold")]
    );
    let fresh: Vec<_> = items.iter().map(|i| &i["readiness_state"]).collect();
    assert_eq!(fresh, [&json!("fresh"), &json!("fresh"), &json!("unknown")]);
    assert_eq!(items[0]["profile"]["credential_configured"], true);
    assert_eq!(
        (
            &items[2]["profile"]["profile_revision"],
            &items[2]["profile"]["display_name"]
        ),
        (&json!(2), &json!("Cold, renamed"))
    );
    let text = body.to_string();
    for private in ["credential_binding", "account", "quota"] {
        assert!(
            !text.contains(private),
            "{private} reached the list: {text}"
        );
    }
    let typed = rig.client.list_execution_profiles().await.unwrap();
    assert_eq!(typed.data.items.len(), 3);

    let (status, body) = get_json(&rig, V10, "/v1/execution/profiles").await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "capability_unavailable"),
        "{body}"
    );
    rig.shutdown().await;
}

/// X1.5a: an adapter without a quota read answers `no_quota_read`, and a read changes neither
/// readiness nor admission or dispatch: the next submit runs exactly as before.
#[tokio::test]
async fn a_quota_read_leaves_readiness_admission_and_dispatch_unchanged() {
    let rig = Rig::start(&[AdapterKind::CliClaude]).await;
    rig.ready_cli("claude", AdapterKind::CliClaude).await;
    let before = rig.store().exec_profile_status("claude").unwrap();
    let obs = rig.client.get_profile_quota("claude").await.unwrap().data;
    assert_eq!(obs.status, apollo_core::quota::QuotaStatus::Unknown);
    assert_eq!(obs.reasons, ["no_quota_read"]);
    let after = rig.store().exec_profile_status("claude").unwrap();
    assert_eq!(after, before, "readiness and capability are unchanged");
    assert_eq!(rig.adapter(AdapterKind::CliClaude).executions(), 0);
    let snapshot = rig.run_to_terminal("x15.after-quota", "claude").await;
    assert_eq!(snapshot.state, RunState::Succeeded, "{snapshot:?}");
    assert_eq!(rig.adapter(AdapterKind::CliClaude).executions(), 1);
    rig.shutdown().await;
}
