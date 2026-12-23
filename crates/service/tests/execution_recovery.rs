#![cfg(windows)]
//! C6.2 offline acceptance: durable usage accounting and crash recovery (EX-04, EX-05),
//! shared scopes, caps, concurrency and rollover (EX-06), connection binding (EX-07) and the
//! v6 -> v7 migration. A "crash" freezes durable state by closing the store at an exact
//! boundary; the next service start runs the real startup recovery.

mod exec_support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use apollo_core::execution::{AdapterKind, MeasurementStatus, UsageAmounts, UsageObservation};
use apollo_core::wire::{RunState, Snapshot};
use apollo_service::execution::{DispatchPoint, FakeOutput, FakeUsage};
use apollo_service::runtime::ManualClock;
use apollo_service::store::exec::{ObservationOutcome, ProfileInput};
use apollo_service::store::StateStore;
use chrono::{TimeZone, Utc};
use exec_support::{outcome_reason, receipt, wait_until, FinalReceiptHook, Rig};
use uuid::Uuid;

const CODEX: AdapterKind = AdapterKind::CliCodex;
const OPENAI: AdapterKind = AdapterKind::CloudOpenai;
const ACTUAL_TOKENS: i64 = 50_000_000;

fn reconciliation_required(snapshot: &Snapshot) -> bool {
    snapshot
        .outcome
        .as_ref()
        .is_some_and(|o| o.reconciliation_required)
}

async fn crash_after_usage(with_stop: bool) {
    let mut rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("c1", OPENAI, "conn-1").await;
    rig.adapter(OPENAI).configure(|b| {
        b.usage = FakeUsage::Reported {
            total_tokens: ACTUAL_TOKENS,
        }
    });
    let store = rig.store();
    let caller = rig.caller();
    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::AfterUsageObserved, move |run_id| {
                if with_stop {
                    let _ = store.stop_run(caller, run_id);
                }
                store.close(); // crash: durable state is frozen exactly here
            });
    }
    let adm = rig.submit("ex04.k", Some(("c1", None))).await.unwrap();
    wait_until("crash boundary", || store.is_closed()).await;

    rig.restart(&[OPENAI]).await;
    let snap = rig.client.get_run(adm.run_id).await.unwrap().data;
    if with_stop {
        assert_eq!(snap.state, RunState::Cancelled);
        assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    } else {
        assert_eq!(snap.state, RunState::Interrupted);
        assert_eq!(outcome_reason(&snap).as_deref(), Some("service_restarted"));
        assert!(
            !reconciliation_required(&snap),
            "cloud effect resolved by crash"
        );
    }
    assert_eq!(rig.adapter(OPENAI).executions(), 0, "zero re-sends");
    let r = receipt(&snap).unwrap();
    assert_eq!(r.usage.status.as_str(), "reconciled");
    assert_eq!(r.usage.measurement_status, MeasurementStatus::Reported);
    assert_eq!(
        r.usage.actual.as_ref().unwrap().total_tokens,
        Some(ACTUAL_TOKENS)
    );
    assert!(r.usage.actual.as_ref().unwrap().total_tokens > r.usage.reserved.total_tokens);
    let store = rig.store();
    let ledger = store
        .exec_ledger(&r.budget_scope, &r.usage.period_key)
        .unwrap();
    assert_eq!(
        (ledger.tokens, ledger.active_slots),
        (ACTUAL_TOKENS, 0),
        "actual charged once"
    );

    // A second restart must not double-count.
    rig.restart(&[OPENAI]).await;
    let ledger = rig
        .store()
        .exec_ledger(&r.budget_scope, &r.usage.period_key)
        .unwrap();
    assert_eq!(ledger.tokens, ACTUAL_TOKENS);

    // Next admission is rejected when the balance cannot cover its reservation...
    rig.store()
        .exec_put_budget_scope(&r.budget_scope, 4, Some(ACTUAL_TOKENS + 1), None, None)
        .unwrap();
    let before = rig.row_counts();
    let err = rig
        .submit("ex04.next.low", Some(("c1", None)))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached");
    assert_eq!(rig.row_counts(), before);
    assert_eq!(rig.adapter(OPENAI).executions(), 0);
    // ...and succeeds when it can.
    rig.store()
        .exec_put_budget_scope(&r.budget_scope, 4, Some(ACTUAL_TOKENS * 3), None, None)
        .unwrap();
    let snap = rig.run_to_terminal("ex04.next.ok", "c1").await;
    assert_eq!(snap.state, RunState::Succeeded);
    assert_eq!(rig.adapter(OPENAI).executions(), 1);
    rig.shutdown().await;
}

