#![cfg(windows)]
//! C6.2 remediation: monthly cost caps, readiness revalidation inside the `may_dispatch`
//! writer transaction, and a Stop response that carries one committed state.

mod exec_support;

use std::sync::Arc;

use apollo_core::execution::{AdapterKind, CapabilityState, ControlVerification};
use apollo_core::protocol::Version;
use apollo_core::wire::RunState;
use apollo_service::execution::{
    DispatchPoint, ExecutionAdapter, FakeOutput, FakeUsage, ProbeInput, ProbeObservation,
};
use apollo_service::store::exec::ProfileInput;
use exec_support::{outcome_reason, receipt, wait_until, Rig};
use reqwest::Method;
use serde_json::Value;
use uuid::Uuid;

const CODEX: AdapterKind = AdapterKind::CliCodex;
const OPENAI: AdapterKind = AdapterKind::CloudOpenai;
const V10: Version = Version { major: 1, minor: 0 };
const V11: Version = Version { major: 1, minor: 1 };

fn cost_profile(id: &str, sub_cost_cap: Option<i64>) -> ProfileInput {
    let mut input = ProfileInput::new(id, OPENAI);
    input.connection_id = Some("conn-1".to_string());
    input.requested_model = Some("fake-model".to_string());
    if let Some(cap) = sub_cost_cap {
        input.bounds.sub_caps = Some(apollo_service::execution::ProfileSubCaps {
            period_cost_micros_usd_cap: Some(cap),
            ..Default::default()
        });
    }
    input
}

/// Runs one seed attempt through profile `b` with the given usage and returns
/// `(scope, period, reserved cost estimate)`.
async fn seed(rig: &Rig, usage: FakeUsage) -> (String, String, i64) {
    rig.adapter(OPENAI).configure(|b| b.usage = usage);
    let snap = rig.run_to_terminal("cost.seed", "b").await;
    let r = receipt(&snap).unwrap();
    let est = r
        .usage
        .reserved
        .cost_micros_usd
        .expect("synthetic estimate");
    assert!(est > 0);
    (r.budget_scope.clone(), r.usage.period_key.clone(), est)
}

async fn stop_all(rig: &Rig, runs: &[Uuid]) {
    for run in runs {
        let _ = rig.client.stop_run(*run).await;
    }
    for run in runs {
        rig.client.wait_for_run(*run).await.unwrap();
    }
}

#[tokio::test]
async fn cost_caps_scope_profile_boundary_aliases_and_zero_dispatch() {
    let rig = Rig::start(&[OPENAI]).await;
    for id in ["a", "b", "c"] {
        rig.ready_cloud(id, OPENAI, "conn-1").await;
    }
    let (scope, period, est) = seed(
        &rig,
        FakeUsage::ReportedCost {
            total_tokens: 1000,
            cost_micros_usd: 50,
        },
    )
    .await;
    let store = rig.store();
    assert_eq!(
        store.exec_ledger(&scope, &period).unwrap().cost_micros_usd,
        50
    );

    // Scope room for exactly two more reservations (equality is allowed); A is sub-capped at one.
    let cap = |n: i64| store.exec_put_budget_scope(&scope, 8, None, Some(50 + n * est), None);
    cap(2).unwrap();
    store
        .exec_put_profile(&cost_profile("a", Some(est)))
        .unwrap();
    let adapter = rig.adapter(OPENAI);
    adapter.configure(|b| b.output = FakeOutput::Hold);
    let base = adapter.executions();

    let a1 = rig.submit("cost.a1", Some(("a", None))).await.unwrap();
    wait_until("a1 dispatched", || adapter.executions() == base + 1).await;
    let before = (rig.row_counts(), adapter.executions());
    let err = rig.submit("cost.a2", Some(("a", None))).await.unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached", "profile cost sub-cap");
    assert_eq!(
        (rig.row_counts(), adapter.executions()),
        before,
        "zero effects"
    );

    let b1 = rig.submit("cost.b1", Some(("b", None))).await.unwrap();
    // Scope is now exactly at its cap; alias C is rejected with zero effects.
    let before = (rig.row_counts(), adapter.executions(), rig.per_run_dirs());
    let err = rig.submit("cost.c1", Some(("c", None))).await.unwrap_err();
    assert_eq!(
        err.code(),
        "usage_cap_reached",
        "exhausted scope across aliases"
    );
    assert_eq!(
        (rig.row_counts(), adapter.executions(), rig.per_run_dirs()),
        before
    );

    // Off-by-one: one micro-USD short of a third reservation rejects, the exact cap admits.
    cap(3).map(|_| ()).unwrap();
    store
        .exec_put_budget_scope(&scope, 8, None, Some(50 + 3 * est - 1), None)
        .unwrap();
    let err = rig.submit("cost.c2", Some(("c", None))).await.unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached");
    cap(3).unwrap();
    let c3 = rig.submit("cost.c3", Some(("c", None))).await.unwrap();

    stop_all(&rig, &[a1.run_id, b1.run_id, c3.run_id]).await;
    rig.shutdown().await;
}

