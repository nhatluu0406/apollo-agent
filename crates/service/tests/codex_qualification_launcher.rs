#![cfg(windows)]
//! Offline proof of the test-only Codex qualification launcher (`codex_launcher`). Every case
//! starts only the synthetic `apollo-codex-fixture`; no real CLI, account or network is used.

mod codex_launcher;

use std::path::{Path, PathBuf};

use apollo_core::sources::{sha256_hex, PinnedSource};
use apollo_service::execution::codex::qualification;
use apollo_service::execution::codex::CodexCliConfig;
use codex_launcher::{
    accepted_q0, diff, fault_class, file_class, snapshot, turn_log, Approval, Evidence, HomeFault,
    Launcher, LiveAuthorization, Mode, Refusal, Review, Stage, AFTER, BEFORE, CX_Q0_COMMANDS,
    CX_Q1_COMMAND, LAUNCHER_MARKER, LAUNCHER_TURN_BUDGET, LIVE_APPROVAL_ENV, QUALIFIED_VERSION,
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
        Self::with_version(scenario, "")
    }

    /// `version` is what the fixture's `--version` reports; empty is its own build line.
    fn with_version(scenario: &str, version: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("codex.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_apollo-codex-fixture"), &exe).unwrap();
        std::fs::write(
            bin.join("fixture.conf"),
            format!(
                "scenario={scenario}\nsigned_in=true\naccount=fixture-account-a\nversion={version}\n"
            ),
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
    let before = snapshot(&rig.home, BEFORE).unwrap();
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
    std::fs::remove_file(rig.home.join("config.toml")).unwrap();
    let d = diff(&before, &snapshot(&rig.home, BEFORE).unwrap());
    assert!(d.credential_metadata_changed && d.finding());
    assert_eq!((d.added, d.changed, d.removed), (2, 1, 1), "{d:?}");
    assert_eq!(
        d.changed_top.iter().map(String::as_str).collect::<Vec<_>>(),
        ["config.toml", "rules", "sessions"]
    );
    // Each change by shape only: the top-level name, depth, kind and extension class.
    let shapes: Vec<(&str, usize)> = d.shapes.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(
        shapes,
        [
            ("added sessions d0 dir none", 1),
            ("added sessions d1 file jsonl", 1),
            ("changed rules d1 file other", 1),
            ("removed config.toml d0 file toml", 1),
        ]
    );
    let json = serde_json::to_string(&d).unwrap();
    assert!(!json.contains(SECRET) && !json.contains("s.jsonl") && !json.contains("a.rules"));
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
    let snap = snapshot(&rig.home, BEFORE).unwrap();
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

#[test]
fn the_turn_budget_spans_every_approval_over_one_state() {
    let rig = Rig::new("ok");
    // CX-Q0 slots are logged with zero turns.
    let q0 = rig.approval(Stage::CxQ0, &[&["--version"]]);
    rig.launcher(&q0).unwrap().run(0, None).unwrap();
    let (approval, input) = rig.q1("gpt-6-luna");
    rig.launcher(&approval)
        .unwrap()
        .run(0, Some(&input))
        .unwrap();
    // A second, different approval cannot add a launcher turn: nothing starts.
    let mut other = approval.clone();
    other.deadline_ms = 20_000;
    assert_eq!(
        rig.launcher(&other).unwrap().run(0, Some(&input)).err(),
        Some(Refusal::TurnCeiling)
    );
    assert_eq!(rig.starts(), 2, "one CX-Q0 process and one turn");
    let log = turn_log(&rig.state).unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(
        log.iter().map(|l| l.turns).sum::<u32>(),
        LAUNCHER_TURN_BUDGET
    );
    assert_eq!((log[0].stage, log[0].turns), (Stage::CxQ0, 0));
    assert_eq!((log[1].stage, log[1].turns), (Stage::CxQ1, 1));
    // A deleted or emptied log beside a ledger fails closed: no turn is freed.
    for damage in [None, Some(&b""[..]), Some(&b"\n"[..])] {
        match damage {
            None => std::fs::remove_file(rig.state.join("turns.log")).unwrap(),
            Some(bytes) => std::fs::write(rig.state.join("turns.log"), bytes).unwrap(),
        }
        let mut fresh = approval.clone();
        fresh.deadline_ms = 40_000 + bytes_len(damage);
        assert_eq!(
            rig.launcher(&fresh).unwrap().run(0, Some(&input)).err(),
            Some(Refusal::Io("turns_missing"))
        );
    }
    assert_eq!(rig.starts(), 2);
    // A damaged log fails closed.
    std::fs::write(rig.state.join("turns.log"), b"{not json}\n").unwrap();
    let mut third = approval.clone();
    third.deadline_ms = 30_000;
    assert_eq!(
        rig.launcher(&third).unwrap().run(0, Some(&input)).err(),
        Some(Refusal::Io("turns_corrupt"))
    );
    assert_eq!(rig.starts(), 2);
}

fn bytes_len(damage: Option<&[u8]>) -> u64 {
    damage.map_or(0, |b| b.len() as u64 + 1)
}

fn run_q0(rig: &Rig) -> String {
    let commands: Vec<&[&str]> = CX_Q0_COMMANDS.to_vec();
    let approval = rig.approval(Stage::CxQ0, &commands);
    let mut launcher = rig.launcher(&approval).unwrap();
    for i in 0..CX_Q0_COMMANDS.len() {
        launcher.run(i, None).unwrap();
    }
    launcher.approval_sha256().to_string()
}

fn accept(rig: &Rig, digest: &str) {
    std::fs::write(
        rig.state.join("accepted-cx-q0.json"),
        format!("{{\"approval_sha256\":\"{digest}\"}}"),
    )
    .unwrap();
}

#[test]
fn cx_q1_needs_an_accepted_clean_cx_q0_record_on_the_same_image() {
    let rig = Rig::with_version("ok", QUALIFIED_VERSION);
    assert_eq!(
        accepted_q0(&rig.state, &rig.fixture_sha).err(),
        Some(Refusal::Live("q0_not_accepted"))
    );
    let digest = run_q0(&rig);
    accept(&rig, &digest);
    accepted_q0(&rig.state, &rig.fixture_sha).unwrap();
    // Another image, another digest or a changed record is not the accepted evidence.
    assert_eq!(
        accepted_q0(&rig.state, &"0".repeat(64)).err(),
        Some(Refusal::Live("q0_evidence"))
    );
    accept(&rig, &"a".repeat(64));
    assert_eq!(
        accepted_q0(&rig.state, &rig.fixture_sha).err(),
        Some(Refusal::Live("q0_evidence"))
    );
    accept(&rig, &digest);
    let path = rig.state.join(format!("evidence-{digest}-1.json"));
    let mut e: Evidence = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let original = e.clone();
    e.account_class = Some("api_key".into());
    std::fs::write(&path, serde_json::to_vec(&e).unwrap()).unwrap();
    assert_eq!(
        accepted_q0(&rig.state, &rig.fixture_sha).err(),
        Some(Refusal::Live("q0_evidence"))
    );
    // A record that claims local policy was present, or carries an unknown key, is refused.
    let mut e = original.clone();
    e.local_policy_absent = false;
    std::fs::write(&path, serde_json::to_vec(&e).unwrap()).unwrap();
    assert_eq!(
        accepted_q0(&rig.state, &rig.fixture_sha).err(),
        Some(Refusal::Live("q0_evidence"))
    );
    let mut v = serde_json::to_value(&original).unwrap();
    v["extra"] = serde_json::json!(true);
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(
        accepted_q0(&rig.state, &rig.fixture_sha).err(),
        Some(Refusal::Live("q0_evidence"))
    );
    std::fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
    accepted_q0(&rig.state, &rig.fixture_sha).unwrap();

    // The fixture's own build line, or a help page without a production flag, never passes.
    for rig in [
        Rig::new("ok"),
        Rig::with_version("help_without_rules", QUALIFIED_VERSION),
    ] {
        let digest = run_q0(&rig);
        accept(&rig, &digest);
        assert_eq!(
            accepted_q0(&rig.state, &rig.fixture_sha).err(),
            Some(Refusal::Live("q0_evidence"))
        );
    }
}

#[test]
fn the_owner_value_is_read_only_from_this_process_environment() {
    let rig = Rig::new("ok");
    let mut approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    approval.review = Some(Review {
        candidate: "1".repeat(40),
        verdict: "PASS".into(),
    });
    // This process never carries the owner value, so the real lookup refuses.
    assert!(std::env::var_os(LIVE_APPROVAL_ENV).is_none());
    assert_eq!(
        LiveAuthorization::from_owner_env(&serde_json::to_vec(&approval).unwrap()).err(),
        Some(Refusal::Live("not_authorized"))
    );
    assert_eq!(rig.starts(), 0);
}

/// The CX-Q1 stdin: the production comparison prompt of the two synthetic notes, with fixed
/// source references so the approval can name its digest in advance.
fn live_q1_input() -> Vec<u8> {
    let source = |id: &str, text: &str, order: i64, n: u128| PinnedSource {
        ref_id: Uuid::from_u128(n),
        ..self::source(id, text, order)
    };
    qualification::comparison_prompt(
        "Summarize the unit price change",
        &source("price-v1", NOTE_A, 0, 0xa1),
        &source("price-v2", NOTE_B, 1, 0xa2),
    )
    .unwrap()
    .into_bytes()
}

/// The digest a CX-Q1 approval names as `input_sha256`.
const LIVE_Q1_INPUT_SHA256: &str =
    "9bf580a5e8e1b7cecd3c19cdcbc3643e7f2b4700bbc4dfcddb600da3f63a3aba";

#[test]
fn the_live_q1_input_is_fixed() {
    let input = live_q1_input();
    assert_eq!(sha256_hex(&input), LIVE_Q1_INPUT_SHA256);
    let text = String::from_utf8(input).unwrap();
    assert!(text.contains("Goal: Summarize the unit price change"));
    assert!(text.contains("Unit price: 10") && text.contains("Unit price: 12"));
}

// ---------------------------------------------------------------------------------------------
// Owner-run live stages (execution §4.3.9a Evidence order). Ignored: no ordinary, hosted or
// release run starts them, and without the owner value in this process's environment each one
// refuses before any process. They read the approval from the ignored
// `state/dev/codex-qualification/` folder, resolve `codex.exe` as production does, and keep the
// ledger, turn log and evidence in its `state/` subfolder. Each command runs at most once.
// ---------------------------------------------------------------------------------------------

fn live_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../state/dev/codex-qualification")
        .canonicalize()
        .expect("state/dev/codex-qualification exists")
}

