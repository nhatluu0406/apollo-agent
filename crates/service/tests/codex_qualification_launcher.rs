#![cfg(windows)]
//! Offline proof of the test-only Codex qualification launcher (`codex_launcher`). Every case
//! starts only the synthetic `apollo-codex-fixture`; no real CLI, account or network is used.

mod codex_launcher;

use std::path::{Path, PathBuf};

use apollo_core::sources::{sha256_hex, PinnedSource};
use apollo_service::execution::codex::qualification;
use codex_launcher::{
    diff, snapshot, Approval, Launcher, LiveAuthorization, Mode, Refusal, Review, Stage,
    CX_Q1_COMMAND, LAUNCHER_MARKER, LIVE_APPROVAL_ENV,
};
use uuid::Uuid;

const NOTE_A: &str = "# Price list v1\n\nUnit price: 10\nShipping: 2\n";
const NOTE_B: &str = "# Price list v2\n\nUnit price: 12\nShipping: 2\n";
const SECRET: &str = "fixture-secret-token-value";

struct Rig {
    _dir: tempfile::TempDir,
    exe: PathBuf,
    fixture_sha: String,
    home: PathBuf,
    state: PathBuf,
    sandbox: PathBuf,
}

impl Rig {
    fn new(scenario: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("codex.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_apollo-codex-fixture"), &exe).unwrap();
        std::fs::write(
            bin.join("fixture.conf"),
            format!("scenario={scenario}\nsigned_in=true\naccount=fixture-account-a\nversion=\n"),
        )
        .unwrap();
        let home = dir.path().join("codex-home");
        std::fs::create_dir_all(home.join("rules")).unwrap();
        std::fs::write(
            home.join("auth.json"),
            format!("{{\"token\":\"{SECRET}\"}}"),
        )
        .unwrap();
        std::fs::write(home.join("config.toml"), "model = \"x\"\n").unwrap();
        std::fs::write(home.join("rules").join("a.rules"), "rule\n").unwrap();
        let fixture_sha = sha256_hex(&std::fs::read(&exe).unwrap());
        Self {
            exe,
            fixture_sha,
            home,
            state: dir.path().join("launcher-state"),
            sandbox: dir.path().join("sandbox"),
            _dir: dir,
        }
    }

    fn approval(&self, stage: Stage, commands: &[&[&str]]) -> Approval {
        Approval {
            provider: "cli:codex".into(),
            stage,
            image_sha256: self.fixture_sha.clone(),
            codex_home: self.home.clone(),
            commands: commands
                .iter()
                .map(|c| c.iter().map(|s| s.to_string()).collect())
                .collect(),
            model: None,
            max_turns: 0,
            deadline_ms: 10_000,
            max_stdout: 1 << 20,
            input_sha256: None,
            review: None,
        }
    }

    fn q1(&self, model: &str) -> (Approval, Vec<u8>) {
        let input = prompt().into_bytes();
        let mut a = self.approval(Stage::CxQ1, &[CX_Q1_COMMAND]);
        a.model = Some(model.into());
        a.max_turns = 1;
        a.input_sha256 = Some(sha256_hex(&input));
        (a, input)
    }

    fn launcher(&self, approval: &Approval) -> Result<Launcher, Refusal> {
        Launcher::open(
            &serde_json::to_vec(approval).unwrap(),
            Mode::Offline {
                fixture_sha256: self.fixture_sha.clone(),
            },
            &self.exe,
            &self.state,
            &self.sandbox,
        )
    }

    /// Fixture invocations so far (one log file per process).
    fn starts(&self) -> usize {
        std::fs::read_dir(self.exe.parent().unwrap().join("log"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| !e.file_name().to_string_lossy().starts_with("prompt-"))
                    .count()
            })
            .unwrap_or(0)
    }
}

fn source(id: &str, text: &str, order: i64) -> PinnedSource {
    PinnedSource {
        ref_id: Uuid::new_v4(),
        source_id: id.into(),
        source_order: order,
        sha256: sha256_hex(text.as_bytes()),
        media_type: "text/markdown".into(),
        bytes: text.as_bytes().to_vec(),
        file_identity: None,
    }
}

