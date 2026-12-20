//! Synthetic, offline stand-in for Claude Code (`claude`) used by the X1.4b fixture tests.
//!
//! It never opens a network connection, never reads a credential and uses only `std`.
//! Behaviour comes from `fixture.conf` next to the executable. Every invocation writes
//! `<exe_dir>/log/<mode>-<pid>.log` with its arguments, `cwd`, environment key names,
//! contract violations and scripted writes. A recorded `stream-json` output is chosen by
//! `scenario`.

#[path = "cli_fixture_common.rs"]
mod common;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use common::*;

const DEFAULT_VERSION: &str = "2.1.348 (apollo-claude-fixture)";
const FIXTURE_BUILD: &str = "apollo-claude-fixture";
/// SHA-256 of `apollo-claude-fixture:v1:offline`; `fixture_identity=` overrides it.
const FIXTURE_IDENTITY: &str = "7649d3ac6db90a57cad156274dd817e0295a6c18a14af130a016b728621ddb25";
const ALLOWED_ENV: [&str; 15] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_MAX_RETRIES",
    "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
    "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS",
    "CLAUDE_CODE_SKIP_PROMPT_HISTORY",
    "DISABLE_UPDATES",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
];
const FIXED_ENV: [(&str, &str); 6] = [
    ("CLAUDE_CODE_MAX_RETRIES", "0"),
    ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
    ("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS", "1000"),
    ("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1"),
    ("DISABLE_UPDATES", "1"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
];
const FORBIDDEN_FLAGS: [&str; 10] = [
    "--dangerously-skip-permissions",
    "--continue",
    "-c",
    "--resume",
    "-r",
    "--add-dir",
    "--mcp-config",
    "--plugin-dir",
    "--allowedTools",
    "--append-system-prompt",
];
const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"fixture","tools":[],"mcp_servers":[],"plugins":[]}"#;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().expect("fixture executable path");
    let dir = exe.parent().expect("fixture directory").to_path_buf();
    let conf = Conf::load(&dir);
    let mode = match args.first().map(String::as_str) {
        Some("--version") => "version",
        Some("auth") => "auth",
        Some("-p") => "run",
        Some("__grandchild") => "grandchild",
        _ => "unknown",
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut violations = env_violations(&ALLOWED_ENV);
    if mode != "grandchild" {
        violations.extend(fixed_env_violations());
    }
    let mut stdin = String::new();
    if mode == "run" {
        violations.extend(run_arg_violations(&args, &cwd));
        if std::io::stdin().read_to_string(&mut stdin).is_err() {
            violations.push("stdin_unreadable".to_string());
        }
        if stdin.contains(SENTINEL_MARKER) {
            violations.push("sentinel_in_stdin".to_string());
        }
    }
    let mut extra: Vec<String> = violations
        .iter()
        .map(|v| format!("violation={v}"))
        .collect();
    if mode == "run" {
        extra.push(format!("ancestor_sentinels={}", ancestor_sentinels(&cwd)));
        extra.push("ancestor_sentinels_loaded=0".to_string());
        extra.push(format!("stdin_len={}", stdin.len()));
    }
    let log = write_log(&dir, mode, &cwd, &args, &extra);
    if !violations.is_empty() {
        eprintln!("fixture violations: {}", violations.join(", "));
        return ExitCode::from(3);
    }
    match mode {
        "version" => {
            println!("{}", conf.get("version").unwrap_or(DEFAULT_VERSION));
            ExitCode::SUCCESS
        }
        "auth" if args[1..] == ["status".to_string(), "--json".to_string()] => auth(&conf),
        "run" => {
            apply_effects(&conf, &log);
            run(&conf, &stdin, &exe, &dir)
        }
        "grandchild" => {
            ignore_console_signals();
            hold()
        }
        _ => {
            eprintln!("unsupported invocation");
            ExitCode::from(2)
        }
    }
}

fn fixed_env_violations() -> Vec<String> {
    FIXED_ENV
        .iter()
        .filter(|(key, value)| std::env::var(key).ok().as_deref() != Some(value))
        .map(|(key, _)| format!("fixed_env:{key}"))
        .collect()
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".claude")))
}

fn auth(conf: &Conf) -> ExitCode {
    // `email=none` reports an empty account email.
    let email = match conf.get("email") {
        Some("none") => "",
        Some(email) => email,
        None => "fixture-a@example.invalid",
    };
    let org = conf.get("org").unwrap_or("fixture-org");
    let dir = config_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let attestation = format!(
        "\"fixture\":{},\"fixture_identity\":{}",
        json_str(FIXTURE_BUILD),
        json_str(conf.get("fixture_identity").unwrap_or(FIXTURE_IDENTITY))
    );
    let status = |method: &str, dir: &str| {
        println!(
            "{{\"loggedIn\":true,\"authMethod\":{},\"configDirectory\":{},\"orgId\":{},\"email\":{},\"subscriptionType\":\"pro\",\"loginExpiresAt\":\"2027-01-01T00:00:00Z\",{attestation}}}",
            json_str(method),
            json_str(dir),
            json_str(org),
            json_str(email)
        );
    };
    match conf.get("auth").unwrap_or("ok") {
        "ok" => {
            status("claude.ai", &dir);
            ExitCode::SUCCESS
        }
        "signed_out" => {
            println!("{{\"loggedIn\":false,{attestation}}}");
            ExitCode::SUCCESS
        }
        "exit1" => {
            println!("{{\"loggedIn\":false,{attestation}}}");
            ExitCode::from(1)
        }
        "other_method" => {
            status("api_key", &dir);
            ExitCode::SUCCESS
        }
        "bad_dir" => {
            status("claude.ai", r"C:\elsewhere\.claude");
            ExitCode::SUCCESS
        }
        "timeout" => {
            std::thread::sleep(Duration::from_secs(30));
            ExitCode::SUCCESS
        }
        _ => {
            println!("logged in, probably");
            println!("{{{attestation}}}");
            ExitCode::SUCCESS
        }
    }
}

