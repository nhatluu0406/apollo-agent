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
        provider: Provider::Fake,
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

fn new_probe(sb: &Sandbox, approval: Approval) -> Result<Probe, Refusal> {
    Probe::new(mode(), approval, sb, Path::new(FAKE))
}

fn refusal(sb: &Sandbox, approval: Approval) -> Option<Refusal> {
    new_probe(sb, approval).err()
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
    let mut probe = new_probe(&sb, approval).unwrap();
    for name in ["version", "status", "env"] {
        let out = probe.run(name, &[]).unwrap();
        assert_eq!(out.ended, Ended::Exited(Some(0)));
        assert!(out.tree_cleared);
        if name == "env" {
            let text = String::from_utf8(out.stdout).unwrap();
            let vars: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).collect();
            assert!(!text.contains("SYNTHETIC-HOST-SECRET"));
            let root = sb.root.display().to_string().to_ascii_lowercase();
            for (key, value) in &vars {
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
                // Every profile and temp location points into the disposable folder.
                if [
                    "TEMP",
                    "TMP",
                    "USERPROFILE",
                    "HOME",
                    "APPDATA",
                    "LOCALAPPDATA",
                ]
                .contains(&upper.as_str())
                {
                    assert!(
                        value.to_ascii_lowercase().starts_with(&root),
                        "{key} points outside the sandbox: {value}"
                    );
                }
            }
            assert!(vars
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("USERPROFILE")));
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
        json!(["tokens", "provider_quota", "stderr_bytes", "network"])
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

    // The sandbox copy cannot be rewritten, deleted or renamed while the probe holds it, so
    // nothing can swap the approved bytes between the hash and the launch.
    let mut probe = new_probe(&sb, stage_zero(ops())).unwrap();
    let copy = sb.root.join("bin").join("provider-cli.exe");
    assert!(std::fs::write(&copy, b"tamper").is_err());
    assert!(std::fs::remove_file(&copy).is_err());
    assert!(std::fs::rename(&copy, sb.root.join("bin").join("other.exe")).is_err());
    assert!(probe.run("version", &[]).is_ok());
    assert_eq!(calls_log(&sb).lines().collect::<Vec<_>>(), ["--version"]);
}