#[tokio::test]
async fn cost_cap_fails_closed_when_no_estimate_is_available() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.adapter(OPENAI).configure(|b| b.probe.cost_rates = None);
    rig.ready_cloud("b", OPENAI, "conn-1").await;
    let store = rig.store();
    store
        .exec_put_budget_scope("scope-conn-1", 4, None, Some(i64::MAX / 2), None)
        .unwrap();
    let before = rig.row_counts();
    let err = rig
        .submit("cost.unknown", Some(("b", None)))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached");
    assert_eq!(rig.row_counts(), before);
    assert_eq!(rig.adapter(OPENAI).executions(), 0);
    assert!(rig.per_run_dirs().is_empty());

    // Without a cost cap the same unknown estimate admits and never counts as a known zero.
    store
        .exec_put_budget_scope("scope-conn-1", 4, None, None, None)
        .unwrap();
    let snap = rig.run_to_terminal("cost.unknown.ok", "b").await;
    assert_eq!(snap.state, RunState::Succeeded);
    let r = receipt(&snap).unwrap();
    assert_eq!(r.usage.reserved.cost_micros_usd, None);
    assert_eq!(r.usage.actual.as_ref().unwrap().cost_micros_usd, None);
    rig.shutdown().await;
}

#[tokio::test]
async fn cost_reservations_serialize_under_concurrent_admission() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("b", OPENAI, "conn-1").await;
    let (scope, _, est) = seed(
        &rig,
        FakeUsage::ReportedCost {
            total_tokens: 10,
            cost_micros_usd: 0,
        },
    )
    .await;
    rig.store()
        .exec_put_budget_scope(&scope, 16, None, Some(3 * est), None)
        .unwrap();
    rig.adapter(OPENAI)
        .configure(|b| b.output = FakeOutput::Hold);
    let mut tasks = Vec::new();
    for i in 0..8 {
        let client = rig.client.clone();
        let submit = rig.submit_body();
        tasks.push(tokio::spawn(async move {
            client
                .submit_task_selected(
                    &format!("cost.conc.{i}"),
                    &submit,
                    &apollo_core::execution::ExecutionSelection {
                        profile_id: "b".into(),
                        profile_revision: None,
                    },
                )
                .await
        }));
    }
    let mut admitted = Vec::new();
    let mut rejected = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(env) => admitted.push(env.data.run_id),
            Err(err) => {
                assert_eq!(err.code(), "usage_cap_reached");
                rejected += 1;
            }
        }
    }
    assert_eq!((admitted.len(), rejected), (3, 5));
    stop_all(&rig, &admitted).await;
    rig.shutdown().await;
}

#[tokio::test]
async fn missing_cost_after_restart_keeps_the_conservative_reservation() {
    let mut rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("b", OPENAI, "conn-1").await;
    let store = rig.store();
    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::AfterMaterialization, move |_| store.close());
    }
    let adm = rig.submit("cost.crash", Some(("b", None))).await.unwrap();
    wait_until("crash boundary", || store.is_closed()).await;
    rig.restart(&[OPENAI]).await;

    let snap = rig.client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(snap.state, RunState::Interrupted);
    let r = receipt(&snap).unwrap();
    assert_eq!(r.usage.status.as_str(), "reconciled_unknown");
    let est = r.usage.reserved.cost_micros_usd.unwrap();
    assert!(est > 0);
    assert!(
        r.usage.actual.is_none(),
        "unknown actual cost stays unreported"
    );
    let ledger = rig
        .store()
        .exec_ledger(&r.budget_scope, &r.usage.period_key)
        .unwrap();
    assert_eq!((ledger.cost_micros_usd, ledger.active_slots), (est, 0));
    assert_eq!(rig.adapter(OPENAI).executions(), 0);
    rig.shutdown().await;
}