#[tokio::test]
async fn ex04_crash_after_recorded_usage_charges_actual_once_without_resend() {
    crash_after_usage(false).await;
}

#[tokio::test]
async fn ex04_crash_after_recorded_usage_with_stop_settles_cancelled() {
    crash_after_usage(true).await;
}

async fn crash_in_flight(point: DispatchPoint) -> (Rig, Uuid) {
    let rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    let store = rig.store();
    {
        let store = store.clone();
        rig.barrier.on(point, move |_| store.close());
    }
    let adm = rig.submit("ex05.k", Some(("p1", None))).await.unwrap();
    wait_until("crash boundary", || store.is_closed()).await;
    (rig, adm.run_id)
}

#[tokio::test]
async fn ex05_unresolved_effect_holds_slot_and_blocks_retry_until_proven_absent() {
    let (mut rig, run_id) = crash_in_flight(DispatchPoint::AfterMaterialization).await;
    rig.stop().await;
    // A crash can leave the per-run directory behind; recovery must remove it.
    let leftover = rig.root.join("tmp").join(format!("exec-{run_id}"));
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("goal.txt"), b"leftover").unwrap();
    rig.start_again_with(&[CODEX], |a| a[0].set_absence_provable(false))
        .await;

    let snap = rig.client.get_run(run_id).await.unwrap().data;
    assert_eq!(snap.state, RunState::Interrupted);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("service_restarted"));
    assert!(reconciliation_required(&snap));
    assert!(rig.per_run_dirs().is_empty(), "partial per-run dir cleaned");
    assert_eq!(rig.adapter(CODEX).executions(), 0);
    let r = receipt(&snap).unwrap();
    assert_eq!(r.usage.status.as_str(), "reconciled_unknown");
    let store = rig.store();
    let ledger = store
        .exec_ledger(&r.budget_scope, &r.usage.period_key)
        .unwrap();
    assert_eq!(
        ledger.active_slots, 1,
        "slot held while the effect is unresolved"
    );

    // Retry is blocked, and a new run cannot take the held slot.
    let err = rig
        .client
        .retry_run(run_id, "ex05.retry.blocked")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "reconciliation_required");
    let err = rig
        .submit("ex05.new.blocked", Some(("p1", None)))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "concurrency_limit_reached");
    assert_eq!(rig.adapter(CODEX).executions(), 0);

    // Later proof of absence frees the slot and allows an explicit retry.
    store.exec_resolve_effect(run_id).unwrap();
    assert_eq!(
        store
            .exec_ledger(&r.budget_scope, &r.usage.period_key)
            .unwrap()
            .active_slots,
        0
    );
    let retry = rig
        .client
        .retry_run(run_id, "ex05.retry.ok")
        .await
        .unwrap()
        .data;
    let snap = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    assert_eq!(
        rig.adapter(CODEX).executions(),
        1,
        "only the explicit retry dispatches"
    );
    rig.shutdown().await;
}

