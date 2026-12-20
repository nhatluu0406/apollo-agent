#![cfg(windows)]
//! X1.4b offline fixture qualification of the service-owned Claude Code adapter (`cli:claude`).
//!
//! The synthetic `apollo-claude-fixture` is copied into a per-test directory and launched on the
//! production path (`ClaudeCliAdapter`, Job Object supervision, `may_dispatch` authority) against
//! a synthetic home and managed-policy directory. The qualified-build table holds a test-only
//! entry only where a case needs one. No real Claude Code binary, account, credential, policy
//! or provider home is used.

mod cli_rig;
mod exec_support;

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, MeasurementStatus,
    ReadinessState, SignInState,
};
use apollo_core::wire::RunState;
use apollo_service::execution::claude::{
    account_fingerprint, ClaudeCliAdapter, ClaudeCliConfig, ACCOUNT_CLASS, ALLOWED_ENV_KEYS,
    BOUNDARY_REVISION, FIXED_ENV,
};
use apollo_service::execution::preservation::{
    self, Allowance, Finding, HomeSpec, Permitted, Snapshot,
};
use apollo_service::execution::{DispatchPoint, ExecutionAdapter, ProbeInput};
use cli_rig::{
    alive, assert_env_within, entry, join_late_member, plant_ancestor_sentinels, reap_child,
    reconciliation_required, wait_all_dead, Fixture, HeldJob, Rig, SYNTHETIC_CREDENTIAL,
};
use exec_support::{outcome_reason, receipt, wait_until, PROJECT};

const CLAUDE: AdapterKind = AdapterKind::CliClaude;
const PROFILE: &str = "claude";
const VERSION: &str = "2.1.348";
const ORG: &str = "fixture-org";
const EMAIL_A: &str = "fixture-a@example.invalid";
const EMAIL_B: &str = "fixture-b@example.invalid";
const CANARY: &str = "APOLLO-FIXTURE-CANARY";

type ClaudeRig = Rig<ClaudeCliAdapter>;
type Step = Box<dyn Fn(&ClaudeRig)>;

fn user_profile(base: &Path) -> PathBuf {
    base.join("user-profile")
}

fn config_dir(base: &Path) -> PathBuf {
    user_profile(base).join(".claude")
}

fn credential(base: &Path) -> PathBuf {
    config_dir(base).join(".credentials.json")
}

fn policy_dir(base: &Path) -> PathBuf {
    base.join("managed-policy")
}

fn fingerprint(email: &str) -> AccountIdentity {
    AccountIdentity::verified(account_fingerprint(ACCOUNT_CLASS, ORG, email))
}

async fn start() -> ClaudeRig {
    Rig::start(
        CLAUDE,
        env!("CARGO_BIN_EXE_apollo-claude-fixture"),
        "claude",
        None,
        |base, fixture: &Fixture| {
            std::fs::create_dir_all(config_dir(base)).unwrap();
            std::fs::create_dir_all(policy_dir(base)).unwrap();
            std::fs::write(credential(base), SYNTHETIC_CREDENTIAL).unwrap();
            std::fs::write(config_dir(base).join("settings.json"), b"{}").unwrap();
            std::fs::write(
                user_profile(base).join(".claude.json"),
                br#"{"numStartups":1,"projects":{}}"#,
            )
            .unwrap();
            std::fs::create_dir_all(user_profile(base).join("Documents")).unwrap();
            std::fs::write(
                user_profile(base).join("Documents").join("notes.txt"),
                b"mine",
            )
            .unwrap();
            ClaudeCliAdapter::new(ClaudeCliConfig {
                executable: Some(fixture.exe.clone()),
                user_profile: Some(user_profile(base)),
                config_dir: None,
                managed_policy_dir: Some(policy_dir(base)),
                policy_registry: Vec::new(),
            })
        },
    )
    .await
}

/// Approves the installed fixture image as the pin and identity wiring would, without a table
/// entry.
fn trust(rig: &ClaudeRig) {
    rig.adapter
        .set_synthetic_provenance(&rig.fixture.image_sha256());
}

/// Approves the installed fixture image and installs a test-only table entry for it.
fn table_entry(rig: &ClaudeRig, binding: Option<bool>, excluded: Option<bool>) {
    trust(rig);
    rig.table(vec![entry(
        CLAUDE,
        VERSION,
        &rig.fixture.image_sha256(),
        BOUNDARY_REVISION,
        ACCOUNT_CLASS,
        binding,
        excluded,
    )]);
}

fn qualify(rig: &ClaudeRig) {
    table_entry(rig, Some(true), Some(true));
}

async fn qualified() -> ClaudeRig {
    let rig = start().await;
    qualify(&rig);
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(
        status.capability_state,
        CapabilityState::Ready,
        "{status:?}"
    );
    assert_eq!(status.required_controls.first_unproven(CLAUDE), None);
    rig
}