/// The production comparison prompt of the two synthetic notes.
fn prompt() -> String {
    qualification::comparison_prompt(
        "Summarize the unit price change",
        &source("price-v1", NOTE_A, 0),
        &source("price-v2", NOTE_B, 1),
    )
    .unwrap()
}

fn assert_no_provider_text(rig: &Rig, json: &str) {
    for needle in [
        SECRET,
        "fixture-account-a",
        "Unit price",
        "Logged in",
        "Run Codex non-interactively",
        "sk-fixture",
    ] {
        assert!(!json.contains(needle), "evidence carries {needle}");
    }
    assert!(
        !json.contains(&*rig.home.to_string_lossy()),
        "evidence names the home path"
    );
}

#[test]
fn cx_q0_records_version_class_and_flag_bundle_without_a_turn() {
    let rig = Rig::new("ok");
    let approval = rig.approval(
        Stage::CxQ0,
        &[&["--version"], &["login", "status"], &["exec", "--help"]],
    );
    let mut launcher = rig.launcher(&approval).unwrap();
    let version = launcher.run(0, None).unwrap();
    let login = launcher.run(1, None).unwrap();
    let help = launcher.run(2, None).unwrap();

    assert!(version
        .version
        .as_deref()
        .is_some_and(|v| v == "apollo-codex-fixture 1.0.0"));
    assert_eq!(login.account_class.as_deref(), Some("chatgpt"));
    let help = help.help.unwrap();
    assert!(help.flags_listed.values().all(|listed| *listed), "{help:?}");
    assert_eq!(
        help.flags_listed.len(),
        11,
        "every production flag but the stdin marker"
    );
    assert!(help.options_before_prompt && help.stdin_dash);
    for e in [&version, &login] {
        assert!(e.tree_cleared && e.local_policy_absent && e.turn.is_none());
        assert!(
            !e.home.finding() && !e.home.credential_metadata_changed,
            "{:?}",
            e.home
        );
        assert_eq!(e.image_sha256, rig.fixture_sha);
    }
    let all = std::fs::read_dir(&rig.state)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("evidence-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(all.matches(LAUNCHER_MARKER).count(), 3);
    assert_no_provider_text(&rig, &all);
}

#[test]
fn a_help_page_missing_a_production_flag_is_recorded() {
    let rig = Rig::new("help_without_rules");
    let approval = rig.approval(Stage::CxQ0, &[&["exec", "--help"]]);
    let help = rig
        .launcher(&approval)
        .unwrap()
        .run(0, None)
        .unwrap()
        .help
        .unwrap();
    assert_eq!(help.flags_listed.get("--ignore-rules"), Some(&false));
}

#[test]
fn approval_rules_refuse_before_any_process_starts() {
    let rig = Rig::new("ok");
    let base = rig.approval(Stage::CxQ0, &[&["--version"]]);
    let refused = |a: &Approval| rig.launcher(a).err();
    let mut a = base.clone();
    a.commands = vec![vec!["exec".into()]];
    assert_eq!(
        refused(&a),
        Some(Refusal::Approval("cx_q0")),
        "a turn in CX-Q0"
    );
    let mut a = base.clone();
    a.max_turns = 1;
    assert_eq!(refused(&a), Some(Refusal::Approval("cx_q0")));
    let mut a = base.clone();
    a.commands = vec![vec!["debug".into(), "models".into()]];
    assert_eq!(
        refused(&a),
        Some(Refusal::Approval("cx_q0")),
        "not on the list"
    );
    let mut a = base.clone();
    a.commands = vec![vec!["--version".into()], vec!["--version".into()]];
    assert_eq!(refused(&a), Some(Refusal::Approval("commands")), "a retry");
    let mut a = base.clone();
    a.provider = "cli:claude".into();
    assert_eq!(refused(&a), Some(Refusal::Approval("provider")));
    let (q1, _) = rig.q1("gpt-6-luna");
    for model in ["", "-c", "a b", "--model=x"] {
        let mut a = q1.clone();
        a.model = Some(model.into());
        assert_eq!(refused(&a), Some(Refusal::Approval("cx_q1")), "{model:?}");
    }
    let mut a = q1.clone();
    a.max_turns = 2;
    assert_eq!(
        refused(&a),
        Some(Refusal::Approval("cx_q1")),
        "one turn only"
    );
    let mut a = q1.clone();
    a.model = None;
    assert_eq!(
        refused(&a),
        Some(Refusal::Approval("cx_q1")),
        "a pinned model"
    );
    // Unknown and duplicate keys.
    let mut v = serde_json::to_value(&base).unwrap();
    v["fallback_model"] = "x".into();
    assert!(Launcher::open(
        &serde_json::to_vec(&v).unwrap(),
        Mode::Offline {
            fixture_sha256: rig.fixture_sha.clone()
        },
        &rig.exe,
        &rig.state,
        &rig.sandbox
    )
    .is_err());
    let dup = br#"{"provider":"cli:codex","provider":"cli:codex"}"#;
    assert_eq!(
        Approval::parse(dup).err(),
        Some(Refusal::Approval("not_strict_json"))
    );
    assert_eq!(rig.starts(), 0, "no process started");
}

#[test]
fn offline_mode_starts_only_the_fixture_digest_it_was_given() {
    let rig = Rig::new("ok");
    let mut approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    approval.image_sha256 = "a".repeat(64);
    assert_eq!(
        rig.launcher(&approval).unwrap().run(0, None).err(),
        Some(Refusal::Image("approval_digest"))
    );
    // An approval that names the right digest still needs offline mode to know it as the fixture.
    let approval = rig.approval(Stage::CxQ0, &[&["login", "status"]]);
    let mut launcher = Launcher::open(
        &serde_json::to_vec(&approval).unwrap(),
        Mode::Offline {
            fixture_sha256: "b".repeat(64),
        },
        &rig.exe,
        &rig.state,
        &rig.sandbox,
    )
    .unwrap();
    assert_eq!(
        launcher.run(0, None).err(),
        Some(Refusal::Image("not_fixture"))
    );
    assert_eq!(rig.starts(), 0);
}

#[test]
fn live_authorization_needs_a_pass_review_and_the_owner_value() {
    let rig = Rig::new("ok");
    let mut approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    let bytes = |a: &Approval| serde_json::to_vec(a).unwrap();
    let none = |_: &str| None;
    assert!(matches!(
        LiveAuthorization::from_lookup(&bytes(&approval), none),
        Err(Refusal::Live("no_review"))
    ));
    let unreviewed = bytes(&approval);
    approval.review = Some(Review {
        candidate: "d".repeat(40),
        verdict: "FAIL".into(),
    });
    assert!(matches!(
        LiveAuthorization::from_lookup(&bytes(&approval), none),
        Err(Refusal::Live("review"))
    ));
    approval.review = Some(Review {
        candidate: "d".repeat(40),
        verdict: "PASS".into(),
    });
    let reviewed = bytes(&approval);
    let digest = sha256_hex(&reviewed);
    assert!(matches!(
        LiveAuthorization::from_lookup(&reviewed, none),
        Err(Refusal::Live("not_authorized"))
    ));
    let other = |k: &str| (k == LIVE_APPROVAL_ENV).then(|| "e".repeat(64));
    assert!(matches!(
        LiveAuthorization::from_lookup(&reviewed, other),
        Err(Refusal::Live("approval_mismatch"))
    ));
    // The owner value naming the unreviewed file's digest builds nothing from the reviewed one,
    // and the reviewed authorization never opens the unreviewed bytes.
    let unreviewed_digest = sha256_hex(&unreviewed);
    let wrong = |k: &str| (k == LIVE_APPROVAL_ENV).then(|| unreviewed_digest.clone());
    assert!(LiveAuthorization::from_lookup(&reviewed, wrong).is_err());
    let owner = |k: &str| (k == LIVE_APPROVAL_ENV).then(|| digest.clone());
    let auth = LiveAuthorization::from_lookup(&reviewed, owner).unwrap();
    assert_eq!(
        Launcher::open(
            &unreviewed,
            Mode::Live(auth),
            &rig.exe,
            &rig.state,
            &rig.sandbox
        )
        .err(),
        Some(Refusal::Live("approval_mismatch"))
    );
    // This process never carries the owner value.
    assert!(std::env::var_os(LIVE_APPROVAL_ENV).is_none());
}

#[test]
fn one_turn_runs_the_production_argv_once_and_the_ledger_survives_a_restart() {
    let rig = Rig::new("ok");
    let (approval, input) = rig.q1("gpt-6-luna");
    let mut launcher = rig.launcher(&approval).unwrap();
    assert_eq!(
        launcher.run(0, Some(b"not the approved input")).err(),
        Some(Refusal::Input)
    );
    let e = launcher.run(0, Some(&input)).unwrap();
    let turn = e.turn.clone().unwrap();
    assert!(turn.clean(), "{turn:?}");
    assert_eq!(turn.model, "gpt-6-luna");
    // The production argv: the flag bundle, exactly one `-m` value, then the stdin marker.
    let t = &e.argv_template;
    assert_eq!(t.first().map(String::as_str), Some("exec"));
    assert_eq!(&t[t.len() - 3..], ["-m", "gpt-6-luna", "-"]);
    assert_eq!(t.iter().filter(|a| *a == "-m").count(), 1);
    assert!(t.contains(&"<schema>".to_string()) && t.contains(&"<work>".to_string()));
    assert!(!e.home.finding(), "{:?}", e.home);
    let json = serde_json::to_string(&e).unwrap();
    assert_no_provider_text(&rig, &json);

    // No retry in this launcher, after a restart, or over a recreated sandbox.
    assert_eq!(
        launcher.run(0, Some(&input)).err(),
        Some(Refusal::AlreadyUsed)
    );
    drop(launcher);
    std::fs::remove_dir_all(&rig.sandbox).ok();
    let mut again = rig.launcher(&approval).unwrap();
    assert!(e.clean(), "{e:?}");
    assert_eq!(again.run(0, Some(&input)).err(), Some(Refusal::AlreadyUsed));
    assert_eq!(rig.starts(), 1, "one process for one approved turn");
    // A second launcher over the same state is refused while one is open.
    assert_eq!(rig.launcher(&approval).err(), Some(Refusal::Locked("busy")));
}

#[test]
fn the_turn_checks_are_the_production_reader() {
    for (scenario, check) in [
        ("model_swap", "model_changed"),
        ("managed", "managed"),
        ("tool_call", "tool_call"),
    ] {
        let rig = Rig::new(scenario);
        let (approval, input) = rig.q1("gpt-6-luna");
        let turn = rig
            .launcher(&approval)
            .unwrap()
            .run(0, Some(&input))
            .unwrap()
            .turn
            .unwrap();
        let hit = match check {
            "model_changed" => turn.model_changed,
            "managed" => turn.managed,
            _ => turn.tool_call,
        };
        assert!(hit && !turn.clean(), "{scenario}: {turn:?}");
    }
}

#[test]
fn an_unproven_teardown_locks_every_later_call_across_restarts() {
    let rig = Rig::new("hold");
    let (approval, input) = rig.q1("gpt-6-luna");
    let mut a = approval.clone();
    a.deadline_ms = 1_500;
    a.input_sha256 = Some(sha256_hex(&input));
    let mut launcher = rig.launcher(&a).unwrap();
    // A process that joins the job after termination, so absence cannot be proven.
    let exe = rig.exe.clone();
    launcher.after_terminate = Some(Box::new(move |job| {
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("__grandchild")
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let _ = job.spawn(&mut cmd);
    }));
    // Nothing a surviving process may write is read: the call ends with the lockout.
    assert_eq!(
        launcher.run(0, Some(&input)).err(),
        Some(Refusal::Locked("teardown_unproven"))
    );
    assert!(!rig
        .state
        .join(format!("evidence-{}-0.json", launcher.approval_sha256()))
        .exists());
    drop(launcher);
    // Any approval, after a restart, is refused.
    let other = rig.approval(Stage::CxQ0, &[&["--version"]]);
    assert_eq!(rig.launcher(&other).err(), Some(Refusal::Locked("lockout")));
    assert!(rig.state.join("lockout.json").exists());
}

#[test]
fn the_home_snapshot_reads_credentials_by_metadata_only() {
    let rig = Rig::new("ok");
    // Held without read sharing: the snapshot can only take its metadata.
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(rig.home.join("auth.json"))
            .unwrap()
    };
    let before = snapshot(&rig.home).unwrap();
    assert_eq!(before["auth.json"].sha256, None);
    assert!(before["config.toml"].sha256.is_some());
    drop(held);
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(
        rig.home.join("auth.json"),
        "{\"token\":\"refreshed-longer-value\"}",
    )
    .unwrap();
    std::fs::create_dir_all(rig.home.join("sessions")).unwrap();
    std::fs::write(rig.home.join("sessions").join("s.jsonl"), "{}\n").unwrap();
    std::fs::write(rig.home.join("rules").join("a.rules"), "changed\n").unwrap();
    let d = diff(&before, &snapshot(&rig.home).unwrap());
    assert!(d.credential_metadata_changed && d.finding());
    assert_eq!((d.added, d.changed), (2, 1), "{d:?}");
    assert_eq!(
        d.changed_top.iter().map(String::as_str).collect::<Vec<_>>(),
        ["rules", "sessions"]
    );
    assert!(!serde_json::to_string(&d).unwrap().contains(SECRET));
}