#[tokio::test]
async fn ex05_confirmed_absence_frees_slot_and_allows_retry() {
    for point in [
        DispatchPoint::AfterDispatchCommit,
        DispatchPoint::AfterMaterialization,
    ] {
        let (mut rig, run_id) = crash_in_flight(point).await;
        rig.stop().await;
        rig.start_again_with(&[CODEX], |a| a[0].set_absence_provable(true))
            .await;
        let snap = rig.client.get_run(run_id).await.unwrap().data;
        assert_eq!(snap.state, RunState::Interrupted, "{point:?}");
        assert_eq!(outcome_reason(&snap).as_deref(), Some("service_restarted"));
        assert!(!reconciliation_required(&snap), "{point:?}");
        assert!(
            rig.adapter(CODEX).absence_confirmations().contains(&run_id),
            "{point:?}: absence positively confirmed"
        );
        let r = receipt(&snap).unwrap();
        let ledger = rig
            .store()
            .exec_ledger(&r.budget_scope, &r.usage.period_key)
            .unwrap();
        assert_eq!(ledger.active_slots, 0);
        assert_eq!(rig.adapter(CODEX).executions(), 0, "no automatic repeat");
        let retry = rig
            .client
            .retry_run(run_id, "ex05.retry")
            .await
            .unwrap()
            .data;
        let snap = rig.client.wait_for_run(retry.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Succeeded);
        assert_eq!(rig.adapter(CODEX).executions(), 1);
        rig.shutdown().await;
    }
}

#[tokio::test]
async fn ex05_crash_before_dispatch_marker_is_zero_effect() {
    let (mut rig, run_id) = crash_in_flight(DispatchPoint::BeforeDispatchCommit).await;
    rig.restart(&[CODEX]).await;
    let snap = rig.client.get_run(run_id).await.unwrap().data;
    assert_eq!(snap.state, RunState::Interrupted);
    assert!(!reconciliation_required(&snap));
    let r = receipt(&snap).unwrap();
    assert_eq!(r.usage.status.as_str(), "released");
    assert_eq!(rig.adapter(CODEX).executions(), 0);
    rig.shutdown().await;
}

async fn verifying_crash(stop_wins: bool) {
    let slot: Arc<Mutex<Option<(StateStore, apollo_core::admission::CallerContext)>>> =
        Arc::new(Mutex::new(None));
    let armed = Arc::new(AtomicBool::new(true));
    let hook = {
        let slot = slot.clone();
        let armed = armed.clone();
        FinalReceiptHook(Box::new(move |run_id| {
            if !armed.swap(false, Ordering::SeqCst) {
                return;
            }
            let guard = slot.lock().unwrap();
            let (store, caller) = guard.as_ref().unwrap();
            if stop_wins {
                let _ = store.stop_run(*caller, run_id);
            }
            store.close();
        }))
    };
    let mut rig = Rig::start_with(&[CODEX], None, Some(Arc::new(hook))).await;
    rig.ready_cli("p1", CODEX).await;
    *slot.lock().unwrap() = Some((rig.store(), rig.caller()));
    let store = rig.store();
    let adm = rig.submit("ex05.verify", Some(("p1", None))).await.unwrap();
    wait_until("final receipt boundary", || store.is_closed()).await;
    rig.restart(&[CODEX]).await;
    let snap = rig.client.get_run(adm.run_id).await.unwrap().data;
    let r = receipt(&snap).unwrap();
    if stop_wins {
        assert_eq!(snap.state, RunState::Cancelled);
        assert!(snap.outcome.as_ref().unwrap().report.is_none());
    } else {
        assert_eq!(
            snap.state,
            RunState::Succeeded,
            "owned verified report publishes"
        );
        assert!(snap.outcome.as_ref().unwrap().report.is_some());
    }
    assert_eq!(r.usage.status.as_str(), "reconciled");
    assert_eq!(rig.adapter(CODEX).executions(), 0);
    let ledger = rig
        .store()
        .exec_ledger(&r.budget_scope, &r.usage.period_key)
        .unwrap();
    assert_eq!(ledger.active_slots, 0);
    rig.shutdown().await;
}

#[tokio::test]
async fn ex05_verifying_crash_follows_publication_cutoff() {
    verifying_crash(false).await;
}

#[tokio::test]
async fn ex05_verifying_crash_with_stop_cancels_without_report() {
    verifying_crash(true).await;
}