/// `HEAD` of this checkout when the tree has no change and no untracked file, else `None`.
fn checked_out_candidate() -> Option<String> {
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(["-C", env!("CARGO_MANIFEST_DIR")])
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let clean = git(&["status", "--porcelain"])?.is_empty();
    clean.then(|| git(&["rev-parse", "HEAD"])).flatten()
}

fn live_stage(stage: Stage, name: &str) {
    let root = live_root();
    let bytes = std::fs::read(root.join(format!("{name}.approval.json"))).expect("approval file");
    let auth = LiveAuthorization::from_owner_env(&bytes).expect("owner authorization");
    let exe = qualification::resolve_executable(&CodexCliConfig::from_env())
        .expect("production resolves codex.exe");
    let (approval, _) = Approval::parse(&bytes).expect("approval");
    assert_eq!(approval.stage, stage, "the approval names another stage");
    // The code that runs is the reviewed candidate: a clean tree at exactly that commit.
    let candidate = approval
        .review
        .as_ref()
        .map(|r| r.candidate.clone())
        .expect("a reviewed candidate");
    assert_eq!(checked_out_candidate().as_deref(), Some(candidate.as_str()));
    let state = root.join("state");
    let input = match stage {
        Stage::CxQ0 => None,
        Stage::CxQ1 => {
            accepted_q0(&state, &approval.image_sha256).expect("an accepted CX-Q0 record");
            Some(live_q1_input())
        }
    };
    let mut launcher = Launcher::open(
        &bytes,
        Mode::Live(auth),
        &exe,
        &state,
        &root.join("sandbox"),
    )
    .expect("launcher");
    for index in 0..approval.commands.len() {
        let evidence = launcher.run(index, input.as_deref());
        // Evidence holds digests, counts and enumerated facts only.
        println!("{name}[{index}]: {evidence:?}");
        match evidence {
            Ok(e) if e.clean() => {}
            Ok(_) => panic!("{name}[{index}]: evidence is not clean; the chain stops"),
            Err(refusal) => panic!("{name}[{index}]: refused {refusal:?}; the chain stops"),
        }
    }
}