#[test]
fn a_version_line_is_kept_only_when_it_is_shaped_like_one() {
    let rig = Rig::new("ok");
    std::fs::write(
        rig.exe.parent().unwrap().join("fixture.conf"),
        "scenario=ok\nsigned_in=true\naccount=fixture-account-a\nversion=C:\\Users\\someone\\codex error\n",
    )
    .unwrap();
    let approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    let e = rig.launcher(&approval).unwrap().run(0, None).unwrap();
    assert_eq!(e.version, None);
    assert!(!serde_json::to_string(&e).unwrap().contains("someone"));
}

#[test]
fn a_credential_folder_is_listed_and_never_entered() {
    let rig = Rig::new("ok");
    std::fs::create_dir_all(rig.home.join("credentials")).unwrap();
    std::fs::write(rig.home.join("credentials").join("store.bin"), SECRET).unwrap();
    let snap = snapshot(&rig.home).unwrap();
    assert_eq!(snap["credentials"].kind, "credential_dir");
    assert!(!snap.contains_key("credentials/store.bin"));
}

#[test]
fn a_sandbox_inside_the_state_or_home_is_refused() {
    let rig = Rig::new("ok");
    let approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    let bytes = serde_json::to_vec(&approval).unwrap();
    let mode = || Mode::Offline {
        fixture_sha256: rig.fixture_sha.clone(),
    };
    assert_eq!(
        Launcher::open(&bytes, mode(), &rig.exe, &rig.state, &rig.state.join("s")).err(),
        Some(Refusal::Approval("sandbox_overlaps_state"))
    );
    assert_eq!(
        Launcher::open(&bytes, mode(), &rig.exe, &rig.state, &rig.home.join("s")).err(),
        Some(Refusal::Approval("sandbox_overlaps_home"))
    );
    // Case and spelling do not matter on Windows.
    let upper = PathBuf::from(rig.state.to_string_lossy().to_uppercase()).join("s");
    assert_eq!(
        Launcher::open(&bytes, mode(), &rig.exe, &rig.state, &upper).err(),
        Some(Refusal::Approval("sandbox_overlaps_state"))
    );
    assert_eq!(
        Launcher::open(
            &bytes,
            mode(),
            &rig.exe,
            &rig.home.join("state"),
            &rig.sandbox
        )
        .err(),
        Some(Refusal::Approval("state_overlaps_home"))
    );
    assert_eq!(
        Launcher::open(&bytes, mode(), &rig.exe, &rig.state, Path::new("relative")).err(),
        Some(Refusal::Approval("relative_path"))
    );
}

#[test]
fn release_binaries_do_not_carry_the_launcher() {
    let marker = LAUNCHER_MARKER.as_bytes();
    let wide: Vec<u8> = LAUNCHER_MARKER
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let bin = env!("CARGO_BIN_EXE_apollo-service-bin");
    {
        let bytes = std::fs::read(bin).unwrap();
        let found = |n: &[u8]| bytes.windows(n.len()).any(|w| w == n);
        assert!(
            !found(marker) && !found(&wide),
            "{}",
            Path::new(bin).display()
        );
    }
}