#[tokio::test]
async fn settlement_preserves_reserved_cost_for_unreported_cost_and_keeps_higher_known_cost() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("b", OPENAI, "conn-1").await;
    let adapter = rig.adapter(OPENAI);

    // Tokens reported, cost unreported: conservative cost reservation retained, actual cost unknown.
    adapter.configure(|b| b.usage = FakeUsage::Reported { total_tokens: 900 });
    let snap = rig.run_to_terminal("cost.tokens-only", "b").await;
    let r = receipt(&snap).unwrap();
    let est = r.usage.reserved.cost_micros_usd.unwrap();
    assert_eq!(r.usage.status.as_str(), "reconciled");
    assert_eq!(r.usage.actual.as_ref().unwrap().cost_micros_usd, None);
    let ledger = |rig: &Rig| {
        rig.store()
            .exec_ledger(&r.budget_scope, &r.usage.period_key)
            .unwrap()
    };
    assert_eq!(ledger(&rig).cost_micros_usd, est);

    // Partial cost below the reservation keeps the reservation; above it, the known cost wins.
    adapter.configure(|b| b.usage = FakeUsage::PartialCost { cost_micros_usd: 1 });
    rig.run_to_terminal("cost.partial-low", "b").await;
    assert_eq!(ledger(&rig).cost_micros_usd, 2 * est);
    adapter.configure(|b| {
        b.usage = FakeUsage::PartialCost {
            cost_micros_usd: 3 * est,
        }
    });
    rig.run_to_terminal("cost.partial-high", "b").await;
    assert_eq!(ledger(&rig).cost_micros_usd, 5 * est);
    rig.shutdown().await;
}

#[tokio::test]
async fn actual_cost_above_estimate_is_charged_once_and_blocks_the_next_admission() {
    let mut rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("b", OPENAI, "conn-1").await;
    let (scope, period, est) = seed(
        &rig,
        FakeUsage::ReportedCost {
            total_tokens: 1000,
            cost_micros_usd: 0,
        },
    )
    .await;
    let actual = 4 * est;
    rig.adapter(OPENAI).configure(|b| {
        b.usage = FakeUsage::ReportedCost {
            total_tokens: 1000,
            cost_micros_usd: actual,
        }
    });
    let snap = rig.run_to_terminal("cost.over", "b").await;
    let r = receipt(&snap).unwrap();
    assert_eq!(
        r.usage.actual.as_ref().unwrap().cost_micros_usd,
        Some(actual)
    );
    assert_eq!(
        rig.store()
            .exec_ledger(&scope, &period)
            .unwrap()
            .cost_micros_usd,
        actual
    );
    // Restarts never double count.
    rig.restart(&[OPENAI]).await;
    rig.restart(&[OPENAI]).await;
    let store = rig.store();
    assert_eq!(
        store.exec_ledger(&scope, &period).unwrap().cost_micros_usd,
        actual
    );

    store
        .exec_put_budget_scope(&scope, 4, None, Some(actual + est - 1), None)
        .unwrap();
    let before = rig.row_counts();
    let err = rig
        .submit("cost.next.low", Some(("b", None)))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached");
    assert_eq!(rig.row_counts(), before);
    store
        .exec_put_budget_scope(&scope, 4, None, Some(actual + est), None)
        .unwrap();
    let snap = rig.run_to_terminal("cost.next.ok", "b").await;
    assert_eq!(snap.state, RunState::Succeeded);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Readiness revalidation inside the may_dispatch writer transaction.
// ---------------------------------------------------------------------------------------------

async fn readiness_drop_case(
    label: &str,
    degrade: impl Fn(&mut ProbeObservation) + Send + Sync + 'static,
    reason: &str,
) {
    let rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    let adapter = rig.adapter(CODEX);
    {
        let adapter = adapter.clone();
        let store = rig.store();
        let degrade = Arc::new(degrade);
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                let profile = store.exec_get_profile("p1", None).unwrap().unwrap();
                let input = ProbeInput {
                    profile,
                    credential_configured: false,
                };
                let before_fp = adapter.probe(&input).fingerprint();
                adapter.configure(|b| degrade(&mut b.probe));
                let obs = adapter.probe(&input);
                assert_eq!(
                    obs.fingerprint(),
                    before_fp,
                    "same executable/version/config"
                );
                store.exec_record_probe("p1", &obs).unwrap();
            });
    }
    let adm = rig.submit(label, Some(("p1", None))).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Failed, "{label}");
    assert_eq!(outcome_reason(&snap).as_deref(), Some(reason), "{label}");
    assert!(snap.outcome.as_ref().unwrap().report.is_none(), "{label}");
    assert_eq!(adapter.executions(), 0, "{label}: zero spawn");
    assert!(rig.per_run_dirs().is_empty(), "{label}: zero per-run files");
    let markers: i64 = rig
        .store()
        .with_connection(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM run_executions WHERE may_dispatch_at IS NOT NULL",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(markers, 0, "{label}: no may_dispatch marker");
    let r = receipt(&snap).unwrap();
    assert_eq!(r.usage.status.as_str(), "released", "{label}");
    let ledger = rig
        .store()
        .exec_ledger(&r.budget_scope, &r.usage.period_key)
        .unwrap();
    assert_eq!((ledger.requests, ledger.active_slots), (0, 0), "{label}");
    rig.shutdown().await;
}