#[test]
#[ignore = "live: the owner runs it with the approval digest set"]
fn live_cx_q0() {
    live_stage(Stage::CxQ0, "cx-q0");
}

#[test]
#[ignore = "live: the owner runs it with the approval digest set, after CX-Q0 is accepted"]
fn live_cx_q1() {
    live_stage(Stage::CxQ1, "cx-q1");
}

// ---------------------------------------------------------------------------------------------
// Snapshot faults: why a home entry could not be read, without its path, name or content.
// ---------------------------------------------------------------------------------------------

fn held_exclusively(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
        .unwrap()
}

fn home_fault(r: Option<Refusal>) -> HomeFault {
    match r {
        Some(Refusal::Home(f)) => *f,
        other => panic!("expected a home fault, got {other:?}"),
    }
}

fn failure_record(rig: &Rig, sha: &str, phase: &str) -> String {
    std::fs::read_to_string(rig.state.join(format!("failure-{sha}-0-{phase}.json"))).unwrap()
}

#[test]
fn a_held_home_file_stops_before_any_process_and_spends_nothing() {
    let rig = Rig::new("ok");
    std::fs::create_dir_all(rig.home.join("sessions")).unwrap();
    let held_path = rig.home.join("sessions").join("private-name-7f.jsonl");
    let held = held_exclusively(&held_path);
    let approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    let mut launcher = rig.launcher(&approval).unwrap();
    let fault = home_fault(launcher.run(0, None).err());
    assert_eq!(
        fault,
        HomeFault {
            phase: "before".into(),
            consumed: false,
            op: "open".into(),
            kind: fault.kind.clone(),
            os_code: Some(32),
            class: "sharing_violation".into(),
            depth: 1,
            file_class: "jsonl".into(),
        }
    );
    // Nothing started and nothing was spent: no ledger, no turn line, no evidence.
    assert_eq!(rig.starts(), 0);
    let sha = launcher.approval_sha256().to_string();
    assert!(!rig.state.join(format!("ledger-{sha}.json")).exists());
    assert!(turn_log(&rig.state).unwrap().is_empty());
    let record = failure_record(&rig, &sha, "before");
    let kept: HomeFault = serde_json::from_str(&record).unwrap();
    assert_eq!(kept, fault);
    for needle in ["private-name-7f", "sessions", &*rig.home.to_string_lossy()] {
        assert!(!record.contains(needle), "the record names {needle}");
    }
    // Once the owner releases the file, the same unspent command may be started by hand.
    drop(held);
    let e = launcher.run(0, None).unwrap();
    assert!(e.clean(), "{e:?}");
    // The first record is kept as it was.
    assert_eq!(failure_record(&rig, &sha, "before"), record);
}