fn sub_caps_profile(id: &str, connection: &str, token_cap: Option<i64>) -> ProfileInput {
    let mut input = ProfileInput::new(id, OPENAI);
    input.connection_id = Some(connection.to_string());
    input.requested_model = Some("fake-model".to_string());
    if let Some(cap) = token_cap {
        input.bounds.sub_caps = Some(apollo_service::execution::ProfileSubCaps {
            period_token_cap: Some(cap),
            ..Default::default()
        });
    }
    input
}

#[tokio::test]
async fn ex06_shared_scope_aliases_sub_caps_and_late_observations() {
    let rig = Rig::start(&[OPENAI]).await;
    for id in ["a", "b", "c"] {
        rig.ready_cloud(id, OPENAI, "conn-1").await;
    }
    let adapter = rig.adapter(OPENAI);
    adapter.configure(|b| b.usage = FakeUsage::Reported { total_tokens: 1000 });
    // Run once through B to learn the reservation size and seed the ledger.
    let snap = rig.run_to_terminal("ex06.seed", "b").await;
    let r = receipt(&snap).unwrap();
    let reserve = r.usage.reserved.total_tokens.unwrap();
    let scope = r.budget_scope.clone();
    let period = r.usage.period_key.clone();
    let store = rig.store();
    assert_eq!(store.exec_ledger(&scope, &period).unwrap().tokens, 1000);

    // Scope cap leaves room for exactly two more reservations; A has a tighter sub-cap.
    store
        .exec_put_budget_scope(&scope, 4, Some(1000 + 2 * reserve + 10), None, None)
        .unwrap();
    store
        .exec_put_profile(&sub_caps_profile("a", "conn-1", Some(reserve + 10)))
        .unwrap();
    store
        .exec_put_profile(&sub_caps_profile("c", "conn-1", Some(50_000_000)))
        .unwrap();
    adapter.configure(|b| b.output = FakeOutput::Hold);
    let base = adapter.executions();

    let a1 = rig.submit("ex06.a1", Some(("a", None))).await.unwrap();
    wait_until("a1 started", || adapter.executions() == base + 1).await;
    // Sub-cap tightens: A's second reservation is refused although the scope has room.
    let err = rig.submit("ex06.a2", Some(("a", None))).await.unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached");
    let b1 = rig.submit("ex06.b1", Some(("b", None))).await.unwrap();
    // Alias C has a huge sub-cap but the shared scope is full.
    let before = (rig.row_counts(), adapter.executions());
    let err = rig.submit("ex06.c1", Some(("c", None))).await.unwrap_err();
    assert_eq!(err.code(), "usage_cap_reached");
    assert_eq!(
        (rig.row_counts(), adapter.executions()),
        before,
        "zero effects"
    );

    // Stop both; dispatched reservations keep their conservative charge (no observation).
    for (i, adm) in [a1, b1].into_iter().enumerate() {
        // The single executor starts b1 only after a1 ends.
        wait_until("dispatched", || adapter.executions() == base + 1 + i).await;
        rig.client.stop_run(adm.run_id).await.unwrap();
        let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
        assert_eq!(snap.state, RunState::Cancelled);
    }
    let ledger = store.exec_ledger(&scope, &period).unwrap();
    assert_eq!(ledger.tokens, 1000 + 2 * reserve);
    assert_eq!(ledger.active_slots, 0);
    let err = rig.submit("ex06.c2", Some(("c", None))).await.unwrap_err();
    assert_eq!(
        err.code(),
        "usage_cap_reached",
        "filled scope still blocks alias C"
    );

    // Late and conflicting observations are audited and never change settled totals.
    let late = UsageObservation {
        measurement: MeasurementStatus::Reported,
        amounts: UsageAmounts {
            requests: Some(1),
            total_tokens: Some(9_999_999),
            ..UsageAmounts::default()
        },
    };
    let run = snap_run_id(&rig, "ex06.seed").await;
    let first = store.record_usage_observation(run, &late);
    assert_eq!(
        first.unwrap(),
        ObservationOutcome::Audited,
        "late observation is audit-only"
    );
    // The seeded run already has a durable observation of 1000; an identical repeat is idempotent.
    let seeded = UsageObservation {
        measurement: MeasurementStatus::Reported,
        amounts: UsageAmounts {
            requests: Some(1),
            input_tokens: Some(500),
            output_tokens: Some(500),
            total_tokens: Some(1000),
            ..UsageAmounts::default()
        },
    };
    assert_eq!(
        store.record_usage_observation(run, &seeded).unwrap(),
        ObservationOutcome::Duplicate
    );
    assert_eq!(store.exec_usage_audit_count(run).unwrap(), 1);
    assert_eq!(
        store.exec_ledger(&scope, &period).unwrap().tokens,
        1000 + 2 * reserve
    );
    rig.shutdown().await;
}

