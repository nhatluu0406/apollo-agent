#![cfg(windows)]
//! X1.3b offline fixture qualification of the service-owned Antigravity CLI adapter (`cli:agy`).
//!
//! The synthetic `apollo-agy-fixture` is copied into a per-test directory and launched on the
//! production path (`AgyCliAdapter`, Job Object supervision, `may_dispatch` authority). The
//! qualified-build table holds a test-only entry only where a case needs one. No real `agy`
//! binary, account, credential or provider home is used.

mod cli_rig;
mod exec_support;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_core::execution::{
    AdapterKind, CapabilityState, ControlVerification, MeasurementStatus, ReadinessState,
    SignInState,
};
use apollo_core::wire::RunState;
use apollo_service::execution::agy::{
    AgyCliAdapter, AgyCliConfig, ACCOUNT_CLASS, ALLOWED_ENV_KEYS, BOUNDARY_REVISION, HOME_DIR,
};
use apollo_service::execution::preservation::{self, Finding, HomeSpec, Snapshot, WriteRecord};
use apollo_service::execution::{
    register_production_adapters, AdapterRegistry, DispatchPoint, ExecutionAdapter,
};
use apollo_service::runtime::ManualClock;
use apollo_service::store::exec::ProfileInput;
use chrono::{Duration as ChronoDuration, Utc};
use cli_rig::{
    alive, assert_env_within, entry, join_late_member, plant_ancestor_sentinels, reap_child,
    reconciliation_required, wait_all_dead, Fixture, HeldJob, LateMember, Rig,
    SYNTHETIC_CREDENTIAL,
};
use exec_support::{outcome_reason, receipt, wait_until, OLD, PROJECT};

const AGY: AdapterKind = AdapterKind::CliAgy;
const PROFILE: &str = "agy";
const VERSION: &str = "1.6.1";

type AgyRig = Rig<AgyCliAdapter>;

fn user_profile(base: &std::path::Path) -> PathBuf {
    base.join("user-profile")
}

fn host_settings(base: &std::path::Path) -> PathBuf {
    user_profile(base)
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json")
}

fn credential(base: &std::path::Path) -> PathBuf {
    user_profile(base).join(".gemini").join("oauth_creds.json")
}

