#![cfg(windows)]

//! X1.2 — headless Codex CLI qualification through the real `apollo` binary and a foreground
//! `apollo serve`. The service resolves the synthetic `apollo-codex-fixture` from
//! `APOLLO_CODEX_CLI_EXECUTABLE` and trusts it only through the test-only image pin; no real
//! Codex binary, account or network is used.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::profile;
use apollo_core::execution::AdapterKind;
use apollo_core::sources::sha256_hex;
use apollo_service::bootstrap::start_service;
use apollo_service::execution::codex::FIXTURE_PIN_ENV;
use base64::Engine as _;
use tempfile::tempdir;
use tokio::process::Command as AsyncCommand;

const FIXTURE_SOURCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/service/tests/bin/codex_fixture.rs"
);
const ALLOWED_ENV_KEYS: [&str; 9] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "CODEX_HOME",
];

/// Builds the std-only fixture with the active toolchain's `rustc` into `dir/codex.exe`.
fn build_fixture(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let rustc = std::env::var_os("CARGO")
        .map(PathBuf::from)
        .and_then(|cargo| cargo.parent().map(|bin| bin.join("rustc.exe")))
        .filter(|rustc| rustc.is_file())
        .unwrap_or_else(|| PathBuf::from("rustc"));
    let exe = dir.join("codex.exe");
    let out = Command::new(rustc)
        .args(["--edition", "2021", "--crate-name", "apollo_codex_fixture"])
        .arg(FIXTURE_SOURCE)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run rustc");
    assert!(
        out.status.success(),
        "fixture build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    exe
}

fn set_scenario(dir: &Path, scenario: &str) {
    std::fs::write(
        dir.join("fixture.conf"),
        format!("scenario={scenario}\nsigned_in=true\naccount=fixture-account-a\nversion=\n"),
    )
    .unwrap();
}

/// `(cwd, env keys)` of every `exec` invocation the fixture logged.
fn exec_invocations(dir: &Path) -> Vec<(String, Vec<String>)> {
    std::fs::read_dir(dir.join("log"))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().starts_with("exec-"))
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .map(|text| {
                    let mut cwd = String::new();
                    let mut env = Vec::new();
                    for line in text.lines() {
                        match line.split_once('=') {
                            Some(("cwd", v)) => cwd = v.to_string(),
                            Some(("env", v)) => env.push(v.to_string()),
                            Some(("violation", v)) => panic!("fixture violation: {v}"),
                            _ => {}
                        }
                    }
                    (cwd, env)
                })
                .collect()
        })
        .unwrap_or_default()
}

struct ForegroundServe(Child);