async fn snap_run_id(rig: &Rig, key: &str) -> Uuid {
    // Replaying the original submit returns the original run id (idempotent).
    rig.submit(key, Some(("b", None))).await.unwrap().run_id
}

#[tokio::test]
async fn ex06_concurrent_admissions_on_one_scope_serialize() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("a", OPENAI, "conn-1").await;
    rig.store()
        .exec_put_budget_scope("scope-conn-1", 3, None, None, None)
        .unwrap();
    let adapter = rig.adapter(OPENAI);
    adapter.configure(|b| b.output = FakeOutput::Hold);
    let mut tasks = Vec::new();
    for i in 0..8 {
        let client = rig.client.clone();
        let submit = rig.submit_body();
        tasks.push(tokio::spawn(async move {
            client
                .submit_task_selected(
                    &format!("ex06.conc.{i}"),
                    &submit,
                    &apollo_core::execution::ExecutionSelection {
                        profile_id: "a".into(),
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
                assert_eq!(err.code(), "concurrency_limit_reached");
                rejected += 1;
            }
        }
    }
    assert_eq!((admitted.len(), rejected), (3, 5));
    // One executor drains runs serially; the other admitted runs hold slots while queued.
    wait_until("first dispatched", || adapter.executions() == 1).await;
    for run in admitted {
        rig.client.stop_run(run).await.unwrap();
        rig.client.wait_for_run(run).await.unwrap();
    }
    let ledger = rig
        .store()
        .exec_ledger("scope-conn-1", &period_now())
        .unwrap();
    assert_eq!(ledger.active_slots, 0);
    rig.shutdown().await;
}

fn period_now() -> String {
    apollo_core::execution::period_key(Utc::now())
}

#[tokio::test]
async fn ex06_in_flight_attempt_reconciles_against_pinned_period() {
    let clock = ManualClock::new(Utc.with_ymd_and_hms(2026, 12, 31, 23, 58, 0).unwrap());
    let rig = Rig::start_with(&[OPENAI], Some(clock.clone()), None).await;
    rig.ready_cloud("a", OPENAI, "conn-1").await;
    rig.adapter(OPENAI)
        .configure(|b| b.usage = FakeUsage::Reported { total_tokens: 1234 });
    {
        let clock = clock.clone();
        rig.barrier
            .on(DispatchPoint::AfterMaterialization, move |_| {
                clock.set(Utc.with_ymd_and_hms(2027, 1, 1, 0, 5, 0).unwrap());
            });
    }
    let snap = rig.run_to_terminal("ex06.roll.1", "a").await;
    assert_eq!(snap.state, RunState::Succeeded);
    let r = receipt(&snap).unwrap();
    assert_eq!(
        r.usage.period_key, "2026-12",
        "period pinned at reservation commit"
    );
    let store = rig.store();
    assert_eq!(
        store
            .exec_ledger(&r.budget_scope, "2026-12")
            .unwrap()
            .tokens,
        1234
    );
    assert_eq!(
        store
            .exec_ledger(&r.budget_scope, "2027-01")
            .unwrap()
            .tokens,
        0
    );

    rig.barrier.clear();
    let snap = rig.run_to_terminal("ex06.roll.2", "a").await;
    let r2 = receipt(&snap).unwrap();
    assert_eq!(r2.usage.period_key, "2027-01");
    assert_eq!(
        store
            .exec_ledger(&r.budget_scope, "2026-12")
            .unwrap()
            .tokens,
        1234
    );
    assert_eq!(
        store
            .exec_ledger(&r.budget_scope, "2027-01")
            .unwrap()
            .tokens,
        1234
    );
    rig.shutdown().await;
}

#[tokio::test]
async fn ex07_key_rotation_preserves_scope_but_rebinding_fails_retry() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("c1", OPENAI, "conn-1").await;
    let adapter = rig.adapter(OPENAI);
    adapter.configure(|b| b.output = FakeOutput::Malformed);
    let store = rig.store();

    let first = rig.run_to_terminal("ex07.first", "c1").await;
    assert_eq!(first.state, RunState::Failed);
    assert_eq!(outcome_reason(&first).as_deref(), Some("output_invalid"));
    let r1 = receipt(&first).unwrap();
    let scope_before = store
        .exec_ledger(&r1.budget_scope, &r1.usage.period_key)
        .unwrap();

    // Routine rotation inside the same connection keeps scope, ledger and retry eligibility.
    let rotated = store.exec_rotate_credential("conn-1").unwrap();
    assert_eq!(rotated.credential_revision, 2);
    assert_eq!(rotated.budget_scope, "scope-conn-1");
    adapter.configure(|b| b.output = FakeOutput::Valid);
    let retry = rig
        .client
        .retry_run(first.run_id, "ex07.retry.rot")
        .await
        .unwrap()
        .data;
    let snap = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    let r2 = receipt(&snap).unwrap();
    assert_eq!(r2.budget_scope, r1.budget_scope);
    assert!(
        store
            .exec_ledger(&r1.budget_scope, &r1.usage.period_key)
            .unwrap()
            .tokens
            > scope_before.tokens,
        "same ledger keeps accumulating"
    );

    // Pinned revision: a profile edit makes the pinned retry fail; an unpinned retry re-pins.
    adapter.configure(|b| b.output = FakeOutput::Malformed);
    let pinned = rig
        .submit("ex07.pinned", Some(("c1", Some(1))))
        .await
        .unwrap();
    let pinned_snap = rig.client.wait_for_run(pinned.run_id).await.unwrap();
    assert_eq!(pinned_snap.state, RunState::Failed);
    let unpinned = rig
        .submit("ex07.unpinned", Some(("c1", None)))
        .await
        .unwrap();
    let unpinned_snap = rig.client.wait_for_run(unpinned.run_id).await.unwrap();
    assert_eq!(unpinned_snap.state, RunState::Failed);
    let mut cosmetic = ProfileInput::new("c1", OPENAI);
    cosmetic.connection_id = Some("conn-1".into());
    cosmetic.requested_model = Some("fake-model".into());
    cosmetic.display_name = "Renamed".into();
    let rev2 = store.exec_put_profile(&cosmetic).unwrap();
    assert_eq!(rev2.profile_revision, 2);
    let err = rig
        .client
        .retry_run(pinned.run_id, "ex07.retry.pinned")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "profile_revision_mismatch");
    adapter.configure(|b| b.output = FakeOutput::Valid);
    let repin = rig
        .client
        .retry_run(unpinned.run_id, "ex07.retry.unpinned")
        .await
        .unwrap()
        .data;
    let snap = rig.client.wait_for_run(repin.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Succeeded);
    assert_eq!(
        receipt(&snap).unwrap().profile_revision,
        2,
        "retry pins the active revision"
    );

    // Rebinding the profile to a different connection fails an unpinned retry.
    adapter.configure(|b| b.output = FakeOutput::Malformed);
    let victim = rig.submit("ex07.victim", Some(("c1", None))).await.unwrap();
    let victim_snap = rig.client.wait_for_run(victim.run_id).await.unwrap();
    assert_eq!(victim_snap.state, RunState::Failed);
    store
        .exec_put_budget_scope("scope-conn-2", 4, None, None, None)
        .unwrap();
    store
        .exec_put_connection(
            "conn-2",
            OPENAI.canonical_destination(),
            "scope-conn-2",
            true,
        )
        .unwrap();
    let mut rebound = cosmetic.clone();
    rebound.connection_id = Some("conn-2".into());
    store.exec_put_profile(&rebound).unwrap();
    rig.client.probe_profile("c1").await.unwrap();
    adapter.configure(|b| b.output = FakeOutput::Valid);
    let executions = adapter.executions();
    let err = rig
        .client
        .retry_run(victim.run_id, "ex07.retry.rebound")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");
    assert_eq!(
        adapter.executions(),
        executions,
        "no dispatch after rebinding"
    );
    rig.shutdown().await;
}