#[tokio::test]
async fn readiness_capability_drop_with_same_fingerprint_denies_at_may_dispatch() {
    readiness_drop_case(
        "ready.capability",
        |p| p.capability_state = CapabilityState::Degraded,
        "capability_unavailable",
    )
    .await;
}

#[tokio::test]
async fn readiness_required_control_drop_with_same_fingerprint_denies_at_may_dispatch() {
    readiness_drop_case(
        "ready.control",
        |p| p.required_controls.process_tree_kill_verified = ControlVerification::Unverified,
        "control_unverified",
    )
    .await;
}

// ---------------------------------------------------------------------------------------------
// Stop returns one committed state.
// ---------------------------------------------------------------------------------------------

async fn stop_raw(rig: &Rig, v: Version, run: Uuid) -> (u16, Value) {
    rig.client
        .raw_at_version(Method::POST, &format!("/v1/runs/{run}/stop"), v, None, None)
        .await
        .expect("raw stop")
}

#[tokio::test]
async fn v11_stop_response_carries_one_committed_state_under_immediate_settlement() {
    let rig = Rig::start(&[CODEX, OPENAI]).await;
    rig.ready_cli("p1", CODEX).await;
    rig.ready_cloud("b", OPENAI, "conn-1").await;
    let adapter = rig.adapter(CODEX);
    adapter.configure(|b| b.output = FakeOutput::Hold);

    for i in 0..5 {
        let base = adapter.executions();
        let adm = rig
            .submit(&format!("stop.live.{i}"), Some(("p1", None)))
            .await
            .unwrap();
        wait_until("dispatched", || adapter.executions() == base + 1).await;
        let (status, body) = stop_raw(&rig, V11, adm.run_id).await;
        assert_eq!(status, 200, "{body}");
        let data = &body["data"];
        // The worker may settle the run instantly, but this response is the stop transaction's
        // own state: still running with the reservation unsettled.
        assert_eq!(data["state"], "running", "{body}");
        assert_eq!(data["cancel_requested"], true);
        assert_eq!(data["execution"]["usage"]["status"], "reserved", "{body}");

        // Repeated Stop is idempotent: either the same in-flight view or already_terminal.
        let (status2, body2) = stop_raw(&rig, V11, adm.run_id).await;
        assert!(status2 == 200 || status2 == 409, "{status2} {body2}");
        let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Cancelled);
    }

    // A queued run (the single worker is busy) settles inside the Stop transaction: one terminal
    // view whose reservation is already released.
    let holder = rig.submit("stop.holder", Some(("p1", None))).await.unwrap();
    let base = adapter.executions();
    wait_until("holder dispatched", || adapter.executions() == base + 1).await;
    let queued = rig.submit("stop.queued", Some(("b", None))).await.unwrap();
    let (status, body) = stop_raw(&rig, V11, queued.run_id).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["state"], "cancelled", "{body}");
    assert_eq!(
        body["data"]["execution"]["usage"]["status"], "released",
        "{body}"
    );

    // The legacy projection keeps the v1.0 shape.
    let (status, body) = stop_raw(&rig, V10, holder.run_id).await;
    assert_eq!(status, 200, "{body}");
    assert!(body["data"].get("execution").is_none(), "{body}");
    rig.client.wait_for_run(holder.run_id).await.unwrap();
    rig.shutdown().await;
}