impl ForegroundServe {
    fn spawn(root: &Path, exe: &Path, codex_home: &Path) -> Self {
        let endpoint = root.join("runtime").join("endpoint.json");
        if endpoint.exists() {
            std::fs::remove_file(&endpoint).unwrap();
        }
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_apollo-runner"));
        cmd.args(["serve", "--data-dir"])
            .arg(root)
            .env_clear()
            .env("APOLLO_CODEX_CLI_EXECUTABLE", exe)
            .env(FIXTURE_PIN_ENV, sha256_hex(&std::fs::read(exe).unwrap()))
            .env("CODEX_HOME", codex_home);
        for key in ALLOWED_ENV_KEYS {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn apollo serve");
        let deadline = Instant::now() + Duration::from_secs(30);
        while !(endpoint.exists() && profile::read_discovery(root).is_ok()) {
            assert!(Instant::now() < deadline, "discovery not published");
            std::thread::sleep(Duration::from_millis(50));
        }
        Self(child)
    }
}

impl Drop for ForegroundServe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn apollo(root: &Path, args: &[&str]) -> (Option<i32>, serde_json::Value, String) {
    let mut cmd = AsyncCommand::new(env!("CARGO_BIN_EXE_apollo-runner"));
    cmd.arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("CLI timed out")
        .expect("CLI");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let json = serde_json::from_str(stdout.lines().next().unwrap_or("null"))
        .unwrap_or(serde_json::Value::Null);
    (
        out.status.code(),
        json,
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

async fn wait_ready(root: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while apollo(root, &["status"]).await.0 != Some(0) {
        assert!(Instant::now() < deadline, "service not ready");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn submit_args(key: &str) -> Vec<&str> {
    vec![
        "submit",
        "--project",
        "policies",
        "--goal",
        "Compare policy revisions",
        "--source",
        "policy-old",
        "--source",
        "policy-new",
        "--key",
        key,
        "--profile",
        "codex",
    ]
}

#[tokio::test]
async fn x12_codex_cli_headless_profile_probe_submit_wait_and_reopen() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    let bin = dir.path().join("codex-bin");
    let codex_home = dir.path().join("codex-home");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(scope.join("old.md"), b"# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(scope.join("new.md"), b"# Policy v2\n\nRetention: 90 days\n").unwrap();
    std::fs::write(codex_home.join("config.toml"), b"model = \"fixture\"\n").unwrap();
    let home_before = sha256_hex(&std::fs::read(codex_home.join("config.toml")).unwrap());
    let exe = build_fixture(&bin);
    set_scenario(&bin, "ok");

    let bootstrap = start_service(&root).await.expect("provision");
    bootstrap
        .store
        .register_fixture_project_with_scope("policies", &scope)
        .unwrap();
    for (id, file) in [("policy-old", "old.md"), ("policy-new", "new.md")] {
        bootstrap
            .store
            .register_fixture_source("policies", id, Some(file))
            .unwrap();
    }
    bootstrap.shutdown().await.unwrap();

    let serve = ForegroundServe::spawn(&root, &exe, &codex_home);
    wait_ready(&root).await;
    let destination = AdapterKind::CliCodex.canonical_destination();

    // Operator setup through the CLI; an identical PUT keeps revision 1.
    let put = [
        "execution",
        "profile",
        "put",
        "codex",
        "--adapter",
        "cli:codex",
        "--display-name",
        "Codex CLI",
    ];
    let (code, profile, err) = apollo(&root, &put).await;
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(profile["data"]["profile_revision"], 1);
    assert_eq!(profile["data"]["destination_id"], destination);
    let (code, again, _) = apollo(&root, &put).await;
    assert_eq!(code, Some(0));
    assert_eq!(again, profile);
    let (code, _, _) = apollo(
        &root,
        &["execution", "profile", "put", "x", "--adapter", "cli:nope"],
    )
    .await;
    assert_eq!(code, Some(2), "unknown adapter kind");

    // The profile list reads the active revision without probing or exposing account identity.
    let (code, list, err) = apollo(&root, &["execution", "profile", "list"]).await;
    assert_eq!(code, Some(0), "{err}");
    let items = list["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{list}");
    assert_eq!(items[0]["profile"], profile["data"]);
    assert_eq!(items[0]["readiness_state"], "unknown");
    assert!(!list.to_string().contains("account"), "{list}");
    assert!(
        std::fs::read_dir(bin.join("log")).map_or(0, |rd| rd.count()) == 0,
        "the list never runs the CLI"
    );

    // Unapproved destination exits 4 with zero spawns; cold readiness exits 5.
    let (code, _, _) = apollo(&root, &submit_args("x12.cli.unapproved")).await;
    assert_eq!(code, Some(4));
    let set = [
        "execution",
        "destination",
        "set",
        "--project",
        "policies",
        "--destination",
        destination,
        "--approve",
        "--note",
        "synthetic fixture only",
    ];
    let (code, approved, err) = apollo(&root, &set).await;
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(approved["data"]["approved"], true);
    let (code, _, _) = apollo(&root, &submit_args("x12.cli.cold")).await;
    assert_eq!(code, Some(5));
    assert!(
        exec_invocations(&bin).is_empty(),
        "rejections spawn nothing"
    );

    let (code, probe, err) = apollo(&root, &["execution", "probe", "codex"]).await;
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(probe["data"]["readiness_state"], "fresh");
    assert_eq!(
        probe["data"]["adapter_version"],
        "apollo-codex-fixture 1.0.0"
    );
    assert_eq!(probe["data"]["account_identity"]["status"], "verified");

    // Success: submit, wait, show and reopen the verified report.
    let (code, adm, err) = apollo(&root, &submit_args("x12.cli.ok")).await;
    assert_eq!(code, Some(0), "{err}");
    let run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, done, err) = apollo(&root, &["wait", &run]).await;
    assert_eq!(code, Some(0), "{done} {err}");
    assert_eq!(done["data"]["state"], "succeeded");
    let report_ref = done["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .to_string();
    let report_sha = done["data"]["outcome"]["report"]["sha256"].clone();
    let (code, shown, _) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    let execution = shown["data"]["execution"].clone();
    assert_eq!(execution["profile_id"], "codex");
    assert_eq!(
        execution["resolved"]["adapter_version"],
        "apollo-codex-fixture 1.0.0"
    );
    assert_eq!(execution["controls"]["env_minimized"], "verified");
    let (code, art, _) = apollo(&root, &["artifact", &run, &report_ref]).await;
    assert_eq!(code, Some(0));
    assert_eq!(art["data"]["sha256"], report_sha);

    // A tool call fails closed (wait exits 7) without a report.
    set_scenario(&bin, "tool_call");
    let (code, adm, _) = apollo(&root, &submit_args("x12.cli.tool")).await;
    assert_eq!(code, Some(0));
    let tool_run = adm["data"]["run_id"].as_str().unwrap().to_string();
    let (code, failed, _) = apollo(&root, &["wait", &tool_run]).await;
    assert_eq!(code, Some(7));
    assert_eq!(failed["data"]["outcome"]["reason"], "tool_call_rejected");
    assert!(failed["data"]["outcome"]["report"].is_null());

    // Each dispatch ran once in its per-run directory with only allowlisted variables.
    let execs = exec_invocations(&bin);
    assert_eq!(execs.len(), 2);
    for (cwd, env) in &execs {
        assert!(cwd.contains("exec-"), "{cwd}");
        assert!(cwd.starts_with(&root.display().to_string()), "{cwd}");
        for key in env {
            assert!(
                ALLOWED_ENV_KEYS.iter().any(|k| k.eq_ignore_ascii_case(key)),
                "unexpected env key {key}"
            );
        }
    }
    assert_eq!(
        sha256_hex(&std::fs::read(codex_home.join("config.toml")).unwrap()),
        home_before
    );

    // Restart the foreground service: the receipt and report reopen unchanged.
    drop(serve);
    let _serve = ForegroundServe::spawn(&root, &exe, &codex_home);
    wait_ready(&root).await;
    let (code, reshown, _) = apollo(&root, &["show", &run]).await;
    assert_eq!(code, Some(0));
    assert_eq!(reshown["data"]["execution"], execution);
    let (code, reopened, _) = apollo(&root, &["artifact", &run, &report_ref]).await;
    assert_eq!(code, Some(0));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(reopened["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(serde_json::json!(sha256_hex(&bytes)), report_sha);
    assert_eq!(
        exec_invocations(&bin).len(),
        2,
        "restart never redispatches"
    );
}