#[test]
fn real_account_input_is_refused_before_a_process_exists() {
    let (_dir, sb) = sandbox();
    let mut probe = new_probe(&sb, stage_zero(vec![op("status", &["status"], false)])).unwrap();

    // An environment variable the approval does not name is refused, whatever it looks like.
    for key in [
        "OPENAI_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CODEX_HOME",
        "HTTPS_PROXY",
        "SESSION_ID",
        "FOO",
    ] {
        let value = sb.home().display().to_string();
        let err = probe.run("status", &[(key, &value)]).err();
        assert!(
            matches!(err, Some(Refusal::CredentialLikeEnv(_))),
            "{key}: {err:?}"
        );
    }
    // An approved one must point inside the sandbox, with no `..` and no secret.
    let profile = std::env::var("USERPROFILE").unwrap();
    let home = sb.home().display().to_string();
    for value in [
        format!("{profile}\\.agy"),
        format!("{home}\\..\\..\\..\\.agy"),
        format!("{}\\home\\..\\..\\..\\..\\.agy", sb.root.display()),
        format!("{}/..", sb.root.display()),
        "sk-SYNTHETIC-LEAK-0001".to_string(),
    ] {
        let err = probe.run("status", &[("AGY_HOME", &value)]).err();
        assert!(
            matches!(
                err,
                Some(Refusal::PathOutsideSandbox(_) | Refusal::CredentialLikeEnv(_))
            ),
            "{value}: {err:?}"
        );
    }
    let secret_inside = format!("{home}\\sk-live-0000000000001");
    assert!(matches!(
        probe.run("status", &[("AGY_HOME", &secret_inside)]).err(),
        Some(Refusal::CredentialLikeEnv(_))
    ));
    assert_eq!(calls_log(&sb), "");
    let inside = sb.home().join("agy").display().to_string();
    assert!(probe.run("status", &[("AGY_HOME", &inside)]).is_ok());

    // An approval cannot name a secret, a reserved or a non-path variable.
    for name in [
        "OPENAI_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "HTTPS_PROXY",
        "PATH",
        "USERPROFILE",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "AGY_MODE",
        "AUTH_HOME",
        "TOKEN_DIR",
        "SESSION_CONFIG_DIR",
    ] {
        let mut approval = stage_zero(vec![op("status", &["status"], false)]);
        approval.extra_env = vec![name.to_string()];
        assert!(
            matches!(refusal(&sb, approval), Some(Refusal::CredentialLikeEnv(_))),
            "{name}"
        );
    }

    // Input: no marker, an account, tokens of several vendors, a real profile path in any
    // spelling, and a size past the bound.
    let with_stdin = |body: Vec<u8>| {
        let mut o = op("turn", &["turn"], false);
        o.stdin = Some(body);
        stage_zero(vec![o])
    };
    let user = profile.rsplit('\\').next().unwrap().to_string();
    let escaped = profile.replace('\\', "\\\\");
    for bad in [
        b"Compare the two notes.".to_vec(),
        synthetic("write to person@example.test"),
        synthetic("token sk-live-0000000000001"),
        synthetic("token ya29.a0AfH6SMBxxxxxxxxxxxxxxxxxxxx"),
        synthetic("key AIzaSyA-xxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
        synthetic("key AKIAIOSFODNN7EXAMPLE"),
        synthetic("token ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
        synthetic("Authorization: Bearer\tabc"),
        synthetic("-----BEGIN EC PRIVATE KEY-----"),
        synthetic(&format!("hash {}", "ab".repeat(32))),
        synthetic(&format!("read {profile}\\Documents")),
        synthetic(&format!("{{\"home\":\"{escaped}\\\\.agy\"}}")),
        synthetic("read ~/.codex"),
        synthetic("read C:\\Users\\NHATLU~1\\Documents"),
        synthetic("read %USERPROFILE%\\Documents"),
        synthetic(&format!("read C:\\Users\\{user}\\Documents")),
        synthetic(&format!("read {}\\..\\..\\.codex", sb.root.display())),
        synthetic(&format!(
            "read {}\\home\\..\\..\\..\\Documents\\x",
            sb.root.display()
        )),
        synthetic(&format!(
            "read {}\\.\\..\\..\\Documents\\x",
            sb.root.display()
        )),
        synthetic("token eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0"),
        synthetic("token 1//0gAbCdEfGhIjKlMnOpQrStUvWxYz"),
        synthetic("Contact person@example.com."),
        synthetic("Email person@example.com?"),
        synthetic("Account person@example.com:"),
        synthetic("Alert person@example.com!"),
    ] {
        let err = refusal(&sb, with_stdin(bad.clone()));
        assert!(
            matches!(
                err,
                Some(Refusal::InputNotSynthetic | Refusal::RealProfileReference(_))
            ),
            "{:?}: {err:?}",
            String::from_utf8_lossy(&bad)
        );
    }
    assert_eq!(
        refusal(&sb, with_stdin(synthetic(&"a".repeat(5000)))),
        Some(Refusal::InputTooLarge)
    );
    // Plain synthetic text, tool-like words and Apollo's own labeled source digests pass.
    for good in [
        "Compare the two notes. task-1 risk-level --ask-for-approval keyJson codex-cli@0.117.0",
        &format!("Source 1 (id, sha256={})", "ab".repeat(32)),
    ] {
        // A second probe cannot share the first one's pinned image, so it gets its own folder.
        let (_d2, sb2) = sandbox();
        assert_eq!(refusal(&sb2, with_stdin(synthetic(good))), None, "{good}");
    }

    // A command that names the real profile, in several spellings.
    for arg in [
        profile.clone(),
        profile.replace('\\', "\\\\"),
        format!("{}\\..\\..\\.codex", sb.root.display()),
    ] {
        let err = refusal(
            &sb,
            stage_zero(vec![op("status", &["status", "--home", &arg], false)]),
        );
        assert!(
            matches!(err, Some(Refusal::RealProfileReference(_))),
            "{arg}: {err:?}"
        );
    }

    // The same secrets and traversals in a command and in an approved variable's value.
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijk";
    let (_d3, sb3) = sandbox();
    for arg in [
        jwt.to_string(),
        "1//0gAbCdEfGhIjKlMnOpQrStUvWxYz".to_string(),
        format!("{}\\home\\..\\..\\..\\Documents\\s.txt", sb3.root.display()),
        format!("{}\\.\\..\\..\\Documents\\s.txt", sb3.root.display()),
    ] {
        let err = refusal(
            &sb3,
            stage_zero(vec![op("status", &["status", "--x", &arg], false)]),
        );
        assert!(
            matches!(
                err,
                Some(Refusal::CredentialLikeEnv(_) | Refusal::RealProfileReference(_))
            ),
            "{arg}: {err:?}"
        );
    }
    let in_sandbox_secret = format!("{home}\\{jwt}");
    assert!(matches!(
        probe
            .run("status", &[("AGY_HOME", &in_sandbox_secret)])
            .err(),
        Some(Refusal::CredentialLikeEnv(_))
    ));
    let in_sandbox_refresh = format!("{home}\\1//0gAbCdEfGhIjKlMnOpQrStUvWxYz");
    assert!(matches!(
        probe
            .run("status", &[("AGY_HOME", &in_sandbox_refresh)])
            .err(),
        Some(Refusal::CredentialLikeEnv(_))
    ));

    // A command the approval does not list, and a real provider's zero-turn allowlist.
    assert_eq!(
        probe.run("login", &[]).err(),
        Some(Refusal::OperationNotApproved("login".to_string()))
    );
    for (provider, argv) in [
        (Provider::Codex, vec!["exec", "--json"]),
        (Provider::Codex, vec!["login", "status", "--extra"]),
        (Provider::Agy, vec!["-p", "hello"]),
        (Provider::Claude, vec!["-p", "hello"]),
    ] {
        let mut approval = stage_zero(vec![op("probe", &argv, false)]);
        approval.provider = provider;
        assert!(
            matches!(
                refusal(&sb, approval),
                Some(Refusal::OperationNotApproved(_))
            ),
            "{provider:?} {argv:?}"
        );
    }
    for (provider, argv) in [
        (Provider::Codex, vec!["login", "status"]),
        (Provider::Agy, vec!["login", "--status"]),
        (Provider::Claude, vec!["auth", "status", "--json"]),
    ] {
        let mut approval = stage_zero(vec![op("probe", &argv, false)]);
        approval.provider = provider;
        let (_d2, sb2) = sandbox();
        assert_eq!(refusal(&sb2, approval), None, "{provider:?} {argv:?}");
    }
    assert_eq!(calls_log(&sb).lines().count(), 1);
}

#[test]
fn stage_one_needs_a_pinned_model_proven_billing_and_a_stage_zero_without_turns() {
    let (_dir, sb) = sandbox();
    let five = Duration::from_secs(5);
    let one = |ops: Vec<Operation>| stage_one(ops, 1, five);

    assert_eq!(refusal(&sb, one(vec![turn_op("t1", "turn")])), None);

    let mut no_model = one(vec![turn_op("t1", "turn")]);
    no_model.model = None;
    assert_eq!(refusal(&sb, no_model), Some(Refusal::ModelNotPinned));

    let with_argv = |argv: Vec<String>| {
        let mut o = turn_op("t1", "turn");
        o.argv = argv;
        o
    };
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let overlay = overlay_off();
    let on = json!({ "useG1Credits": true }).to_string();
    let dup = "{\"useG1Credits\":true,\"useG1Credits\":false}".to_string();

    // The model: missing, doubled, another model last, `=` form, after `--`, flag-like value.
    for argv in [
        s(&["turn", "--settings", &overlay]),
        s(&[
            "turn",
            "--model",
            MODEL,
            "--model",
            "expensive",
            "--settings",
            &overlay,
        ]),
        s(&[
            "turn",
            "--model",
            "expensive",
            "--model",
            MODEL,
            "--settings",
            &overlay,
        ]),
        s(&[
            "turn",
            "--model=expensive",
            "--model",
            MODEL,
            "--settings",
            &overlay,
        ]),
        s(&[
            "turn",
            "-m=expensive",
            "--model",
            MODEL,
            "--settings",
            &overlay,
        ]),
        s(&["turn", "--settings", &overlay, "--", "--model", MODEL]),
        s(&["turn", "--prompt", "--model", "--settings", &overlay]),
        s(&[
            "turn",
            "--model",
            MODEL,
            "-mexpensive",
            "--settings",
            &overlay,
        ]),
        s(&["turn", "--prompt", "--model", MODEL, "--settings", &overlay]),
        s(&["turn", "--model", MODEL, "-p", "--settings", &overlay]),
    ] {
        assert_eq!(
            refusal(&sb, one(vec![with_argv(argv.clone())])),
            Some(Refusal::ModelNotPinned),
            "{argv:?}"
        );
    }

    // The overlay: missing, doubled, the fallback on, duplicate JSON keys, `=` form.
    for argv in [
        s(&["turn", "--model", MODEL]),
        s(&[
            "turn",
            "--model",
            MODEL,
            "--settings",
            &overlay,
            "--settings",
            &on,
        ]),
        s(&[
            "turn",
            "--model",
            MODEL,
            "--settings",
            &on,
            "--settings",
            &overlay,
        ]),
        s(&["turn", "--model", MODEL, "--settings", &on]),
        s(&["turn", "--model", MODEL, "--settings", &dup]),
        s(&[
            "turn",
            "--model",
            MODEL,
            "--settings=x",
            "--settings",
            &overlay,
        ]),
    ] {
        let err = refusal(&sb, one(vec![with_argv(argv.clone())]));
        assert!(
            matches!(
                err,
                Some(Refusal::BillingUnproven | Refusal::ModelNotPinned)
            ),
            "{argv:?}: {err:?}"
        );
    }

    // No documented fallback switch (the Codex case): the provider is blocked.
    let mut codex = one(vec![turn_op("t1", "turn")]);
    codex.provider = Provider::Codex;
    codex.billing = BillingProof::Undocumented;
    assert_eq!(refusal(&sb, codex), Some(Refusal::BillingUnproven));

    // More turns listed than approved.
    assert_eq!(
        refusal(&sb, one(vec![turn_op("t1", "turn"), turn_op("t2", "turn")])),
        Some(Refusal::TurnBudgetExhausted)
    );

    // A model turn in a stage that approves none.
    assert_eq!(
        refusal(&sb, stage_zero(vec![turn_op("t1", "turn")])),
        Some(Refusal::StageHasModelTurn)
    );
}

#[test]
fn a_failed_turn_uses_its_slot_and_the_count_survives_a_new_probe() {
    let (_dir, sb) = sandbox();
    let ops = || vec![turn_op("t1", "turn"), turn_op("t2", "sleep")];
    let mut probe = new_probe(&sb, stage_one(ops(), 2, Duration::from_secs(2))).unwrap();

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

    // The token count is an observation, not a cap.
    let evidence = probe.evidence("qual-fake 1.0.0").unwrap();
    assert_eq!(evidence["calls"][0]["observed_total_tokens"], 123);
    assert_eq!(evidence["enforced"]["max_model_turns"], 2);
    drop(probe);

    // A new probe over the same disposable folder reads the same ledger.
    let mut again = new_probe(&sb, stage_one(ops(), 2, Duration::from_secs(2))).unwrap();
    assert_eq!(again.turns_started(), 2);
    assert_eq!(
        again.run("t1", &[]).err(),
        Some(Refusal::TurnBudgetExhausted)
    );
    assert_eq!(
        calls_log(&sb).lines().collect::<Vec<_>>(),
        ["turn", "sleep"]
    );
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
    let mut probe = new_probe(&sb, approval).unwrap();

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
fn an_unproven_teardown_stops_every_later_call() {
    let (_dir, sb) = sandbox();
    let mut probe = new_probe(&sb, stage_zero(vec![op("status", &["status"], false)])).unwrap();
    assert!(probe.run("status", &[]).is_ok());
    probe.simulate_unproven_teardown();
    assert_eq!(
        probe.run("status", &[]).err(),
        Some(Refusal::TeardownUnproven)
    );
    assert_eq!(calls_log(&sb).lines().count(), 1);
}

#[test]
fn nothing_the_provider_prints_reaches_the_evidence() {
    let (_dir, sb) = sandbox();
    let mut probe = new_probe(&sb, stage_zero(vec![op("leak", &["leak"], false)])).unwrap();
    let out = probe.run("leak", &[]).unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("sk-SYNTHETIC-LEAK-0001"));
    let evidence = probe.evidence("qual-fake 1.0.0").unwrap().to_string();
    for needle in ["SYNTHETIC-LEAK", "example.test", "Bearer", "stdout\":\""] {
        assert!(!evidence.contains(needle), "{needle} reached the evidence");
    }
    assert!(evidence.contains(&sha256_hex(&out.stdout)));

    // The only free text is a short plain version string.
    let profile = std::env::var("USERPROFILE").unwrap();
    for hint in [
        "signed in as person@example.test",
        "codex-cli@0.117.0",
        profile.as_str(),
        "C:\\\\Users\\\\x",
        &"a".repeat(64),
        "",
        &"v".repeat(65),
    ] {
        assert_eq!(
            probe.evidence(hint).err(),
            Some(Refusal::EvidenceNotRedacted),
            "{hint}"
        );
    }
    assert!(probe.evidence("codex-cli 0.172.0").is_ok());

    // What the scan calls secret-shaped, and what it leaves alone.
    for yes in [
        "sk-abc12345678",
        "a.b@c.example",
        "ya29.a0AfH6SMBxxxxxxxxxxxxxxxxxxxx",
        "AKIAIOSFODNN7EXAMPLE",
        "ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxx",
        "Bearer\tabc",
        &"a".repeat(41),
    ] {
        assert!(secret_like(yes), "{yes}");
    }
    for no in [
        "plain words and a digit 12345",
        "task-1 risk-level disk-io --ask-for-approval keyJson surveyJob",
        "codex-cli@0.117.0 claude@2.1.0",
        &"a".repeat(40),
    ] {
        assert!(!secret_like(no), "{no}");
    }
    assert!(!secret_like(&format!("sha256={}", "ab".repeat(32))));
    assert!(secret_like(&"ab".repeat(32)));
}

#[test]
fn a_write_into_the_disposable_home_is_a_preservation_finding() {
    let (_dir, sb) = sandbox();
    let target = sb.home().join("settings.json");
    let mut probe = new_probe(
        &sb,
        stage_zero(vec![op(
            "write",
            &["write", &target.display().to_string()],
            false,
        )]),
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

#[test]
fn a_verbatim_sandbox_path_is_handled_like_a_plain_one() {
    let (_dir, sb) = sandbox();
    let verbatim = std::fs::canonicalize(&sb.root).unwrap();
    assert!(verbatim.display().to_string().starts_with("\\\\?\\"));
    let sb2 = Sandbox::new(&verbatim);
    let mut probe = new_probe(&sb2, stage_zero(vec![op("status", &["status"], false)])).unwrap();
    let inside = verbatim.join("home").join("agy").display().to_string();
    assert!(probe.run("status", &[("AGY_HOME", &inside)]).is_ok());
    // The plain spelling of the same long path is the same place.
    let plain_home = inside.trim_start_matches("\\\\?\\").to_string();
    assert!(probe.run("status", &[("AGY_HOME", &plain_home)]).is_ok());
}

#[test]
fn a_sandbox_inside_a_provider_folder_is_refused() {
    let dir = tempfile::Builder::new()
        .prefix("qualprobe")
        .tempdir()
        .unwrap();
    for name in [".codex", ".claude", ".gemini", "agy"] {
        let root = dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let sb = Sandbox::new(&root);
        assert_eq!(
            refusal(&sb, stage_zero(vec![op("status", &["status"], false)])),
            Some(Refusal::SandboxInvalid),
            "{name}"
        );
    }
}
