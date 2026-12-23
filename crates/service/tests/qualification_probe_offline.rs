//! Offline checks of the qualification probe harness (Batch A). Only the synthetic
//! `apollo-qual-fake` runs. The tests show that the harness refuses an unapproved executable,
//! real-account input and a turn past the approved count before any process exists, that a
//! failed call still uses its slot, and that nothing from the provider reaches the evidence.

mod qual_probe;

use std::path::{Path, PathBuf};
use std::time::Duration;

use apollo_core::sources::sha256_hex;
use apollo_service::execution::cli_supervision::Ended;
use qual_probe::*;
use serde_json::json;
use tempfile::TempDir;

const FAKE: &str = env!("CARGO_BIN_EXE_apollo-qual-fake");
const MODEL: &str = "fake-light-1";

fn fake_digest() -> String {
    sha256_hex(&std::fs::read(FAKE).unwrap())
}

fn mode() -> Mode {
    Mode::Offline {
        fixture_digests: vec![fake_digest()],
    }
}

fn op(name: &'static str, argv: &[&str], model_turn: bool) -> Operation {
    Operation {
        name,
        argv: argv.iter().map(|a| a.to_string()).collect(),
        model_turn,
        stdin: None,
    }
}

fn synthetic(body: &str) -> Vec<u8> {
    format!("{SYNTHETIC_MARKER}\n{body}\n").into_bytes()
}

fn overlay_off() -> String {
    json!({ "useG1Credits": false }).to_string()
}

fn stage_zero(ops: Vec<Operation>) -> Approval {
    Approval {
        provider: Provider::Agy,
        stage: Stage::Zero,
        exe_sha256: fake_digest(),
        operations: ops,
        max_model_turns: 0,
        deadline: Duration::from_secs(10),
        max_stdout: 64 * 1024,
        max_input_bytes: 4096,
        model: None,
        billing: BillingProof::Undocumented,
        extra_env: vec!["AGY_HOME".to_string()],
    }
}

fn turn_op(name: &'static str, first: &str) -> Operation {
    let overlay = overlay_off();
    let mut o = op(
        name,
        &[first, "--model", MODEL, "--settings", &overlay],
        true,
    );
    o.stdin = Some(synthetic("Compare the two notes."));
    o
}

fn stage_one(ops: Vec<Operation>, turns: u32, deadline: Duration) -> Approval {
    Approval {
        stage: Stage::One,
        max_model_turns: turns,
        deadline,
        model: Some(MODEL.to_string()),
        billing: BillingProof::OverlayKeys(vec![("useG1Credits".to_string(), json!(false))]),
        ..stage_zero(ops)
    }
}

fn sandbox() -> (TempDir, Sandbox) {
    let dir = tempfile::Builder::new()
        .prefix("qualprobe")
        .tempdir()
        .unwrap();
    let sb = Sandbox::new(dir.path());
    (dir, sb)
}

fn calls_log(sb: &Sandbox) -> String {
    std::fs::read_to_string(sb.root.join("bin").join("calls.log")).unwrap_or_default()
}

fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 calls on a handle owned and closed within this function.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

fn system_exe() -> PathBuf {
    Path::new(&std::env::var("SystemRoot").unwrap())
        .join("System32")
        .join("hostname.exe")
}

#[test]
fn stage_zero_runs_only_the_approved_commands_in_a_cleared_environment() {
    // A host secret the child must never see.
    std::env::set_var("OPENAI_API_KEY", "SYNTHETIC-HOST-SECRET");
    let (_dir, sb) = sandbox();
    let approval = stage_zero(vec![
        op("version", &["--version"], false),
        op("status", &["status"], false),
        op("env", &["env"], false),
    ]);
    let mut probe = Probe::new(mode(), approval, &sb, Path::new(FAKE)).unwrap();
    for name in ["version", "status", "env"] {
        let out = probe.run(name, &[]).unwrap();
        assert_eq!(out.ended, Ended::Exited(Some(0)));
        assert!(out.tree_cleared);
        if name == "env" {
            let keys = String::from_utf8(out.stdout).unwrap();
            let keys: Vec<&str> = keys.lines().collect();
            assert!(!keys
                .iter()
                .any(|k| k.eq_ignore_ascii_case("OPENAI_API_KEY")));
            let home = sb.home().display().to_string();
            assert!(keys.iter().any(|k| k.eq_ignore_ascii_case("USERPROFILE")));
            assert!(home.contains("qualprobe"));
            for key in &keys {
                let upper = key.to_ascii_uppercase();
                assert!(
                    [
                        "SYSTEMROOT",
                        "SYSTEMDRIVE",
                        "WINDIR",
                        "PATH",
                        "PATHEXT",
                        "TEMP",
                        "TMP",
                        "USERPROFILE",
                        "HOME",
                        "APPDATA",
                        "LOCALAPPDATA"
                    ]
                    .contains(&upper.as_str()),
                    "unexpected child variable {key}"
                );
            }
        }
    }
    assert_eq!(
        calls_log(&sb).lines().collect::<Vec<_>>(),
        ["--version", "status", "env"]
    );
    assert!(probe.preservation_findings().is_empty());
    let evidence = probe.evidence("qual-fake 1.0.0").unwrap();
    assert_eq!(evidence["calls"].as_array().unwrap().len(), 3);
    assert_eq!(evidence["turns_started"], 0);
    assert_eq!(
        evidence["not_enforced"],
        json!(["tokens", "provider_quota"])
    );
}