#[test]
fn a_home_file_the_owner_cannot_read_is_access_denied_not_skipped() {
    let rig = Rig::new("ok");
    let path = rig.home.join("state.sqlite");
    std::fs::write(&path, b"synthetic").unwrap();
    let sid = {
        let out = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        text.rsplit(',')
            .next()
            .unwrap()
            .trim()
            .trim_matches('"')
            .to_string()
    };
    let deny = std::process::Command::new("icacls")
        .arg(&path)
        .args(["/deny", &format!("*{sid}:(R)")])
        .output()
        .unwrap();
    assert!(deny.status.success());
    let fault = home_fault(snapshot(&rig.home, BEFORE).err());
    assert_eq!(
        (fault.op.as_str(), fault.class.as_str()),
        ("open", "access_denied")
    );
    assert_eq!((fault.os_code, fault.depth), (Some(5), 0));
    assert_eq!(fault.file_class, "sqlite");
    let undo = std::process::Command::new("icacls")
        .arg(&path)
        .args(["/remove:d", &format!("*{sid}")])
        .output()
        .unwrap();
    assert!(undo.status.success());
}

#[test]
fn a_fault_after_the_command_records_the_spent_slot() {
    let rig = Rig::new("ok");
    let approval = rig.approval(Stage::CxQ0, &[&["--version"]]);
    let mut launcher = rig.launcher(&approval).unwrap();
    // A file another process holds appears in the home while the command runs.
    let held = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (slot, path) = (held.clone(), rig.home.join("log.txt"));
    launcher.after_terminate = Some(Box::new(move |_job| {
        *slot.lock().unwrap() = Some(held_exclusively(&path));
    }));
    let fault = home_fault(launcher.run(0, None).err());
    assert_eq!((fault.phase.as_str(), fault.consumed), ("after", true));
    assert_eq!(
        (fault.class.as_str(), fault.file_class.as_str()),
        ("sharing_violation", "text")
    );
    assert_eq!(rig.starts(), 1);
    let sha = launcher.approval_sha256().to_string();
    assert!(!rig.state.join(format!("evidence-{sha}-0.json")).exists());
    let _ = failure_record(&rig, &sha, "after");
    // The slot is spent: no retry, now or after a restart.
    drop(held);
    assert_eq!(launcher.run(0, None).err(), Some(Refusal::AlreadyUsed));
    drop(launcher);
    assert_eq!(
        rig.launcher(&approval).unwrap().run(0, None).err(),
        Some(Refusal::AlreadyUsed)
    );
}

#[test]
fn fault_and_file_classes_are_fixed_vocabularies() {
    let class = |code| fault_class(&std::io::Error::from_raw_os_error(code));
    assert_eq!(class(2), "not_found");
    assert_eq!(class(3), "not_found");
    assert_eq!(class(32), "sharing_violation");
    assert_eq!(class(33), "lock_violation");
    assert_eq!(class(5), "access_denied");
    assert_eq!(class(206), "path_too_long");
    assert_eq!(class(1920), "cannot_access");
    assert_eq!(class(87), "other");
    assert_eq!(fault_class(&std::io::Error::other("x")), "other");
    for (name, want) in [
        ("state_5.sqlite", "sqlite"),
        ("logs.sqlite-wal", "other"),
        ("x.wal", "sqlite_side"),
        ("codex-tui.log", "log"),
        ("rollout-2026.jsonl", "jsonl"),
        ("config.toml", "toml"),
        ("AGENTS.md", "text"),
        ("no_extension", "none"),
        ("photo of me.PNG", "other"),
    ] {
        assert_eq!(file_class(name), want, "{name}");
    }
    let _ = AFTER;
}