fn effect(path: &Path, content: &str) -> String {
    format!("effect={}|{content}", path.display())
}

fn home_spec(rig: &ClaudeRig) -> HomeSpec {
    let profile = user_profile(&rig.base);
    HomeSpec {
        home: profile.clone(),
        credentials: vec![credential(&rig.base)],
        allowances: vec![Allowance {
            path: profile.join(".claude.json"),
            permitted: Permitted::JsonKeys(vec!["numStartups".to_string()]),
        }],
        outside: vec![policy_dir(&rig.base)],
        canary: CANARY.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Production default, success path, isolation and environment
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_production_table_starts_no_claude_child_without_provenance() {
    let rig = start().await;
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(
        status.capability_state,
        CapabilityState::CapabilityUnknown,
        "{status:?}"
    );
    assert_eq!(status.adapter_version, None);
    assert_eq!(status.account_identity, AccountIdentity::unknown());
    assert!(status
        .unknown_fields
        .iter()
        .any(|f| f == "fixture_provenance"));
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    rig.assert_rejected("claude.prod", PROFILE, "capability_unavailable")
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
async fn xf10_xf14_xf16_fixture_run_is_isolated_with_exact_env_and_argv() {
    let rig = start().await;
    plant_ancestor_sentinels(&rig.base);
    qualify(&rig);
    let spec = home_spec(&rig);
    let before = Snapshot::take(&spec);

    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.readiness_state, ReadinessState::Fresh);
    assert_eq!(status.sign_in_state, SignInState::SignedIn);
    assert_eq!(status.adapter_version.as_deref(), Some(VERSION));
    assert_eq!(status.account_identity, fingerprint(EMAIL_A));
    assert_eq!(rig.adapter.dispatch_count(), 0, "probe never dispatches");
    for mode in ["version", "auth"] {
        let probes = rig.fixture.invocations(mode);
        assert!(!probes.is_empty(), "{mode} probe ran");
        for probe in probes {
            assert!(probe.cwd.contains("apollo-claude-probe-"), "{probe:?}");
            assert_env_within(&probe, &ALLOWED_ENV_KEYS);
        }
    }

    let snap = rig.run("claude.ok", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    let run_id = snap.run_id;
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(outcome.report.is_some());
    assert!(outcome.checks.iter().all(|c| c.status == "passed"));
    let r = receipt(&snap).expect("receipt");
    assert_eq!(r.account_identity, fingerprint(EMAIL_A));
    assert_eq!(r.resolved.adapter_version.as_deref(), Some(VERSION));
    assert_eq!(
        r.controls.working_dir_isolated,
        ControlVerification::Verified
    );
    assert_eq!(r.controls.env_minimized, ControlVerification::Verified);
    assert_eq!(r.usage.measurement_status, MeasurementStatus::Reported);

    let runs = rig.fixture.run_for(run_id);
    assert_eq!(runs.len(), 1);
    let inv = &runs[0];
    let work_dir = rig.root.join("tmp").join(format!("exec-{run_id}"));
    assert_eq!(
        inv.cwd.to_ascii_lowercase(),
        work_dir.display().to_string().to_ascii_lowercase()
    );
    assert_env_within(inv, &ALLOWED_ENV_KEYS);
    for (key, _) in FIXED_ENV {
        assert!(inv.env.iter().any(|k| k == key), "{key} set");
    }
    assert!(
        !inv.env.iter().any(|k| k == "CLAUDE_CONFIG_DIR"),
        "not configured"
    );
    for flag in [
        "-p",
        "--verbose",
        "--safe-mode",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-chrome",
        "--no-session-persistence",
    ] {
        assert!(inv.args.iter().any(|a| a == flag), "{flag}");
    }
    assert_eq!(inv.flag_value("--permission-mode"), Some("dontAsk"));
    assert_eq!(inv.flag_value("--tools"), Some(""));
    assert!(
        inv.args.iter().all(|a| !a.contains("Retention")),
        "prompt not on argv"
    );
    assert!(
        inv.value("ancestor_sentinels")
            .unwrap()
            .parse::<usize>()
            .unwrap()
            >= 5
    );
    assert_eq!(inv.value("ancestor_sentinels_loaded"), Some("0"));
    assert!(rig.adapter.active_pids(run_id).is_empty());
    wait_until("per-run dir removed", || rig.per_run_dirs().is_empty()).await;
    assert!(!alive(inv.pid));

    // XF-10: missing telemetry is not a failure.
    rig.fixture.scenario("no_usage");
    let snap = rig.run("claude.no_usage", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(
        receipt(&snap).unwrap().usage.measurement_status,
        MeasurementStatus::Unknown
    );

    let after = Snapshot::take(&spec);
    let findings = preservation::verdict(
        &spec,
        &before,
        &after,
        &preservation::allowed_json_before(&spec),
        &[],
        &[],
        &Default::default(),
    );
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(rig.adapter.dispatch_count(), 2);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-01/02/03/04/05/17: rejections before any spawn
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf02_xf03_xf05_xf17_admission_rejections_spawn_nothing() {
    let rig = start().await;
    rig.put_profile(PROFILE, None).await;
    rig.assert_rejected("claude.unapproved", PROFILE, "destination_not_approved")
        .await;
    rig.approve(true).await;
    rig.assert_rejected("claude.cold", PROFILE, "readiness_unknown")
        .await;

    // XF-03 on a trusted fixture image, and the accepted-evidence fields of the entry.
    trust(&rig);
    let image = rig.fixture.image_sha256();
    for (label, version, hash, binding, excluded) in [
        ("hash", VERSION, "0".repeat(64), Some(true), Some(true)),
        ("version", "2.1.349", image.clone(), Some(true), Some(true)),
        ("no_exclusion", VERSION, image.clone(), Some(true), None),
        (
            "excluded_false",
            VERSION,
            image.clone(),
            Some(true),
            Some(false),
        ),
    ] {
        rig.table(vec![entry(
            CLAUDE,
            version,
            &hash,
            BOUNDARY_REVISION,
            ACCOUNT_CLASS,
            binding,
            excluded,
        )]);
        rig.probe(PROFILE).await;
        rig.assert_rejected(&format!("claude.{label}"), PROFILE, "control_unverified")
            .await;
    }
    rig.table(vec![entry(
        CLAUDE,
        VERSION,
        &image,
        "claude-x1.4b-r0",
        ACCOUNT_CLASS,
        Some(true),
        Some(true),
    )]);
    rig.probe(PROFILE).await;
    rig.assert_rejected("claude.revision", PROFILE, "control_unverified")
        .await;
    qualify(&rig);

    // XF-05: each managed-policy source or the policy cache present.
    let policy = policy_dir(&rig.base);
    let sources: [(&str, PathBuf); 4] = [
        ("file", policy.join("managed-settings.json")),
        ("dir", policy.join("managed-settings.d").join("10-org.json")),
        ("mcp", policy.join("managed-mcp.json")),
        ("cache", config_dir(&rig.base).join("remote-settings.json")),
    ];
    for (label, path) in &sources {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"{}").unwrap();
        rig.probe(PROFILE).await;
        rig.assert_rejected(
            &format!("claude.policy_{label}"),
            PROFILE,
            "control_unverified",
        )
        .await;
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(policy.join("managed-settings.d")).unwrap();

    // Sign-in states.
    for (auth, code) in [
        ("signed_out", "not_signed_in"),
        ("exit1", "not_signed_in"),
        ("bad_dir", "auth_status_unknown"),
        ("garbage", "auth_status_unknown"),
        ("other_method", "capability_unavailable"),
    ] {
        rig.fixture.conf(&["scenario=ok", &format!("auth={auth}")]);
        rig.probe(PROFILE).await;
        rig.assert_rejected(&format!("claude.auth_{auth}"), PROFILE, code)
            .await;
    }
    rig.fixture
        .conf(&["scenario=ok", "version=2.1.300 (apollo-claude-fixture)"]);
    rig.probe(PROFILE).await;
    rig.assert_rejected("claude.old", PROFILE, "capability_unavailable")
        .await;
    rig.fixture.scenario("ok");

    // XF-17(b): scope request cap.
    rig.probe(PROFILE).await;
    let scope = CLAUDE.cli_budget_scope().unwrap();
    rig.store()
        .exec_put_budget_scope(scope, 1, None, None, Some(0))
        .unwrap();
    rig.assert_rejected("claude.cap", PROFILE, "usage_cap_reached")
        .await;
    rig.store()
        .exec_put_budget_scope(scope, 1, None, None, None)
        .unwrap();

    let snap = rig.run("claude.repaired", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.adapter.dispatch_count(), 1);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf02_xf04b_xf05_drift_between_probe_and_gate_refuses_without_spawn() {
    let rig = qualified().await;
    let policy_file = policy_dir(&rig.base).join("managed-settings.json");
    let cases: [(&str, Step, Step); 4] = [
        (
            "credential",
            Box::new(|rig| {
                std::fs::write(credential(&rig.base), b"SYNTHETIC-FIXTURE-REFRESHED").unwrap()
            }),
            Box::new(|_| {}),
        ),
        (
            "policy",
            Box::new(move |_| std::fs::write(&policy_file, b"{}").unwrap()),
            Box::new(|rig| {
                std::fs::remove_file(policy_dir(&rig.base).join("managed-settings.json")).unwrap()
            }),
        ),
        (
            "settings",
            Box::new(|rig| {
                std::fs::write(config_dir(&rig.base).join("settings.json"), b"{\"x\":1}").unwrap()
            }),
            Box::new(|_| {}),
        ),
        (
            "revision",
            Box::new(|rig| rig.adapter.set_boundary_revision("claude-x1.4b-r2")),
            Box::new(|rig| rig.adapter.set_boundary_revision(BOUNDARY_REVISION)),
        ),
    ];
    for (label, drift, undo) in cases {
        rig.probe(PROFILE).await;
        drift(&rig);
        rig.assert_denied_before_spawn(
            &format!("claude.drift_{label}"),
            PROFILE,
            RunState::Failed,
            "readiness_stale",
        )
        .await;
        rig.barrier.clear();
        undo(&rig);
    }
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.runs().is_empty());
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf01_authority_loss_before_may_dispatch_has_zero_effects() {
    let rig = qualified().await;
    let store = rig.store();
    let caller = rig.caller();
    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |run_id| {
                let _ = store.stop_run(caller, run_id);
            });
    }
    rig.assert_denied_before_spawn(
        "claude.stop",
        PROFILE,
        RunState::Cancelled,
        "stop_requested",
    )
    .await;
    rig.barrier.clear();
    {
        let store = store.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                store
                    .exec_set_destination_approval(
                        PROJECT,
                        CLAUDE.canonical_destination(),
                        false,
                        None,
                    )
                    .unwrap();
            });
    }
    rig.assert_denied_before_spawn(
        "claude.destination",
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
                    .revoke_fixture_source(PROJECT, exec_support::NEW)
                    .unwrap();
            });
    }
    rig.assert_denied_before_spawn("claude.grant", PROFILE, RunState::Failed, "grant_revoked")
        .await;
    rig.barrier.clear();
    assert_eq!(rig.adapter.dispatch_count(), 0);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-04: account continuity and the probe-to-spawn binding
// ---------------------------------------------------------------------------------------------

fn reprobe_in_barrier(rig: &ClaudeRig, conf: Vec<String>) {
    let store = rig.store();
    let adapter = rig.adapter.clone();
    let fixture = rig.fixture.clone();
    rig.barrier
        .on(DispatchPoint::BeforeDispatchCommit, move |_| {
            let lines: Vec<&str> = conf.iter().map(String::as_str).collect();
            fixture.conf(&lines);
            let profile = store.exec_get_profile(PROFILE, None).unwrap().unwrap();
            let observation = adapter.probe(&ProbeInput {
                profile,
                credential_configured: false,
            });
            store.exec_record_probe(PROFILE, &observation).unwrap();
        });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf04_account_change_and_missing_binding_fail_closed_without_spawn() {
    let rig = qualified().await;

    // (a) X -> Y at may_dispatch.
    reprobe_in_barrier(&rig, vec!["scenario=ok".into(), format!("email={EMAIL_B}")]);
    let snap = rig
        .assert_denied_before_spawn(
            "claude.x_to_y",
            PROFILE,
            RunState::Failed,
            "execution_binding_changed",
        )
        .await;
    rig.barrier.clear();
    assert_eq!(
        receipt(&snap).unwrap().account_identity,
        fingerprint(EMAIL_A)
    );
    let err = rig
        .client
        .retry_run(snap.run_id, "claude.retry.y")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");

    // (a) X -> unknown at may_dispatch and at retry.
    rig.fixture.scenario("ok");
    rig.probe(PROFILE).await;
    reprobe_in_barrier(&rig, vec!["scenario=ok".into(), "email=none".into()]);
    let unknown = rig
        .assert_denied_before_spawn(
            "claude.x_to_unknown",
            PROFILE,
            RunState::Failed,
            "execution_binding_changed",
        )
        .await;
    rig.barrier.clear();
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.account_identity, AccountIdentity::unknown());
    let err = rig
        .client
        .retry_run(unknown.run_id, "claude.retry.unknown")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");

    // (c) fresh readiness and unchanged metadata, but no accepted binding: at admission...
    rig.fixture.scenario("ok");
    table_entry(&rig, None, Some(true));
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.account_identity, fingerprint(EMAIL_A));
    rig.assert_rejected("claude.no_binding", PROFILE, "control_unverified")
        .await;
    // ...also with a fixture account switch it is never treated as continuity...
    rig.fixture
        .conf(&["scenario=ok", &format!("email={EMAIL_B}")]);
    rig.probe(PROFILE).await;
    let err = rig
        .client
        .retry_run(snap.run_id, "claude.retry.no_binding")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "control_unverified");
    // ...and at the dispatch gate when the entry loses it after admission.
    rig.fixture.scenario("ok");
    qualify(&rig);
    rig.probe(PROFILE).await;
    {
        let adapter = rig.adapter.clone();
        let image = rig.fixture.image_sha256();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                adapter.table().replace_fixture_entries(vec![entry(
                    CLAUDE,
                    VERSION,
                    &image,
                    BOUNDARY_REVISION,
                    ACCOUNT_CLASS,
                    Some(false),
                    Some(true),
                )]);
            });
    }
    rig.assert_denied_before_spawn(
        "claude.binding_lost",
        PROFILE,
        RunState::Failed,
        "control_unverified",
    )
    .await;
    rig.barrier.clear();
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.runs().is_empty());

    // Back to X with the binding: the explicit retry runs once.
    qualify(&rig);
    rig.probe(PROFILE).await;
    let retry = rig
        .client
        .retry_run(snap.run_id, "claude.retry.x")
        .await
        .unwrap()
        .data;
    let done = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(done.state, RunState::Succeeded, "{done:?}");
    assert_eq!(
        receipt(&done).unwrap().account_identity,
        fingerprint(EMAIL_A)
    );
    assert_eq!(rig.adapter.dispatch_count(), 1);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-07/11/12/13: fail-closed outcomes
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf07_xf11_xf12_xf13_outputs_and_timeouts_fail_closed() {
    let rig = qualified().await;
    rig.ready("claude-short", Some(1_500)).await;
    for (scenario, reason) in [
        ("tool_use", "tool_call_rejected"),
        ("permission_denied", "tool_call_rejected"),
        ("mcp_servers", "tool_call_rejected"),
        ("plugins", "tool_call_rejected"),
        ("init_tools", "tool_call_rejected"),
        ("is_error_success", "provider_error"),
        ("nonzero_clean", "provider_error"),
        ("unknown_subtype", "output_invalid"),
        ("missing_output", "output_invalid"),
        ("dup_keys", "output_invalid"),
        ("no_result", "output_invalid"),
        ("two_results", "output_invalid"),
        ("trailing", "output_invalid"),
        ("non_json", "output_invalid"),
        ("overflow", "output_invalid"),
    ] {
        rig.fixture.scenario(scenario);
        let snap = rig.run(&format!("claude.{scenario}"), PROFILE).await;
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

    rig.fixture.scenario("timeout");
    let started = Instant::now();
    let snap = rig.run("claude.timeout", "claude-short").await;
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
    assert_eq!(rig.artifact_count(), 0);
    wait_until("per-run dirs removed", || rig.per_run_dirs().is_empty()).await;
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-08/09/17: Stop, uncertain teardown and concurrency
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf08_xf17_stop_kills_whole_tree_and_concurrency_is_enforced() {
    let rig = qualified().await;
    rig.fixture.scenario("grandchild");
    let adm = rig.submit("claude.stop", PROFILE).await.unwrap();
    wait_until("grandchild spawned", || {
        rig.fixture.grandchildren().len() == 1 && rig.fixture.run_for(adm.run_id).len() == 1
    })
    .await;
    let (breakaway, grandchild) = rig.fixture.grandchildren().remove(0);
    assert_eq!(breakaway, "denied", "job forbids breakaway");
    let pids = [rig.fixture.run_for(adm.run_id)[0].pid, grandchild];
    assert!(pids.iter().all(|pid| alive(*pid)));
    rig.assert_rejected("claude.concurrent", PROFILE, "concurrency_limit_reached")
        .await;
    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    wait_all_dead(&pids).await;
    assert!(rig.adapter.confirm_absent(adm.run_id));
    assert_eq!(rig.artifact_count(), 0);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf09_xf18d_unproven_teardown_holds_slot_and_skips_the_check() {
    let rig = qualified().await;
    let cache = config_dir(&rig.base).join("remote-settings.json");
    rig.fixture.conf(&["scenario=hold", &effect(&cache, "{}")]);
    let late: Arc<Mutex<Option<Child>>> = Arc::default();
    {
        let late = late.clone();
        rig.adapter
            .set_teardown_observer(Some(Arc::new(move |run_id| {
                *late.lock().unwrap() = Some(join_late_member(run_id));
            })));
    }
    let adm = rig.submit("claude.unproven", PROFILE).await.unwrap();
    wait_until("run started", || rig.fixture.run_for(adm.run_id).len() == 1).await;
    let run_pid = rig.fixture.run_for(adm.run_id)[0].pid;
    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    rig.adapter.set_teardown_observer(None);
    assert_eq!(snap.state, RunState::Interrupted, "{snap:?}");
    assert!(reconciliation_required(&snap));
    assert!(snap.outcome.as_ref().unwrap().report.is_none());
    assert!(snap
        .outcome
        .as_ref()
        .unwrap()
        .checks
        .iter()
        .all(|c| c.code != "cli_boundary_unchanged"));
    wait_all_dead(&[run_pid]).await;
    assert!(HeldJob::open(adm.run_id).is_some());
    assert_eq!(rig.slot_held(adm.run_id), 1, "slot stays held");
    rig.assert_rejected("claude.after_unproven", PROFILE, "readiness_stale")
        .await;

    let mut child = late.lock().unwrap().take().expect("observer ran");
    reap_child(&mut child).await;
    std::fs::remove_file(&cache).unwrap();
    rig.fixture.scenario("ok");
    rig.probe(PROFILE).await;
    let retry = rig
        .client
        .retry_run(adm.run_id, "claude.unproven.retry")
        .await
        .unwrap()
        .data;
    assert_eq!(rig.slot_held(adm.run_id), 0, "slot released");
    let done = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(done.state, RunState::Succeeded, "{done:?}");
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// XF-15/18: the synthetic home and boundary changes during the run
// ---------------------------------------------------------------------------------------------

async fn assert_check_failed(rig: &ClaudeRig, key: &str) {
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
async fn xf18_boundary_changes_during_the_run_fail_in_verifying() {
    let rig = qualified().await;
    let cache = config_dir(&rig.base).join("remote-settings.json");
    let policy = policy_dir(&rig.base).join("managed-settings.json");

    // (a) the policy cache appears, a policy source appears, credential metadata changes.
    for (label, path, undo) in [
        ("cache", cache.clone(), true),
        ("policy", policy.clone(), true),
        ("credential", credential(&rig.base), false),
    ] {
        rig.fixture.conf(&["scenario=ok", &effect(&path, "{}")]);
        assert_check_failed(&rig, &format!("claude.{label}")).await;
        if undo {
            std::fs::remove_file(&path).unwrap();
        }
        rig.fixture.scenario("ok");
        rig.probe(PROFILE).await;
    }

    // (b) Stop wins.
    rig.fixture.conf(&["scenario=hold", &effect(&cache, "{}")]);
    let adm = rig.submit("claude.stop_wins", PROFILE).await.unwrap();
    wait_until("run started", || rig.fixture.run_for(adm.run_id).len() == 1).await;
    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    rig.assert_rejected("claude.stop_wins.next", PROFILE, "readiness_stale")
        .await;
    std::fs::remove_file(&cache).unwrap();
    rig.fixture.scenario("ok");
    rig.probe(PROFILE).await;

    // (c) grant revoked after the run, before verifying.
    rig.fixture.conf(&["scenario=ok", &effect(&cache, "{}")]);
    {
        let store = rig.store();
        rig.barrier.on(DispatchPoint::AfterUsageObserved, move |_| {
            store
                .revoke_fixture_source(PROJECT, exec_support::OLD)
                .unwrap();
        });
    }
    let snap = rig.run("claude.revoked", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Failed);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("grant_revoked"));
    rig.store()
        .register_fixture_source(PROJECT, exec_support::OLD, Some("old.md"))
        .unwrap();
    rig.assert_rejected("claude.revoked.next", PROFILE, "readiness_stale")
        .await;
    assert_eq!(rig.artifact_count(), 0);
    rig.shutdown().await;
}

/// Runs the fixture with `effects` and judges the synthetic home before and after.
async fn judge(rig: &ClaudeRig, spec: &HomeSpec, key: &str, effects: Vec<String>) -> Vec<Finding> {
    let before = Snapshot::take(spec);
    let allowed_before = preservation::allowed_json_before(spec);
    let mut conf = vec!["scenario=ok".to_string()];
    conf.extend(effects);
    let lines: Vec<&str> = conf.iter().map(String::as_str).collect();
    rig.fixture.conf(&lines);
    let snap = rig.run(key, PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{key}: {snap:?}");
    let after = Snapshot::take(spec);
    preservation::verdict(
        spec,
        &before,
        &after,
        &allowed_before,
        &[],
        &rig.fixture.writes_for(snap.run_id),
        &rig.fixture.run_pids(snap.run_id),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf15_preservation_harness_judges_the_synthetic_home() {
    let rig = qualified().await;
    let spec = home_spec(&rig);
    let profile = user_profile(&rig.base);
    let allowed = profile.join(".claude.json");
    let preserved = profile.join("Documents").join("notes.txt");

    let judge = |key: &'static str, effects: Vec<String>| judge(&rig, &spec, key, effects);

    // (b) an allowed file changed as permitted passes.
    let findings = judge(
        "claude.allowed",
        vec![effect(&allowed, r#"{"numStartups":2,"projects":{}}"#)],
    )
    .await;
    assert!(findings.is_empty(), "{findings:?}");
    // (c) the same file changed outside its permission (`projects`).
    let findings = judge(
        "claude.projects",
        vec![effect(
            &allowed,
            r#"{"numStartups":2,"projects":{"C:/x":{}}}"#,
        )],
    )
    .await;
    assert_eq!(findings, vec![Finding::AllowanceExceeded(allowed.clone())]);
    // (j) the canary retained in an allowed file.
    let findings = judge(
        "claude.canary",
        vec![effect(
            &allowed,
            &format!(r#"{{"numStartups":3,"projects":{{"C:/x":{{}}}},"tip":"{CANARY}"}}"#),
        )],
    )
    .await;
    assert!(
        findings.contains(&Finding::CanaryRetained(allowed.clone())),
        "{findings:?}"
    );
    std::fs::write(&allowed, br#"{"numStartups":1,"projects":{}}"#).unwrap();
    // (a), (k) a canary-free run writing a preserved file.
    let findings = judge("claude.preserved", vec![effect(&preserved, "changed")]).await;
    assert_eq!(findings, vec![Finding::PreservedChanged(preserved.clone())]);
    // (g) a write to a named provider location outside the home.
    let outside = policy_dir(&rig.base).join("notes").join("x.txt");
    let findings = judge("claude.outside", vec![effect(&outside, "x")]).await;
    assert_eq!(
        findings,
        vec![Finding::OutsideChanged(policy_dir(&rig.base))]
    );
    // (g) a stray write attributed to the run's tree.
    let stray = rig.base.join("stray.txt");
    let findings = judge("claude.stray", vec![effect(&stray, "x")]).await;
    assert_eq!(findings, vec![Finding::AttributedWrite(stray)]);
    // (e), (f) relocated-home classes are judged by the agy relocated home only.
    let verdict = preservation::verdict(
        &spec,
        &Snapshot::take(&spec),
        &Snapshot::take(&spec),
        &Default::default(),
        &[
            (
                "runtime/x".to_string(),
                apollo_service::execution::cli_boundary::HomeClass::Scratch,
            ),
            (
                "conversations/c.json".to_string(),
                apollo_service::execution::cli_boundary::HomeClass::Forbidden,
            ),
            (
                "notes.txt".to_string(),
                apollo_service::execution::cli_boundary::HomeClass::Unnamed,
            ),
        ],
        &[],
        &Default::default(),
    );
    assert_eq!(
        verdict,
        vec![
            Finding::RelocatedForbidden("conversations/c.json".to_string()),
            Finding::RelocatedUnnamed("notes.txt".to_string()),
        ]
    );
    rig.shutdown().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf18_verifying_stop_beats_boundary_failure_atomically() {
    let rig = qualified().await;
    let settings = config_dir(&rig.base).join("settings.json");
    rig.fixture.conf(&["scenario=ok"]);
    let store = rig.store();
    let caller = rig.caller();
    let flip = settings.clone();
    rig.barrier
        .on(DispatchPoint::AfterVerifyingEntered, move |run_id| {
            std::fs::write(&flip, br#"{"autoContinueAtUsageLimit":true}"#).unwrap();
            let _ = store.stop_run(caller, run_id);
        });
    let snap = rig.run("claude.verify.stop", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    assert!(snap
        .outcome
        .as_ref()
        .map(|o| o.checks.iter().all(|c| c.code != "cli_boundary_unchanged"))
        .unwrap_or(true));
    assert_eq!(rig.artifact_count(), 0);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf18_verifying_revocation_beats_boundary_failure_atomically() {
    let rig = qualified().await;
    rig.fixture.conf(&["scenario=ok"]);
    let store = rig.store();
    let cred = credential(&rig.base);
    rig.barrier
        .on(DispatchPoint::AfterVerifyingEntered, move |_| {
            std::fs::write(&cred, b"SYNTHETIC-FIXTURE-REVOKED").unwrap();
            store
                .exec_set_destination_approval(PROJECT, CLAUDE.canonical_destination(), false, None)
                .unwrap();
        });
    let snap = rig.run("claude.verify.revoked", PROFILE).await;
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
    let rig = start().await;
    qualify(&rig);
    let approved = rig.fixture.image_sha256();
    // Another repo-built image; the pin and the table entry still name the approved digest.
    std::fs::copy(env!("CARGO_BIN_EXE_apollo-agy-fixture"), &rig.fixture.exe).unwrap();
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
    rig.assert_rejected("claude.stand_in", PROFILE, "capability_unavailable")
        .await;

    // Swapped in after a trusted probe: refused at the gate before any child starts.
    std::fs::copy(
        env!("CARGO_BIN_EXE_apollo-claude-fixture"),
        &rig.fixture.exe,
    )
    .unwrap();
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.required_controls.first_unproven(CLAUDE), None);
    let probes = rig.fixture.invocation_count();
    std::fs::copy(env!("CARGO_BIN_EXE_apollo-agy-fixture"), &rig.fixture.exe).unwrap();
    rig.assert_denied_before_spawn(
        "claude.stand_in.gate",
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
    let rig = start().await;
    rig.table(vec![entry(
        CLAUDE,
        VERSION,
        &rig.fixture.image_sha256(),
        BOUNDARY_REVISION,
        ACCOUNT_CLASS,
        Some(true),
        Some(true),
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
    rig.assert_rejected("claude.unapproved", PROFILE, "capability_unavailable")
        .await;
    assert_eq!(rig.fixture.invocation_count(), 0, "no diagnostic child");

    // Provenance withdrawn after a trusted probe: the gate starts no attestation child.
    trust(&rig);
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.required_controls.first_unproven(CLAUDE), None);
    let probes = rig.fixture.invocation_count();
    assert!(probes > 0, "trusted probe ran diagnostics");
    rig.adapter.set_synthetic_provenance(&"0".repeat(64));
    rig.assert_denied_before_spawn(
        "claude.unapproved.gate",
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
    let rig = start().await;
    qualify(&rig);
    // Same image, pin, table digest and boundary metadata; only the attested identity differs.
    rig.fixture.conf(&["scenario=ok", &wrong]);
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert_eq!(status.sign_in_state, SignInState::SignedIn);
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    assert!(status.unknown_fields.iter().any(|f| f == "qualified_build"));
    rig.assert_rejected("claude.untrusted", PROFILE, "control_unverified")
        .await;

    // An attested probe does not carry over: the gate re-attests the locked image.
    rig.fixture.conf(&["scenario=ok"]);
    let status = rig.probe(PROFILE).await;
    assert_eq!(status.required_controls.first_unproven(CLAUDE), None);
    rig.fixture.conf(&["scenario=ok", &wrong]);
    rig.assert_denied_before_spawn(
        "claude.untrusted.gate",
        PROFILE,
        RunState::Failed,
        "control_unverified",
    )
    .await;
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.runs().is_empty());
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn xf_cli_subprocess_verified_comparison_and_reopen() {
    use apollo_service::execution::claude::{EXECUTABLE_ENV, FIXTURE_IDENTITY};
    use apollo_service::execution::cli_boundary::{
        CLAUDE_FIXTURE_BINDING_ENV, CLAUDE_FIXTURE_IDENTITY_ENV, CLAUDE_FIXTURE_PIN_ENV,
        CLAUDE_FIXTURE_SERVER_MANAGED_ENV,
    };
    use cli_rig::{build_apollo_cli, CliJourney, ForegroundServe};
    use std::ffi::OsStr;

    let mut rig = qualified().await;
    rig.fixture.conf(&["scenario=ok"]);
    rig.stop_service().await;
    let pin = rig.fixture.image_sha256();
    let profile_home = user_profile(&rig.base);
    let serve_exe = build_apollo_cli();
    let journey = CliJourney {
        exe: &serve_exe,
        root: &rig.root,
        profile: PROFILE,
        adapter: "cli:claude",
        display_name: "Claude Code fixture",
        destination: CLAUDE.canonical_destination(),
        version: VERSION,
        goal: "Compare policy revisions",
    };
    let pinned = [
        (EXECUTABLE_ENV, rig.fixture.exe.as_os_str()),
        ("USERPROFILE", profile_home.as_os_str()),
        (CLAUDE_FIXTURE_PIN_ENV, OsStr::new(&pin)),
        (CLAUDE_FIXTURE_BINDING_ENV, OsStr::new("1")),
        (CLAUDE_FIXTURE_SERVER_MANAGED_ENV, OsStr::new("1")),
    ];
    let serve = |env: &[(&str, &OsStr)]| {
        ForegroundServe::start(&serve_exe, &rig.root, env, &ALLOWED_ENV_KEYS)
    };

    // A digest pin without the synthetic identity is no provenance: no child at all.
    let children = rig.fixture.invocation_count();
    {
        let _serve = serve(&pinned);
        journey.assert_unqualified("claude.cli.unattested").await;
    }
    assert_eq!(rig.fixture.invocation_count(), children, "zero spawns");

    let mut attested = pinned.to_vec();
    attested.push((CLAUDE_FIXTURE_IDENTITY_ENV, OsStr::new(FIXTURE_IDENTITY)));
    let published = {
        let _serve = serve(&attested);
        journey.run_verified("claude.cli.ok").await
    };
    assert_eq!(rig.fixture.runs().len(), 1);

    let _serve = serve(&attested);
    journey.reopen(&published).await;
    assert_eq!(rig.fixture.runs().len(), 1, "reopen spawns nothing");
}