#[test]
fn an_unapproved_executable_never_starts() {
    let (_dir, sb) = sandbox();
    let sys = system_exe();
    let sys_digest = sha256_hex(&std::fs::read(&sys).unwrap());
    let ops = || vec![op("version", &["--version"], false)];

    // A binary that is not the approved image.
    let err = Probe::new(mode(), stage_zero(ops()), &sb, &sys).err();
    assert_eq!(err, Some(Refusal::ExecutableNotApproved));

    // Approving a real binary's digest does not make it a fixture: offline mode refuses it.
    let mut approval = stage_zero(ops());
    approval.exe_sha256 = sys_digest;
    let err = Probe::new(mode(), approval, &sb, &sys).err();
    assert_eq!(err, Some(Refusal::NotAFixtureInOfflineMode));
    assert!(!sb.root.join("bin").join("provider-cli.exe").exists());

    // A missing file.
    let err = Probe::new(mode(), stage_zero(ops()), &sb, &sb.root.join("none.exe")).err();
    assert_eq!(err, Some(Refusal::ExecutableMissing));

    // The sandbox copy changes after approval: the next call refuses and nothing ran.
    let mut probe = Probe::new(mode(), stage_zero(ops()), &sb, Path::new(FAKE)).unwrap();
    let copy = sb.root.join("bin").join("provider-cli.exe");
    let mut bytes = std::fs::read(&copy).unwrap();
    bytes.extend_from_slice(b"tamper");
    std::fs::write(&copy, bytes).unwrap();
    assert_eq!(
        probe.run("version", &[]).err(),
        Some(Refusal::ExecutableChanged)
    );
    assert_eq!(calls_log(&sb), "");
}

#[test]
fn real_account_input_is_refused_before_a_process_exists() {
    let (_dir, sb) = sandbox();
    let mut approval = stage_zero(vec![op("status", &["status"], false)]);
    approval.operations[0].stdin = None;
    let mut probe = Probe::new(mode(), approval, &sb, Path::new(FAKE)).unwrap();

    // Credential-like and provider variables are refused unless approved, and an approved one
    // must point inside the sandbox.
    for key in [
        "OPENAI_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CODEX_HOME",
        "HTTPS_PROXY",
        "SESSION_ID",
    ] {
        let value = sb.home().display().to_string();
        let err = probe.run("status", &[(key, &value)]).err();
        assert!(
            matches!(err, Some(Refusal::CredentialLikeEnv(_))),
            "{key}: {err:?}"
        );
    }
    let profile = std::env::var("USERPROFILE").unwrap();
    let real = format!("{profile}\\.agy");
    assert!(matches!(
        probe.run("status", &[("AGY_HOME", &real)]).err(),
        Some(Refusal::PathOutsideSandbox(_))
    ));
    assert!(matches!(
        probe
            .run("status", &[("AGY_HOME", "sk-SYNTHETIC-LEAK-0001")])
            .err(),
        Some(Refusal::CredentialLikeEnv(_))
    ));
    assert_eq!(calls_log(&sb), "");
    // An approved variable inside the sandbox is accepted.
    let inside = sb.home().join("agy").display().to_string();
    assert!(probe.run("status", &[("AGY_HOME", &inside)]).is_ok());

    // Input: no marker, an account-looking string, a token, a real profile path and a size past
    // the bound.
    let with_stdin = |body: Vec<u8>| {
        let mut o = op("turn", &["turn"], false);
        o.stdin = Some(body);
        stage_zero(vec![o])
    };
    for bad in [
        b"Compare the two notes.".to_vec(),
        synthetic("write to person@example.test"),
        synthetic("token sk-live-0000"),
        synthetic(&format!("read {profile}\\Documents")),
    ] {
        let err = Probe::new(mode(), with_stdin(bad), &sb, Path::new(FAKE)).err();
        assert!(
            matches!(
                err,
                Some(Refusal::InputNotSynthetic | Refusal::RealProfileReference(_))
            ),
            "{err:?}"
        );
    }
    let err = Probe::new(
        mode(),
        with_stdin(synthetic(&"a".repeat(5000))),
        &sb,
        Path::new(FAKE),
    )
    .err();
    assert_eq!(err, Some(Refusal::InputTooLarge));

    // A command that names the real profile.
    let mut approval = stage_zero(vec![op("status", &["status", "--home", &profile], false)]);
    approval.operations[0].model_turn = false;
    let err = Probe::new(mode(), approval, &sb, Path::new(FAKE)).err();
    assert!(
        matches!(err, Some(Refusal::RealProfileReference(_))),
        "{err:?}"
    );

    // A command the approval does not list.
    assert_eq!(
        probe.run("login", &[]).err(),
        Some(Refusal::OperationNotApproved("login".to_string()))
    );
    assert_eq!(calls_log(&sb).lines().count(), 1);
}

