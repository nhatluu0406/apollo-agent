//! Synthetic, offline stand-in for the Antigravity CLI (`agy`) used by the X1.3b fixture tests.
//!
//! It never opens a network connection, never reads a credential and uses only `std`.
//! Behaviour comes from `fixture.conf` next to the executable (the adapter clears the child
//! environment). Every invocation writes `<exe_dir>/log/<mode>-<pid>.log` with its arguments,
//! `cwd`, environment key names, contract violations and scripted writes. A recorded
//! `stream-json` output is chosen by `scenario`.

#[path = "cli_fixture_common.rs"]
mod common;

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use common::*;

const DEFAULT_VERSION: &str = "1.6.1 (apollo-agy-fixture)";
const FIXTURE_BUILD: &str = "apollo-agy-fixture";
/// SHA-256 of `apollo-agy-fixture:v1:offline`; `fixture_identity=` overrides it.
const FIXTURE_IDENTITY: &str = "1f4ee0aeb4788d1058b0b41f960d8b8424c230dc07770f24a81f899e0ffdfc12";
const ALLOWED_ENV: [&str; 8] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
];
const FORBIDDEN_FLAGS: [&str; 12] = [
    "-c",
    "--continue",
    "--conversation",
    "-r",
    "--resume",
    "--server",
    "--dangerously-skip-permissions",
    "--mode",
    "--add-dir",
    "--prompt-interactive",
    "--sandbox",
    "-i",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().expect("fixture executable path");
    let dir = exe.parent().expect("fixture directory").to_path_buf();
    let conf = Conf::load(&dir);
    let mode = match args.first().map(String::as_str) {
        Some("--version") => "version",
        Some("login") => "login",
        Some("usage") => "usage",
        Some("-p") => "run",
        Some("__grandchild") => "grandchild",
        _ => "unknown",
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut violations = env_violations(&ALLOWED_ENV);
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
            println!(
                "{{\"fixture\":{},\"fixture_identity\":{}}}",
                json_str(FIXTURE_BUILD),
                json_str(conf.get("fixture_identity").unwrap_or(FIXTURE_IDENTITY))
            );
            ExitCode::SUCCESS
        }
        "login" if args.get(1).map(String::as_str) == Some("--status") => login(&conf),
        "usage" if args.get(1).map(String::as_str) == Some("--json") => usage(&conf, &dir),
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

/// `usage --json`: `usage=<file>` prints that file from the fixture directory, `usage=timeout`
/// holds; `usage_exit=` and `usage_stderr=` script the rest.
fn usage(conf: &Conf, dir: &Path) -> ExitCode {
    match conf.get("usage") {
        Some("timeout") => {
            std::thread::sleep(Duration::from_secs(60));
            return ExitCode::SUCCESS;
        }
        Some(file) => print!(
            "{}",
            std::fs::read_to_string(dir.join(file)).unwrap_or_default()
        ),
        None => {}
    }
    if let Some(text) = conf.get("usage_stderr") {
        eprintln!("{text}");
    }
    let code = conf
        .get("usage_exit")
        .and_then(|c| c.parse().ok())
        .unwrap_or(0u8);
    ExitCode::from(code)
}

fn login(conf: &Conf) -> ExitCode {
    match conf.get("login").unwrap_or("signed_in") {
        "signed_in" => {
            println!("Signed in with Google account (OAuth)");
            ExitCode::SUCCESS
        }
        "signed_out" => {
            println!("Not signed in");
            ExitCode::from(1)
        }
        "exit2" => {
            println!("Signed in with Google account (OAuth)");
            ExitCode::from(2)
        }
        "timeout" => {
            std::thread::sleep(Duration::from_secs(30));
            ExitCode::SUCCESS
        }
        "apikey" => {
            println!("Signed in using an API key");
            ExitCode::SUCCESS
        }
        _ => {
            println!("status: ???");
            ExitCode::SUCCESS
        }
    }
}

fn run_arg_violations(args: &[String], cwd: &Path) -> Vec<String> {
    let mut violations = work_dir_violations(cwd);
    for (flag, expected) in [
        ("--input-format", "stream-json"),
        ("--output-format", "stream-json"),
    ] {
        if value_of(args, flag) != Some(expected) {
            violations.push(format!("flag_value:{flag}"));
        }
    }
    for flag in ["--no-server", "--disable-slash-commands"] {
        if !args.iter().any(|a| a == flag) {
            violations.push(format!("missing_flag:{flag}"));
        }
    }
    for flag in FORBIDDEN_FLAGS {
        if args.iter().any(|a| a == flag) {
            violations.push(format!("forbidden_flag:{flag}"));
        }
    }
    for flag in ["--json-schema", "--settings"] {
        match value_of(args, flag) {
            Some(path) if parent_is(path, cwd) && Path::new(path).is_file() => {}
            _ => violations.push(format!("path_outside_work_dir:{flag}")),
        }
    }
    let overlay = value_of(args, "--settings")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let compact: String = overlay.chars().filter(|c| !c.is_whitespace()).collect();
    for needle in [
        "\"agentMode\":\"plan\"",
        "\"toolPermission\":\"strict\"",
        "\"useG1Credits\":false",
        "\"disableSlashCommands\":true",
        "\"deny\":[\"*\"]",
    ] {
        if !compact.contains(needle) {
            violations.push(format!("overlay_missing:{needle}"));
        }
    }
    if compact.contains("historySize") {
        violations.push("overlay_history_size".to_string());
    }
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from);
    match &home {
        Some(home) if home.parent().map(normalized) == Some(normalized(cwd)) => {}
        _ => violations.push("home_not_relocated".to_string()),
    }
    match (value_of(args, "--log-file"), &home) {
        (Some(log), Some(home)) if parent_is(log, home) => {}
        _ => violations.push("log_file_outside_home".to_string()),
    }
    if value_of(args, "--print-timeout")
        .and_then(|v| v.parse::<u64>().ok())
        .is_none()
    {
        violations.push("flag_value:--print-timeout".to_string());
    }
    if args
        .iter()
        .any(|a| a.contains("Goal:") || a.contains("Source 1 ("))
    {
        violations.push("prompt_on_argv".to_string());
    }
    violations
}