#[tokio::test]
async fn migration_v6_to_v7_reopens_historic_attempts_reports_and_evidence() {
    let mut rig = Rig::start(&[CODEX]).await;
    // Historic (pre-selection) state: a succeeded run with report + evidence, and a stopped one.
    let ok = rig.submit("mig.ok", None).await.unwrap();
    let ok_snap = rig.client.wait_for_run(ok.run_id).await.unwrap();
    assert_eq!(ok_snap.state, RunState::Succeeded);
    let report = ok_snap.outcome.as_ref().unwrap().report.clone().unwrap();
    let evidence = ok_snap.outcome.as_ref().unwrap().evidence.clone();
    let report_bytes = rig
        .client
        .get_artifact(ok.run_id, report.ref_id)
        .await
        .unwrap();
    let evidence_bytes = rig
        .client
        .get_evidence(ok.run_id, evidence[0].ref_id)
        .await
        .unwrap();
    let mut events = Vec::new();
    let mut watcher = rig.client.watch_run(ok.run_id, Some(0));
    while let Some(item) = watcher.next_item().await.unwrap() {
        if let apollo_client::WatchItem::Event(ev) = item {
            events.push(serde_json::to_value(&ev).unwrap());
        }
    }
    let before = serde_json::to_value(&ok_snap).unwrap();

    rig.stop().await;
    {
        let db = rusqlite::Connection::open(rig.root.join("state.sqlite")).unwrap();
        db.execute_batch(
            "DROP TABLE exec_usage_audit; DROP TABLE exec_usage_observations;
             DROP TABLE exec_usage_reservations; DROP TABLE run_executions;
             DROP TABLE exec_readiness; DROP TABLE exec_destination_approvals;
             DROP TABLE exec_profiles; DROP TABLE exec_connections;
             DROP TABLE exec_budget_scopes;
             UPDATE meta SET value = '6' WHERE key = 'db_schema_version';",
        )
        .unwrap();
    }
    rig.start_again_with(&[CODEX], |_| {}).await;
    assert_eq!(
        rig.client.status().await.unwrap().data.schema_version,
        apollo_core::DB_SCHEMA_VERSION
    );
    let after = rig.client.get_run(ok.run_id).await.unwrap().data;
    assert_eq!(serde_json::to_value(&after).unwrap(), before);
    assert_eq!(
        rig.client
            .get_artifact(ok.run_id, report.ref_id)
            .await
            .unwrap(),
        report_bytes
    );
    assert_eq!(
        rig.client
            .get_evidence(ok.run_id, evidence[0].ref_id)
            .await
            .unwrap(),
        evidence_bytes
    );
    let mut replayed = Vec::new();
    let mut watcher = rig.client.watch_run(ok.run_id, Some(0));
    while let Some(item) = watcher.next_item().await.unwrap() {
        if let apollo_client::WatchItem::Event(ev) = item {
            replayed.push(serde_json::to_value(&ev).unwrap());
        }
    }
    assert_eq!(
        replayed, events,
        "durable event history survives the migration"
    );
    // The migrated database accepts selected execution.
    rig.ready_cli("p1", CODEX).await;
    let snap = rig.run_to_terminal("mig.selected", "p1").await;
    assert_eq!(snap.state, RunState::Succeeded);
    assert!(receipt(&snap).is_some());
    rig.shutdown().await;
}