#[test]
fn stage_one_needs_a_pinned_model_proven_billing_and_a_stage_zero_without_turns() {
    let (_dir, sb) = sandbox();
    let new = |approval: Approval| Probe::new(mode(), approval, &sb, Path::new(FAKE)).err();

    assert_eq!(
        new(stage_one(
            vec![turn_op("t1", "turn")],
            1,
            Duration::from_secs(5)
        )),
        None
    );

    let mut no_model = stage_one(vec![turn_op("t1", "turn")], 1, Duration::from_secs(5));
    no_model.model = None;
    assert_eq!(new(no_model), Some(Refusal::ModelNotPinned));

    // A turn whose command does not name the approved model.
    let mut unpinned = turn_op("t1", "turn");
    unpinned.argv = vec!["turn".into(), "--settings".into(), overlay_off()];
    assert_eq!(
        new(stage_one(vec![unpinned], 1, Duration::from_secs(5))),
        Some(Refusal::ModelNotPinned)
    );

    // No documented fallback switch (the Codex case): the provider is blocked.
    let mut codex = stage_one(vec![turn_op("t1", "turn")], 1, Duration::from_secs(5));
    codex.provider = Provider::Codex;
    codex.billing = BillingProof::Undocumented;
    assert_eq!(new(codex), Some(Refusal::BillingUnproven));

    // The overlay is missing, or sets the fallback on.
    let mut missing = turn_op("t1", "turn");
    missing.argv = vec!["turn".into(), "--model".into(), MODEL.into()];
    assert_eq!(
        new(stage_one(vec![missing], 1, Duration::from_secs(5))),
        Some(Refusal::BillingUnproven)
    );
    let mut on = turn_op("t1", "turn");
    on.argv = vec![
        "turn".into(),
        "--model".into(),
        MODEL.into(),
        "--settings".into(),
        json!({ "useG1Credits": true }).to_string(),
    ];
    assert_eq!(
        new(stage_one(vec![on], 1, Duration::from_secs(5))),
        Some(Refusal::BillingUnproven)
    );

    // More turns listed than approved.
    assert_eq!(
        new(stage_one(
            vec![turn_op("t1", "turn"), turn_op("t2", "turn")],
            1,
            Duration::from_secs(5)
        )),
        Some(Refusal::TurnBudgetExhausted)
    );

    // A model turn in a stage that approves none.
    assert_eq!(
        new(stage_zero(vec![turn_op("t1", "turn")])),
        Some(Refusal::StageHasModelTurn)
    );
}