async fn start(clock: Option<ManualClock>) -> AgyRig {
    Rig::start(
        AGY,
        env!("CARGO_BIN_EXE_apollo-agy-fixture"),
        "agy",
        clock,
        |base, fixture: &Fixture| {
            let settings = host_settings(base);
            std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
            std::fs::write(&settings, br#"{"useG1Credits":false,"theme":"dark"}"#).unwrap();
            std::fs::write(credential(base), SYNTHETIC_CREDENTIAL).unwrap();
            AgyCliAdapter::new(AgyCliConfig {
                executable: Some(fixture.exe.clone()),
                user_profile: Some(user_profile(base)),
                credential_metadata_paths: vec![credential(base)],
            })
        },
    )
    .await
}

/// Approves the installed fixture image as the pin and identity wiring would, without a table
/// entry.
fn trust(rig: &AgyRig) {
    rig.adapter
        .set_synthetic_provenance(&rig.fixture.image_sha256());
}

/// Approves the installed fixture image and installs the test-only table entry that qualifies it.
fn qualify(rig: &AgyRig) {
    trust(rig);
    rig.table(vec![entry(
        AGY,
        VERSION,
        &rig.fixture.image_sha256(),
        BOUNDARY_REVISION,
        ACCOUNT_CLASS,
        None,
        None,
    )]);
}

async fn qualified(clock: Option<ManualClock>) -> AgyRig {
    let rig = start(clock).await;
    qualify(&rig);
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(
        status.capability_state,
        CapabilityState::Ready,
        "{status:?}"
    );
    assert_eq!(status.required_controls.first_unproven(AGY), None);
    rig
}

fn effect(path: &std::path::Path, content: &str) -> String {
    format!("effect={}|{content}", path.display())
}

fn home_spec(rig: &AgyRig) -> HomeSpec {
    let profile = user_profile(&rig.base);
    HomeSpec {
        home: profile.clone(),
        credentials: vec![credential(&rig.base)],
        allowances: Vec::new(),
        outside: vec![profile.join(".gemini").join("antigravity-cli")],
        canary: String::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Production default, success path, isolation and environment
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_production_table_starts_no_agy_child_without_provenance() {
    let mut registry = AdapterRegistry::default();
    register_production_adapters(&mut registry);
    for kind in [AdapterKind::CliCodex, AGY, AdapterKind::CliClaude] {
        assert!(registry.get(kind).is_some(), "{kind:?} registered");
    }

    let rig = start(None).await;
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(
        status.capability_state,
        CapabilityState::CapabilityUnknown,
        "{status:?}"
    );
    assert_eq!(status.adapter_version, None);
    assert!(status
        .unknown_fields
        .iter()
        .any(|f| f == "fixture_provenance"));
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    rig.assert_rejected("agy.prod", PROFILE, "control_unverified")
        .await;
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert_eq!(
        rig.fixture.invocation_count(),
        0,
        "no diagnostic or run child"
    );
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf14_xf16_fixture_run_is_isolated_with_exact_env_and_argv() {
    let rig = start(None).await;
    plant_ancestor_sentinels(&rig.base);
    qualify(&rig);
    let spec = home_spec(&rig);
    let before = Snapshot::take(&spec);

    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.readiness_state, ReadinessState::Fresh);
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert_eq!(status.sign_in_state, SignInState::SignedIn);
    assert_eq!(status.adapter_version.as_deref(), Some(VERSION));
    assert_eq!(status.required_controls.first_unproven(AGY), None);
    assert_eq!(rig.adapter.dispatch_count(), 0, "probe never dispatches");
    for mode in ["version", "login"] {
        let probes = rig.fixture.invocations(mode);
        assert!(!probes.is_empty(), "{mode} probe ran");
        for probe in probes {
            assert!(probe.cwd.contains("apollo-agy-probe-"), "{probe:?}");
            assert_env_within(&probe, &ALLOWED_ENV_KEYS);
        }
    }

    // XF-15(d): the relocated home may hold only the named scratch classes.
    rig.fixture
        .conf(&["scenario=ok", "effect=~/runtime/state.lock|1"]);
    let snap = rig.run("agy.ok", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    let run_id = snap.run_id;
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(outcome.report.is_some());
    assert!(outcome.checks.iter().all(|c| c.status == "passed"));
    let r = receipt(&snap).expect("receipt");
    assert_eq!(r.resolved.adapter_version.as_deref(), Some(VERSION));
    assert_eq!(
        r.controls.working_dir_isolated,
        ControlVerification::Verified
    );
    assert_eq!(r.controls.env_minimized, ControlVerification::Verified);
    // XF-10: credit use is unobservable; the run still succeeds.
    assert_eq!(r.usage.measurement_status, MeasurementStatus::Unknown);

    let runs = rig.fixture.run_for(run_id);
    assert_eq!(runs.len(), 1);
    let inv = &runs[0];
    let work_dir = rig.root.join("tmp").join(format!("exec-{run_id}"));
    assert_eq!(
        inv.cwd.to_ascii_lowercase(),
        work_dir.display().to_string().to_ascii_lowercase()
    );
    assert_env_within(inv, &ALLOWED_ENV_KEYS);
    assert_eq!(inv.env.len(), ALLOWED_ENV_KEYS.len(), "{:?}", inv.env);
    for flag in ["-p", "--no-server", "--disable-slash-commands"] {
        assert!(inv.args.iter().any(|a| a == flag), "{flag}");
    }
    assert_eq!(inv.flag_value("--input-format"), Some("stream-json"));
    assert_eq!(inv.flag_value("--output-format"), Some("stream-json"));
    let log_file = inv.flag_value("--log-file").unwrap();
    assert!(log_file.contains(HOME_DIR), "{log_file}");
    assert!(
        inv.args.iter().all(|a| !a.contains("Retention")),
        "prompt not on argv"
    );
    assert!(inv.value("stdin_len").unwrap().parse::<usize>().unwrap() > 0);
    // XF-16: sentinels exist above the per-run directory, yet none reached the child.
    assert!(
        inv.value("ancestor_sentinels")
            .unwrap()
            .parse::<usize>()
            .unwrap()
            >= 5
    );
    assert_eq!(inv.value("ancestor_sentinels_loaded"), Some("0"));

    assert_eq!(rig.adapter.dispatch_count(), 1);
    assert!(rig.adapter.active_pids(run_id).is_empty());
    wait_until("per-run dir removed", || rig.per_run_dirs().is_empty()).await;
    assert!(!alive(inv.pid));

    // The host home and its credential metadata are untouched.
    // Writes into the relocated home under the per-run directory belong to the run.
    let per_run = work_dir.display().to_string().to_ascii_lowercase();
    let host_writes: Vec<WriteRecord> = rig
        .fixture
        .writes_for(run_id)
        .into_iter()
        .filter(|w| {
            !w.path
                .display()
                .to_string()
                .to_ascii_lowercase()
                .starts_with(&per_run)
        })
        .collect();
    let after = Snapshot::take(&spec);
    let findings = preservation::verdict(
        &spec,
        &before,
        &after,
        &Default::default(),
        &[],
        &host_writes,
        &rig.fixture.run_pids(run_id),
    );
    assert!(findings.is_empty(), "{findings:?}");
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-01/02/03/06/17: rejections before any spawn
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf02_xf03_xf06_xf17_admission_rejections_spawn_nothing() {
    let clock = ManualClock::new(Utc::now());
    let rig = start(Some(clock.clone())).await;
    rig.put_profile(PROFILE, None).await;

    // XF-17(a): destination unapproved.
    rig.assert_rejected("agy.unapproved", PROFILE, "destination_not_approved")
        .await;
    rig.approve(true).await;

    // XF-02: never probed.
    rig.assert_rejected("agy.cold", PROFILE, "readiness_unknown")
        .await;

    // XF-03: a trusted fixture image with no entry; entries for another hash, version or
    // boundary revision.
    trust(&rig);
    rig.probe(PROFILE).await;
    rig.assert_rejected("agy.no_entry", PROFILE, "control_unverified")
        .await;
    let image = rig.fixture.image_sha256();
    for (label, version, hash, revision) in [
        ("hash", VERSION, "0".repeat(64), BOUNDARY_REVISION),
        ("version", "1.6.2", image.clone(), BOUNDARY_REVISION),
        ("revision", VERSION, image.clone(), "agy-x1.3b-r0"),
    ] {
        rig.table(vec![entry(
            AGY,
            version,
            &hash,
            revision,
            ACCOUNT_CLASS,
            None,
            None,
        )]);
        let status = rig.probe(PROFILE).await;
        assert_eq!(
            status.required_controls.non_interactive,
            ControlVerification::Unverified,
            "{label}"
        );
        rig.assert_rejected(&format!("agy.other_{label}"), PROFILE, "control_unverified")
            .await;
    }
    qualify(&rig);

    // XF-06: sign-in status exit 2, timeout and unparseable text are unknown; a non-OAuth mode
    // is unsupported; host `useG1Credits: true` leaves the controls unverified.
    for (login, code) in [
        ("exit2", "auth_status_unknown"),
        ("garbage", "auth_status_unknown"),
        ("timeout", "auth_status_unknown"),
        ("apikey", "capability_unavailable"),
    ] {
        rig.fixture
            .conf(&["scenario=ok", &format!("login={login}")]);
        rig.probe(PROFILE).await;
        rig.assert_rejected(&format!("agy.login_{login}"), PROFILE, code)
            .await;
    }
    rig.fixture.conf(&["scenario=ok", "login=signed_out"]);
    rig.probe(PROFILE).await;
    rig.assert_rejected("agy.signed_out", PROFILE, "not_signed_in")
        .await;
    rig.fixture.scenario("ok");
    std::fs::write(host_settings(&rig.base), br#"{"useG1Credits":true}"#).unwrap();
    rig.probe(PROFILE).await;
    rig.assert_rejected("agy.g1", PROFILE, "control_unverified")
        .await;
    std::fs::write(host_settings(&rig.base), br#"{"useG1Credits":false}"#).unwrap();

    // Old version.
    rig.fixture
        .conf(&["scenario=ok", "version=1.5.9 (apollo-agy-fixture)"]);
    rig.probe(PROFILE).await;
    rig.assert_rejected("agy.old", PROFILE, "capability_unavailable")
        .await;
    rig.fixture.scenario("ok");

    // XF-17(b): scope request cap reached.
    rig.probe(PROFILE).await;
    let scope = AGY.cli_budget_scope().unwrap();
    rig.store()
        .exec_put_budget_scope(scope, 1, None, None, Some(0))
        .unwrap();
    rig.assert_rejected("agy.cap", PROFILE, "usage_cap_reached")
        .await;
    rig.store()
        .exec_put_budget_scope(scope, 1, None, None, None)
        .unwrap();

    // XF-02: expired record.
    clock.advance(ChronoDuration::minutes(16));
    rig.assert_rejected("agy.expired", PROFILE, "readiness_stale")
        .await;

    // Readiness, once refreshed, still dispatches exactly once.
    rig.probe(PROFILE).await;
    let snap = rig.run("agy.repaired", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.adapter.dispatch_count(), 1);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf02_image_settings_and_boundary_drift_refuse_at_the_gate() {
    let rig = qualified(None).await;

    // Host settings changed after the probe.
    std::fs::write(
        host_settings(&rig.base),
        br#"{"useG1Credits":false,"theme":"light"}"#,
    )
    .unwrap();
    rig.assert_denied_before_spawn("agy.settings", PROFILE, RunState::Failed, "readiness_stale")
        .await;
    rig.barrier.clear();

    // Boundary revision (overlay bundle) changed after the probe.
    rig.probe(PROFILE).await;
    rig.adapter.set_boundary_revision("agy-x1.3b-r2");
    rig.assert_denied_before_spawn("agy.revision", PROFILE, RunState::Failed, "readiness_stale")
        .await;
    rig.barrier.clear();
    rig.adapter.set_boundary_revision(BOUNDARY_REVISION);

    // Image replaced after the probe.
    rig.probe(PROFILE).await;
    let mut bytes = std::fs::read(&rig.fixture.exe).unwrap();
    bytes.extend_from_slice(b"apollo-replaced");
    std::fs::write(&rig.fixture.exe, bytes).unwrap();
    rig.assert_denied_before_spawn("agy.image", PROFILE, RunState::Failed, "readiness_stale")
        .await;
    rig.barrier.clear();
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.runs().is_empty());
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf01_authority_loss_before_may_dispatch_has_zero_effects() {
    let rig = qualified(None).await;
    let store = rig.store();
    let caller = rig.caller();

    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |run_id| {
                let _ = store.stop_run(caller, run_id);
            });
    }
    rig.assert_denied_before_spawn("agy.stop", PROFILE, RunState::Cancelled, "stop_requested")
        .await;
    rig.barrier.clear();

    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                store
                    .exec_set_destination_approval(
                        PROJECT,
                        AGY.canonical_destination(),
                        false,
                        None,
                    )
                    .unwrap();
            });
    }
    rig.assert_denied_before_spawn(
        "agy.destination",
        PROFILE,
        RunState::Failed,
        "destination_not_approved",
    )
    .await;
    rig.barrier.clear();
    rig.approve(true).await;

    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                store
                    .exec_put_profile(&ProfileInput {
                        enabled: false,
                        ..ProfileInput::new(PROFILE, AGY)
                    })
                    .unwrap();
            });
    }
    rig.assert_denied_before_spawn(
        "agy.disabled",
        PROFILE,
        RunState::Failed,
        "profile_disabled",
    )
    .await;
    rig.barrier.clear();

    rig.ready(PROFILE, None).await;
    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                store.revoke_fixture_source(PROJECT, OLD).unwrap();
            });
    }
    rig.assert_denied_before_spawn("agy.grant", PROFILE, RunState::Failed, "grant_revoked")
        .await;
    rig.barrier.clear();
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.runs().is_empty());
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-07/11/13: fail-closed outcomes
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf07_xf11_xf13_outputs_and_timeouts_fail_closed() {
    let rig = qualified(None).await;
    rig.ready("agy-short", Some(1_500)).await;
    for (scenario, reason) in [
        ("tool_step", "tool_call_rejected"),
        ("soft_deny", "tool_call_rejected"),
        ("subagent", "tool_call_rejected"),
        ("error_status", "provider_error"),
        ("invalid_status", "provider_error"),
        ("nonzero", "provider_error"),
        ("other_status", "output_invalid"),
        ("missing_output", "output_invalid"),
        ("bad_output", "output_invalid"),
        ("dup_keys", "output_invalid"),
        ("no_result", "output_invalid"),
        ("two_results", "output_invalid"),
        ("trailing", "output_invalid"),
        ("non_json", "output_invalid"),
        ("overflow", "output_invalid"),
    ] {
        rig.fixture.scenario(scenario);
        let snap = rig.run(&format!("agy.{scenario}"), PROFILE).await;
        assert_eq!(snap.state, RunState::Failed, "{scenario}: {snap:?}");
        assert_eq!(outcome_reason(&snap).as_deref(), Some(reason), "{scenario}");
        assert!(snap.outcome.as_ref().unwrap().report.is_none());
        let pids: Vec<u32> = rig
            .fixture
            .run_for(snap.run_id)
            .iter()
            .map(|i| i.pid)
            .collect();
        assert_eq!(pids.len(), 1, "{scenario}");
        wait_all_dead(&pids).await;
        assert!(rig.adapter.confirm_absent(snap.run_id), "{scenario}");
    }

    // XF-07: a fixture ignoring its own print timeout ends at Apollo's deadline.
    rig.fixture.scenario("timeout");
    let started = Instant::now();
    let snap = rig.run("agy.timeout", "agy-short").await;
    assert_eq!(snap.state, RunState::Failed, "{snap:?}");
    assert_eq!(outcome_reason(&snap).as_deref(), Some("execution_timeout"));
    assert!(started.elapsed() < Duration::from_secs(20));
    let pids: Vec<u32> = rig
        .fixture
        .run_for(snap.run_id)
        .iter()
        .map(|i| i.pid)
        .collect();
    wait_all_dead(&pids).await;
    assert_eq!(rig.artifact_count(), 0, "no failed run publishes a report");
    wait_until("per-run dirs removed", || rig.per_run_dirs().is_empty()).await;
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-08/09/17: Stop, uncertain teardown and concurrency
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf08_xf17_stop_kills_whole_tree_and_concurrency_is_enforced() {
    let rig = qualified(None).await;
    rig.fixture.scenario("grandchild");
    let adm = rig.submit("agy.stop", PROFILE).await.unwrap();
    wait_until("grandchild spawned", || {
        rig.fixture.grandchildren().len() == 1 && rig.fixture.run_for(adm.run_id).len() == 1
    })
    .await;
    let (breakaway, grandchild) = rig.fixture.grandchildren().remove(0);
    assert_eq!(breakaway, "denied", "job forbids breakaway");
    let pids = [rig.fixture.run_for(adm.run_id)[0].pid, grandchild];
    assert!(pids.iter().all(|pid| alive(*pid)));
    assert!(rig.adapter.active_pids(adm.run_id).contains(&pids[0]));

    // XF-17(c): the scope's single slot is taken.
    rig.assert_rejected("agy.concurrent", PROFILE, "concurrency_limit_reached")
        .await;

    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    wait_all_dead(&pids).await;
    assert!(rig.adapter.confirm_absent(adm.run_id));
    assert_eq!(rig.artifact_count(), 0);
    wait_until("per-run dir removed", || rig.per_run_dirs().is_empty()).await;
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf09_xf18d_unproven_teardown_holds_slot_and_skips_the_check() {
    let rig = qualified(None).await;
    // XF-18(d): the boundary also changes during the run.
    let settings = host_settings(&rig.base);
    rig.fixture.conf(&[
        "scenario=hold",
        &effect(&settings, r#"{"useG1Credits":true}"#),
    ]);
    let late: Arc<Mutex<Option<Result<LateMember, String>>>> = Arc::default();
    {
        let late = late.clone();
        rig.adapter
            .set_teardown_observer(Some(Arc::new(move |run_id| {
                *late.lock().unwrap() = Some(join_late_member(run_id));
            })));
    }
    let adm = rig.submit("agy.unproven", PROFILE).await.unwrap();
    wait_until("run started", || rig.fixture.run_for(adm.run_id).len() == 1).await;
    let run_pid = rig.fixture.run_for(adm.run_id)[0].pid;
    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    rig.adapter.set_teardown_observer(None);
    // The join result comes first: a failed join reports its Win32 error instead of a state mismatch.
    let mut child = late
        .lock()
        .unwrap()
        .take()
        .expect("observer ran")
        .expect("late member joined the run job");
    assert_eq!(snap.state, RunState::Interrupted, "{snap:?}");
    assert!(reconciliation_required(&snap));
    assert!(snap.outcome.as_ref().unwrap().report.is_none());
    assert!(
        snap.outcome
            .as_ref()
            .unwrap()
            .checks
            .iter()
            .all(|c| c.code != "cli_boundary_unchanged"),
        "check not run"
    );
    wait_all_dead(&[run_pid]).await;
    assert!(HeldJob::open(adm.run_id).is_some());
    assert!(!rig.adapter.confirm_unresolved_absent(adm.run_id));
    assert_eq!(rig.slot_held(adm.run_id), 1, "slot stays held");
    rig.assert_rejected("agy.after_unproven", PROFILE, "readiness_stale")
        .await;

    // Absence proven and boundary restored: the explicit retry reconciles and runs once.
    reap_child(&mut child).await;
    std::fs::write(&settings, br#"{"useG1Credits":false,"theme":"dark"}"#).unwrap();
    rig.fixture.scenario("ok");
    rig.probe(PROFILE).await;
    let retry = rig
        .client
        .retry_run(adm.run_id, "agy.unproven.retry")
        .await
        .unwrap()
        .data;
    assert_eq!(rig.slot_held(adm.run_id), 0, "slot released");
    let done = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(done.state, RunState::Succeeded, "{done:?}");
    assert_eq!(rig.adapter.dispatch_count(), 2);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-15/18: boundary and relocated-home changes during the run
// ---------------------------------------------------------------------------------------------

async fn assert_check_failed(rig: &AgyRig, key: &str) {
    let snap = rig.run(key, PROFILE).await;
    assert_eq!(snap.state, RunState::Failed, "{key}: {snap:?}");
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("check_failed"),
        "{key}"
    );
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(outcome.report.is_none(), "{key}");
    let check = outcome
        .checks
        .iter()
        .find(|c| c.code == "cli_boundary_unchanged")
        .expect("boundary check");
    assert_eq!(check.status, "failed");
    assert!(check.evidence.is_empty(), "redacted evidence");
    rig.assert_rejected(&format!("{key}.next"), PROFILE, "readiness_stale")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf15_xf18_boundary_changes_during_the_run_fail_in_verifying() {
    let rig = qualified(None).await;
    let settings = host_settings(&rig.base);
    let restore = |rig: &AgyRig| {
        std::fs::write(&settings, br#"{"useG1Credits":false,"theme":"dark"}"#).unwrap();
        rig.fixture.scenario("ok");
    };

    // XF-18(a): host `useG1Credits` flips during the run.
    rig.fixture.conf(&[
        "scenario=ok",
        &effect(&settings, r#"{"useG1Credits":true}"#),
    ]);
    assert_check_failed(&rig, "agy.g1_flip").await;
    restore(&rig);
    rig.probe(PROFILE).await;

    // XF-15(e), (f): a forbidden or unnamed class in the relocated home.
    for (label, path) in [
        ("transcript", "~/conversations/c1.json"),
        ("history", "~/prompt_history.txt"),
        ("unnamed", "~/notes.txt"),
    ] {
        rig.fixture
            .conf(&["scenario=ok", &format!("effect={path}|x")]);
        assert_check_failed(&rig, &format!("agy.home_{label}")).await;
        restore(&rig);
        rig.probe(PROFILE).await;
    }

    // XF-18(b): Stop wins over the changed boundary.
    rig.fixture.conf(&[
        "scenario=hold",
        &effect(&settings, r#"{"useG1Credits":true}"#),
    ]);
    let adm = rig.submit("agy.stop_wins", PROFILE).await.unwrap();
    wait_until("run started", || rig.fixture.run_for(adm.run_id).len() == 1).await;
    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    rig.assert_rejected("agy.stop_wins.next", PROFILE, "readiness_stale")
        .await;
    restore(&rig);
    rig.probe(PROFILE).await;

    // XF-18(c): destination revoked after the run, before verifying.
    rig.fixture.conf(&[
        "scenario=ok",
        &effect(&settings, r#"{"useG1Credits":true}"#),
    ]);
    {
        let store = rig.store();
        rig.barrier.on(DispatchPoint::AfterUsageObserved, move |_| {
            store
                .exec_set_destination_approval(PROJECT, AGY.canonical_destination(), false, None)
                .unwrap();
        });
    }
    let snap = rig.run("agy.revoked", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Failed);
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("destination_not_approved")
    );
    rig.approve(true).await;
    rig.assert_rejected("agy.revoked.next", PROFILE, "readiness_stale")
        .await;
    assert_eq!(
        rig.artifact_count(),
        0,
        "no report from any changed boundary"
    );
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf15_preservation_harness_judges_host_home_writes() {
    let rig = qualified(None).await;
    let spec = home_spec(&rig);
    let named = spec.outside[0].join("brain").join("note.md");

    // (g) a run writes a named provider location outside the relocated home.
    let before = Snapshot::take(&spec);
    rig.fixture.conf(&["scenario=ok", &effect(&named, "x")]);
    let snap = rig.run("agy.outside", PROFILE).await;
    let after = Snapshot::take(&spec);
    let findings = preservation::verdict(
        &spec,
        &before,
        &after,
        &Default::default(),
        &[],
        &rig.fixture.writes_for(snap.run_id),
        &rig.fixture.run_pids(snap.run_id),
    );
    assert!(
        findings
            .iter()
            .any(|f| matches!(f, Finding::OutsideChanged(_) | Finding::PreservedChanged(_))),
        "{findings:?}"
    );

    // (g) a write attributed to the run's tree outside every named location.
    let stray = rig.base.join("stray.txt");
    let before = Snapshot::take(&spec);
    rig.fixture.conf(&["scenario=ok", &effect(&stray, "x")]);
    let snap = rig.run("agy.stray", PROFILE).await;
    let after = Snapshot::take(&spec);
    let findings = preservation::verdict(
        &spec,
        &before,
        &after,
        &Default::default(),
        &[],
        &rig.fixture.writes_for(snap.run_id),
        &rig.fixture.run_pids(snap.run_id),
    );
    assert_eq!(findings, vec![Finding::AttributedWrite(stray.clone())]);

    // (h) an unrelated file changed by a non-run process is ignored.
    let unrelated = rig.base.join("unrelated.txt");
    std::fs::write(&unrelated, "x").unwrap();
    let writes = [WriteRecord {
        path: unrelated,
        pid: std::process::id(),
    }];
    let findings = preservation::verdict(
        &spec,
        &after,
        &Snapshot::take(&spec),
        &Default::default(),
        &[],
        &writes,
        &rig.fixture.run_pids(snap.run_id),
    );
    assert!(findings.is_empty(), "{findings:?}");

    // (i) credential metadata changed without refresh evidence.
    let before = Snapshot::take(&spec);
    std::fs::write(credential(&rig.base), b"SYNTHETIC-FIXTURE-ROTATED").unwrap();
    let findings = preservation::verdict(
        &spec,
        &before,
        &Snapshot::take(&spec),
        &Default::default(),
        &[],
        &[],
        &HashSet::new(),
    );
    assert_eq!(
        findings,
        vec![Finding::CredentialChanged(credential(&rig.base))]
    );
    rig.shutdown().await;
}
// -----------------------------------------------------------------------------------------
// XF-18: atomic verifying cutoff (Stop / revocation beat boundary failure)
// -----------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf18_verifying_stop_beats_boundary_failure_atomically() {
    let rig = qualified(None).await;
    let settings = host_settings(&rig.base);
    rig.fixture.conf(&[
        "scenario=ok",
        &effect(&settings, r#"{"useG1Credits":false}"#),
    ]);
    let store = rig.store();
    let caller = rig.caller();
    let flip = settings.clone();
    rig.barrier
        .on(DispatchPoint::AfterVerifyingEntered, move |run_id| {
            std::fs::write(&flip, br#"{"useG1Credits":true}"#).unwrap();
            let _ = store.stop_run(caller, run_id);
        });
    let snap = rig.run("agy.verify.stop", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    assert!(snap
        .outcome
        .as_ref()
        .map(|o| o.checks.iter().all(|c| c.code != "cli_boundary_unchanged"))
        .unwrap_or(true));
    assert_eq!(rig.artifact_count(), 0, "no publication on stop win");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf18_verifying_revocation_beats_boundary_failure_atomically() {
    let rig = qualified(None).await;
    let settings = host_settings(&rig.base);
    rig.fixture.conf(&[
        "scenario=ok",
        &effect(&settings, r#"{"useG1Credits":false}"#),
    ]);
    let store = rig.store();
    let flip = settings.clone();
    rig.barrier
        .on(DispatchPoint::AfterVerifyingEntered, move |_| {
            std::fs::write(&flip, br#"{"useG1Credits":true}"#).unwrap();
            store
                .exec_set_destination_approval(PROJECT, AGY.canonical_destination(), false, None)
                .unwrap();
        });
    let snap = rig.run("agy.verify.revoked", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Failed);
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("destination_not_approved")
    );
    assert!(snap
        .outcome
        .as_ref()
        .map(|o| o.checks.iter().all(|c| c.code != "cli_boundary_unchanged"))
        .unwrap_or(true));
    assert_eq!(rig.artifact_count(), 0);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_untrusted_stand_in_with_approved_pin_spawns_nothing() {
    let rig = start(None).await;
    qualify(&rig);
    let approved = rig.fixture.image_sha256();
    // Another repo-built image; the pin and the table entry still name the approved digest.
    std::fs::copy(
        env!("CARGO_BIN_EXE_apollo-claude-fixture"),
        &rig.fixture.exe,
    )
    .unwrap();
    assert_ne!(rig.fixture.image_sha256(), approved);
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(
        status.capability_state,
        CapabilityState::CapabilityUnknown,
        "{status:?}"
    );
    assert!(status
        .unknown_fields
        .iter()
        .any(|f| f == "fixture_provenance"));
    rig.assert_rejected("agy.stand_in", PROFILE, "control_unverified")
        .await;

    // Swapped in after a trusted probe: refused at the gate before any child starts.
    std::fs::copy(env!("CARGO_BIN_EXE_apollo-agy-fixture"), &rig.fixture.exe).unwrap();
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.required_controls.first_unproven(AGY), None);
    let probes = rig.fixture.invocation_count();
    std::fs::copy(
        env!("CARGO_BIN_EXE_apollo-claude-fixture"),
        &rig.fixture.exe,
    )
    .unwrap();
    rig.assert_denied_before_spawn(
        "agy.stand_in.gate",
        PROFILE,
        RunState::Failed,
        "readiness_stale",
    )
    .await;
    assert_eq!(rig.fixture.invocation_count(), probes, "no stand-in child");
    assert_eq!(rig.adapter.dispatch_count(), 0);
    rig.shutdown().await;
}

/// §4.3.7 "0 spawns": a table entry for the installed image without synthetic-fixture provenance
/// starts no diagnostic or work child, at the probe or at the gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_unapproved_synthetic_image_zero_diagnostic_and_work_children() {
    let rig = start(None).await;
    rig.table(vec![entry(
        AGY,
        VERSION,
        &rig.fixture.image_sha256(),
        BOUNDARY_REVISION,
        ACCOUNT_CLASS,
        None,
        None,
    )]);
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(
        status.capability_state,
        CapabilityState::CapabilityUnknown,
        "{status:?}"
    );
    assert!(status
        .unknown_fields
        .iter()
        .any(|f| f == "fixture_provenance"));
    rig.assert_rejected("agy.unapproved", PROFILE, "control_unverified")
        .await;
    assert_eq!(rig.fixture.invocation_count(), 0, "no diagnostic child");

    // Provenance withdrawn after a trusted probe: the gate starts no attestation child.
    trust(&rig);
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.required_controls.first_unproven(AGY), None);
    let probes = rig.fixture.invocation_count();
    assert!(probes > 0, "trusted probe ran diagnostics");
    rig.adapter.set_synthetic_provenance(&"0".repeat(64));
    rig.assert_denied_before_spawn(
        "agy.unapproved.gate",
        PROFILE,
        RunState::Failed,
        "control_unverified",
    )
    .await;
    assert_eq!(rig.fixture.invocation_count(), probes, "no gate child");
    assert_eq!(rig.adapter.dispatch_count(), 0);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_inconsistent_attestation_after_provenance_spawns_no_run() {
    let wrong = format!("fixture_identity={}", "0".repeat(64));
    let rig = start(None).await;
    qualify(&rig);
    // Same image, pin, table digest and boundary metadata; only the attested identity differs.
    rig.fixture.conf(&["scenario=ok", &wrong]);
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    assert!(status.unknown_fields.iter().any(|f| f == "qualified_build"));
    rig.assert_rejected("agy.untrusted", PROFILE, "control_unverified")
        .await;

    // An attested probe does not carry over: the gate re-attests the locked image.
    rig.fixture.conf(&["scenario=ok"]);
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.required_controls.first_unproven(AGY), None);
    rig.fixture.conf(&["scenario=ok", &wrong]);
    rig.assert_denied_before_spawn(
        "agy.untrusted.gate",
        PROFILE,
        RunState::Failed,
        "control_unverified",
    )
    .await;
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.runs().is_empty());
    rig.shutdown().await;
}

// -----------------------------------------------------------------------------------------
// X1.3b — real Apollo CLI subprocess against test-owned fixture service
// -----------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_cli_subprocess_verified_comparison_and_reopen() {
    use cli_rig::{build_apollo_cli, CliJourney};

    let mut rig = start(None).await;
    rig.fixture.conf(&["scenario=ok"]);
    let root = rig.root.clone();
    let cli_exe = build_apollo_cli();
    let journey = CliJourney {
        exe: &cli_exe,
        root: &root,
        profile: PROFILE,
        adapter: "cli:agy",
        display_name: "Antigravity fixture",
        destination: AGY.canonical_destination(),
        version: VERSION,
        goal: "Compare policy revisions",
    };

    // Without fixture-harness provenance the image is unqualified (XF-03): zero diagnostic or
    // work children start.
    journey.assert_unqualified("agy.cli.unqualified").await;
    assert_eq!(rig.fixture.invocation_count(), 0, "zero spawns");

    // Register only the repo-built synthetic fixture through the test-owned harness.
    qualify(&rig);
    let published = journey.run_verified("agy.cli.ok").await;
    assert_eq!(rig.fixture.runs().len(), 1);

    // Restart the fixture service on the same persisted profile and reopen via the real CLI.
    rig.restart_service().await;
    journey.reopen(&published).await;
    assert_eq!(rig.fixture.runs().len(), 1, "reopen spawns nothing");
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// X1.5a read-only quota observation
// ---------------------------------------------------------------------------------------------

fn quota_usage(rig: &AgyRig, body: &str, extra: &[&str]) {
    std::fs::write(rig.fixture.bin.join("usage.json"), body).unwrap();
    let mut lines = vec!["scenario=ok", "usage=usage.json"];
    lines.extend_from_slice(extra);
    rig.fixture.conf(&lines);
}

async fn quota(rig: &AgyRig) -> apollo_core::quota::QuotaObservation {
    rig.client.get_profile_quota(PROFILE).await.unwrap().data
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x15_quota_read_is_bounded_redacted_and_changes_nothing() {
    use apollo_core::quota::{QuotaStatus, ResetKind};
    let rig = start(None).await;
    trust(&rig);
    let before = rig.ready(PROFILE, None).await;
    let settings = std::fs::read(host_settings(&rig.base)).unwrap();

    quota_usage(
        &rig,
        r#"{"response":"RAW-CANARY alice@example.com","num_turns":0,"command":{"data":{"groups":[
            {"name":"Gemini Models","buckets":[
              {"window":"weekly","remaining_fraction":0.003476,"reset_time":"2026-12-20T08:32:13Z"},
              {"window":"5h","remaining_fraction":1.0,"reset_time":"2026-12-19T14:08:49Z"}]},
            {"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":1.0}]}]}}}"#,
        &[],
    );
    let obs = quota(&rig).await;
    assert_eq!(obs.adapter_kind, "cli:agy");
    assert_eq!(obs.cli_version.as_deref(), Some(VERSION));
    assert_eq!(obs.status, QuotaStatus::Limited, "{obs:?}");
    assert_eq!(
        obs.groups[0].blocked_until.as_deref(),
        Some("2026-12-20T08:32:13Z")
    );
    assert_eq!(obs.groups[0].buckets[1].reset_kind, ResetKind::Projected);
    assert!(!obs.observed_at.is_empty());
    let text = serde_json::to_string(&obs).unwrap();
    assert!(
        !text.contains("RAW-CANARY") && !text.contains("alice@"),
        "{text}"
    );

    // Only `--version` and `usage --json` ran; no model turn and no host change.
    assert!(rig.fixture.runs().is_empty(), "no print-mode run");
    let usage = rig.fixture.invocations("usage");
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].args, ["usage", "--json"]);
    assert!(usage[0].violations.is_empty(), "{:?}", usage[0].violations);
    assert_eq!(std::fs::read(host_settings(&rig.base)).unwrap(), settings);
    let after = rig.store().exec_profile_status(PROFILE).unwrap();
    assert_eq!(after.capability_state, before.capability_state);
    assert_eq!(after.readiness_state, before.readiness_state);

    // Signed out, API-key sign-in and malformed output.
    quota_usage(
        &rig,
        "",
        &["usage_exit=1", "usage_stderr=Not signed in. Run agy login."],
    );
    assert_eq!(quota(&rig).await.status, QuotaStatus::SignedOut);
    quota_usage(
        &rig,
        "",
        &[
            "usage_exit=1",
            "usage_stderr=agy usage is not available with a Gemini API key AIzaSyX",
        ],
    );
    let obs = quota(&rig).await;
    assert_eq!(obs.status, QuotaStatus::ApiKey);
    assert!(!serde_json::to_string(&obs).unwrap().contains("AIzaSy"));
    quota_usage(&rig, "NOT-JSON bob@example.com", &[]);
    let obs = quota(&rig).await;
    assert_eq!(obs.status, QuotaStatus::Error);
    assert!(!serde_json::to_string(&obs).unwrap().contains("bob@"));

    // An old build ends the read after `--version`.
    rig.fixture
        .conf(&["scenario=ok", "version=1.5.21 (apollo-agy-fixture)"]);
    let obs = quota(&rig).await;
    assert_eq!(obs.status, QuotaStatus::UnsupportedVersion);
    assert_eq!(obs.cli_version.as_deref(), Some("1.5.21"));

    // A hung read is torn down at its deadline, and only its own process tree goes (O1.4).
    let mut sibling = std::process::Command::new("cmd")
        .args(["/c", "ping", "-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    rig.fixture.conf(&["scenario=ok", "usage=timeout"]);
    let started = Instant::now();
    let obs = quota(&rig).await;
    assert_eq!(obs.status, QuotaStatus::Error);
    assert_eq!(obs.reasons, ["usage_timeout"]);
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(rig.fixture.runs().is_empty());
    let survived = sibling.try_wait().unwrap().is_none();
    let _ = sibling.kill();
    let _ = sibling.wait();
    assert!(
        survived,
        "an unrelated process survives the read's teardown"
    );

    // No read admitted a task or changed readiness.
    let listed = rig.client.list_run_summaries("limit=10").await.unwrap();
    assert!(listed.data.items.is_empty(), "a quota read admits nothing");
    let after = rig.store().exec_profile_status(PROFILE).unwrap();
    assert_eq!(after.readiness_state, before.readiness_state);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x15_quota_is_unknown_without_provenance() {
    use apollo_core::quota::QuotaStatus;
    let rig = start(None).await;
    rig.put_profile(PROFILE, None).await;
    let obs = quota(&rig).await;
    assert_eq!(obs.status, QuotaStatus::Unknown);
    assert_eq!(obs.reasons, ["qualified_build"]);
    assert_eq!(
        rig.fixture.invocation_count(),
        0,
        "no child without provenance"
    );
    let err = rig.client.get_profile_quota("missing").await.unwrap_err();
    assert!(format!("{err:?}").contains("profile_not_found"), "{err:?}");
}