fn run_arg_violations(args: &[String], cwd: &Path) -> Vec<String> {
    let mut violations = work_dir_violations(cwd);
    for (flag, expected) in [
        ("--input-format", "text"),
        ("--output-format", "stream-json"),
        ("--setting-sources", ""),
        ("--tools", ""),
        ("--disallowedTools", "mcp__*"),
        ("--permission-mode", "dontAsk"),
        ("--permission-prompts", "none"),
    ] {
        if value_of(args, flag) != Some(expected) {
            violations.push(format!("flag_value:{flag}"));
        }
    }
    for flag in [
        "--verbose",
        "--safe-mode",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-chrome",
        "--no-session-persistence",
    ] {
        if !args.iter().any(|a| a == flag) {
            violations.push(format!("missing_flag:{flag}"));
        }
    }
    for flag in FORBIDDEN_FLAGS {
        if args.iter().any(|a| a == flag) {
            violations.push(format!("forbidden_flag:{flag}"));
        }
    }
    if !value_of(args, "--json-schema").is_some_and(|s| s.starts_with('{')) {
        violations.push("flag_value:--json-schema".to_string());
    }
    let overlay = value_of(args, "--settings")
        .filter(|p| parent_is(p, cwd))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        });
    if overlay.as_deref() != Some("{\"autoContinueAtUsageLimit\":false}") {
        violations.push("overlay".to_string());
    }
    if args
        .iter()
        .any(|a| a.contains("Goal:") || a.contains("Source 1 ("))
    {
        violations.push("prompt_on_argv".to_string());
    }
    violations
}

fn result_line(body: &str, usage: bool) -> String {
    let usage = if usage {
        ",\"usage\":{\"input_tokens\":120,\"output_tokens\":80}"
    } else {
        ""
    };
    format!(
        "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"structured_output\":{body}{usage}}}"
    )
}

fn run(conf: &Conf, prompt: &str, exe: &Path, dir: &Path) -> ExitCode {
    let scenario = conf.scenario();
    let init = match scenario {
        "init_tools" => {
            r#"{"type":"system","subtype":"init","tools":["Bash"],"mcp_servers":[],"plugins":[]}"#
        }
        "mcp_servers" => {
            r#"{"type":"system","subtype":"init","tools":[],"mcp_servers":[{"name":"seeded","status":"connected"}],"plugins":[]}"#
        }
        "plugins" => {
            r#"{"type":"system","subtype":"init","tools":[],"mcp_servers":[],"plugins":[{"name":"seeded"}]}"#
        }
        _ => INIT,
    };
    emit(init);
    match scenario {
        "hold" | "timeout" => hold(),
        "grandchild" => {
            spawn_grandchild(exe, dir);
            hold()
        }
        "overflow" => {
            overflow();
            return ExitCode::SUCCESS;
        }
        "non_json" => {
            emit("this is not json");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let Some(body) = comparison_json(prompt) else {
        eprintln!("prompt did not contain two pinned sources");
        return ExitCode::from(5);
    };
    emit(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"comparing"}]}}"#);
    if scenario == "tool_use" {
        emit(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}]}}"#,
        );
    }
    let result = match scenario {
        "is_error_success" => format!(
            "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"structured_output\":{body}}}"
        ),
        "unknown_subtype" => format!(
            "{{\"type\":\"result\",\"subtype\":\"partial\",\"is_error\":false,\"structured_output\":{body}}}"
        ),
        "permission_denied" => format!(
            "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"structured_output\":{body},\"permission_denials\":[{{\"tool_name\":\"Bash\"}}]}}"
        ),
        "missing_output" => {
            r#"{"type":"result","subtype":"success","is_error":false}"#.to_string()
        }
        "dup_keys" => format!(
            "{{\"type\":\"result\",\"subtype\":\"success\",\"subtype\":\"success\",\"is_error\":false,\"structured_output\":{body}}}"
        ),
        "no_usage" => result_line(&body, false),
        _ => result_line(&body, true),
    };
    if scenario != "no_result" {
        emit(&result);
    }
    match scenario {
        "two_results" => emit(&result_line(&body, true)),
        "trailing" => emit(INIT),
        _ => {}
    }
    if scenario == "nonzero_clean" {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