#[test]
fn a_failed_turn_uses_its_slot_and_the_count_survives_a_new_probe() {
    let (_dir, sb) = sandbox();
    let ops = || vec![turn_op("t1", "turn"), turn_op("t2", "sleep")];
    let mut probe = Probe::new(
        mode(),
        stage_one(ops(), 2, Duration::from_secs(2)),
        &sb,
        Path::new(FAKE),
    )
    .unwrap();

    let first = probe.run("t1", &[]).unwrap();
    assert_eq!(first.ended, Ended::Exited(Some(0)));
    // The second turn hangs, hits the deadline and is killed. It still counts.
    let second = probe.run("t2", &[]).unwrap();
    assert_eq!(second.ended, Ended::TimedOut);
    assert!(second.tree_cleared);
    assert_eq!(probe.turns_started(), 2);
    assert_eq!(
        probe.run("t1", &[]).err(),
        Some(Refusal::TurnBudgetExhausted)
    );

    // A new probe over the same disposable folder reads the same ledger.
    let mut again = Probe::new(
        mode(),
        stage_one(ops(), 2, Duration::from_secs(2)),
        &sb,
        Path::new(FAKE),
    )
    .unwrap();
    assert_eq!(again.turns_started(), 2);
    assert_eq!(
        again.run("t1", &[]).err(),
        Some(Refusal::TurnBudgetExhausted)
    );
    assert_eq!(
        calls_log(&sb).lines().collect::<Vec<_>>(),
        ["turn", "sleep"]
    );

    // The token count is an observation, not a cap.
    let evidence = probe.evidence("qual-fake 1.0.0").unwrap();
    assert_eq!(evidence["calls"][0]["observed_total_tokens"], 123);
    assert_eq!(evidence["enforced"]["max_model_turns"], 2);
}

#[test]
fn the_deadline_the_output_bound_and_a_descendant_are_enforced() {
    let (_dir, sb) = sandbox();
    let mut approval = stage_zero(vec![
        op("tree", &["grandchild"], false),
        op("flood", &["flood"], false),
    ]);
    approval.deadline = Duration::from_secs(3);
    approval.max_stdout = 32 * 1024;
    let mut probe = Probe::new(mode(), approval, &sb, Path::new(FAKE)).unwrap();

    let tree = probe.run("tree", &[]).unwrap();
    assert_eq!(tree.ended, Ended::TimedOut);
    assert!(tree.tree_cleared);
    let pid: u32 = String::from_utf8_lossy(&tree.stdout)
        .trim()
        .parse()
        .expect("grandchild pid");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while alive(pid) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!alive(pid), "the descendant survived the teardown");

    let flood = probe.run("flood", &[]).unwrap();
    assert_eq!(flood.ended, Ended::OutputOverflow);
    assert!(flood.tree_cleared);
}

#[test]
fn nothing_the_provider_prints_reaches_the_evidence() {
    let (_dir, sb) = sandbox();
    let mut probe = Probe::new(
        mode(),
        stage_zero(vec![op("leak", &["leak"], false)]),
        &sb,
        Path::new(FAKE),
    )
    .unwrap();
    let out = probe.run("leak", &[]).unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("sk-SYNTHETIC-LEAK-0001"));
    let evidence = probe.evidence("qual-fake 1.0.0").unwrap().to_string();
    for needle in ["SYNTHETIC-LEAK", "example.test", "Bearer", "stdout\":\""] {
        assert!(!evidence.contains(needle), "{needle} reached the evidence");
    }
    assert!(evidence.contains(&sha256_hex(&out.stdout)));
    // Defence in depth: free text the harness is handed is scanned too.
    assert_eq!(
        probe.evidence("signed in as person@example.test").err(),
        Some(Refusal::EvidenceNotRedacted)
    );
    assert_eq!(
        probe.evidence(&std::env::var("USERPROFILE").unwrap()).err(),
        Some(Refusal::EvidenceNotRedacted)
    );
    assert!(secret_like("sk-abc") && secret_like("a.b@c.example") && secret_like(&"a".repeat(41)));
    assert!(!secret_like("plain words and a digit 12345") && !secret_like(&"a".repeat(40)));
}

#[test]
fn a_write_into_the_disposable_home_is_a_preservation_finding() {
    let (_dir, sb) = sandbox();
    let target = sb.home().join("settings.json");
    let mut probe = Probe::new(
        mode(),
        stage_zero(vec![op(
            "write",
            &["write", &target.display().to_string()],
            false,
        )]),
        &sb,
        Path::new(FAKE),
    )
    .unwrap();
    assert!(probe.preservation_findings().is_empty());
    probe.run("write", &[]).unwrap();
    assert!(!probe.preservation_findings().is_empty());
    assert!(
        probe.evidence("qual-fake 1.0.0").unwrap()["preservation_findings"]
            .as_u64()
            .unwrap()
            >= 1
    );
}