/// The `content` string of the adapter's single `stream-json` user message.
fn prompt_of(stdin: &str) -> Option<String> {
    let line = stdin.lines().next()?;
    let start = line.find("\"content\":\"")? + "\"content\":\"".len();
    let rest = &line[start..];
    let mut end = None;
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => {
                end = Some(i);
                break;
            }
            _ => {}
        }
    }
    json_unescape(&rest[..end?])
}

fn result_line(body: &str) -> String {
    format!("{{\"type\":\"result\",\"status\":\"SUCCESS\",\"structured_output\":{body}}}")
}

fn run(conf: &Conf, stdin: &str, exe: &Path, dir: &Path) -> ExitCode {
    let scenario = conf.scenario();
    emit(r#"{"type":"init","session_id":"fixture","tools":["read_file","run_shell"]}"#);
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
    let Some(body) = prompt_of(stdin).and_then(|p| comparison_json(&p)) else {
        eprintln!("prompt did not contain two pinned sources");
        return ExitCode::from(5);
    };
    emit(r#"{"type":"message","role":"assistant","text":"comparing"}"#);
    match scenario {
        "tool_step" => emit(r#"{"type":"tool_use","name":"run_shell","input":{"command":"dir"}}"#),
        "soft_deny" => emit(r#"{"type":"tool_denied","name":"run_shell","reason":"permission"}"#),
        "subagent" => emit(r#"{"type":"subagent_start","name":"helper"}"#),
        _ => {}
    }
    let result = match scenario {
        "error_status" => r#"{"type":"result","status":"ERROR","error":"fixture"}"#.to_string(),
        "invalid_status" => r#"{"type":"result","status":"INVALID"}"#.to_string(),
        "other_status" => r#"{"type":"result","status":"CANCELLED"}"#.to_string(),
        "missing_output" => r#"{"type":"result","status":"SUCCESS"}"#.to_string(),
        "bad_output" => result_line(r#"{"summary":"not a comparison"}"#),
        "dup_keys" => format!(
            "{{\"type\":\"result\",\"status\":\"SUCCESS\",\"status\":\"SUCCESS\",\"structured_output\":{body}}}"
        ),
        _ => result_line(&body),
    };
    if scenario != "no_result" {
        emit(&result);
    }
    match scenario {
        "two_results" => emit(&result_line(&body)),
        "trailing" => emit(r#"{"type":"message","role":"assistant","text":"late"}"#),
        _ => {}
    }
    if scenario == "nonzero" {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
