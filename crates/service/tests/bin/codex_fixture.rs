//! Synthetic, offline stand-in for the Codex CLI used to qualify the `cli:codex` adapter.
//!
//! It never opens a network connection and uses only `std`. Behaviour comes from
//! `fixture.conf` next to the executable (the adapter clears the child environment), and
//! `APOLLO_CODEX_FIXTURE_SCENARIO` overrides the scenario when present. Every invocation
//! writes `<exe_dir>/log/<mode>-<pid>.log` so tests can audit arguments, `cwd` and the
//! environment key names it received.
//!
//! A reviewed report step prompt (workflows 6.1a) gets a `WriterDraft` or `ReviewVerdict`
//! built from the canonical step input, and the prompt is kept as `log/prompt-<pid>.txt` so
//! tests can check the role instructions and the exact draft the Reviewer saw. Step scenarios:
//! `reject` (the Reviewer marks the first claim unsupported), `bad_citation` (an excerpt that
//! does not match its lines) and `fake_approve` (an approval of a different draft digest).

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const BUILD: &str = "apollo-codex-fixture";
const VERSION: &str = "1.0.0";
/// Independent of `--version` self-report; must match `codex.rs` `FIXTURE_IDENTITY`.
const FIXTURE_IDENTITY: &str = "d2dab5b4e3567ad69fb476000f3c38fb9fa5e9f0634a51672af2c710cbf5fe5c";
const SCENARIO_ENV: &str = "APOLLO_CODEX_FIXTURE_SCENARIO";
const ALLOWED_ENV: [&str; 9] = [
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

struct Conf {
    scenario: String,
    signed_in: bool,
    account: Option<String>,
    version: Option<String>,
    /// Delay before `--version` answers, so tests can act while a probe holds the image.
    version_delay_ms: u64,
    /// `api_key` reports an API-key sign-in from `login status`; anything else ChatGPT.
    login_mode: String,
}

fn load_conf(dir: &Path) -> Conf {
    let mut conf = Conf {
        scenario: "ok".to_string(),
        signed_in: true,
        account: Some("fixture-account-a".to_string()),
        version: None,
        version_delay_ms: 0,
        login_mode: String::new(),
    };
    if let Ok(text) = std::fs::read_to_string(dir.join("fixture.conf")) {
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let optional = (!value.is_empty()).then(|| value.to_string());
            match key.trim() {
                "scenario" => conf.scenario = value.to_string(),
                "signed_in" => conf.signed_in = value == "true",
                "account" => conf.account = optional,
                "version" => conf.version = optional,
                "version_delay_ms" => conf.version_delay_ms = value.parse().unwrap_or(0),
                "login_mode" => conf.login_mode = value.to_string(),
                _ => {}
            }
        }
    }
    if let Some(scenario) = std::env::var(SCENARIO_ENV).ok().filter(|s| !s.is_empty()) {
        conf.scenario = scenario;
    }
    conf
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().expect("fixture executable path");
    let dir = exe.parent().expect("fixture directory").to_path_buf();
    let conf = load_conf(&dir);
    let mode = match args.first().map(String::as_str) {
        Some("--version") => "version",
        Some("login") => "login",
        Some("doctor") => "doctor",
        Some("exec") => "exec",
        Some("__grandchild") => "grandchild",
        _ => "unknown",
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut violations = env_violations();
    if mode == "exec" && args.get(1).map(String::as_str) != Some("--help") {
        violations.extend(exec_arg_violations(&args, &cwd));
    }
    write_log(&dir, mode, &cwd, &args, &violations);
    if !violations.is_empty() {
        eprintln!("fixture violations: {}", violations.join(", "));
        return ExitCode::from(3);
    }
    match mode {
        // A synthetic help page in the shape of the flag list recorded from `codex-cli 0.172.0`
        // (execution contract 5.2). It exercises the launcher's parser only; it is not evidence
        // about any vendor build.
        "exec" if args.get(1).map(String::as_str) == Some("--help") => {
            if conf.scenario == "help_without_rules" {
                print!(
                    "{}",
                    EXEC_HELP.replace("      --ignore-rules", "      --ignore-ruless")
                );
            } else {
                print!("{EXEC_HELP}");
            }
            ExitCode::SUCCESS
        }
        "version" => {
            std::thread::sleep(Duration::from_millis(conf.version_delay_ms));
            let line = conf
                .version
                .clone()
                .unwrap_or_else(|| format!("{BUILD} {VERSION}"));
            println!("{line}");
            ExitCode::SUCCESS
        }
        "login" if args.get(1).map(String::as_str) == Some("status") => {
            if conf.signed_in && conf.login_mode == "api_key" {
                println!("Logged in using an API key - sk-fixture***");
                ExitCode::SUCCESS
            } else if conf.signed_in {
                println!("Logged in using ChatGPT");
                ExitCode::SUCCESS
            } else {
                eprintln!("Not logged in");
                ExitCode::from(1)
            }
        }
        "doctor" => {
            let account = conf
                .account
                .as_deref()
                .filter(|_| conf.signed_in)
                .map_or_else(|| "null".to_string(), json_str);
            println!(
                "{{\"fixture\":{},\"fixture_identity\":{},\"controls\":{{\"non_interactive\":true,\"structured_output\":true,\"tool_disable\":true,\"skill_disable\":true,\"sign_in_probe_readonly\":true}},\"account_fingerprint\":{account}}}",
                json_str(BUILD),
                json_str(FIXTURE_IDENTITY)
            );
            ExitCode::SUCCESS
        }
        "exec" => run_exec(&conf, &args, &exe, &dir),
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

fn env_violations() -> Vec<String> {
    let mut violations = Vec::new();
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy().to_string();
        if key.eq_ignore_ascii_case(SCENARIO_ENV) {
            continue;
        }
        if key.to_ascii_uppercase().starts_with("APOLLO_") {
            violations.push(format!("secret_env:{key}"));
        } else if !ALLOWED_ENV.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
            violations.push(format!("unexpected_env:{key}"));
        }
    }
    violations
}

fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.trim_end_matches('\\').to_ascii_lowercase()
}

fn exec_arg_violations(args: &[String], cwd: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for flag in [
        "--json",
        "--ephemeral",
        "--ignore-user-config",
        "--ignore-rules",
        "--skip-git-repo-check",
    ] {
        if !args.iter().any(|a| a == flag) {
            violations.push(format!("missing_flag:{flag}"));
        }
    }
    for (flag, expected) in [("-s", "read-only"), ("-a", "never")] {
        if value_of(args, flag) != Some(expected) {
            violations.push(format!("flag_value:{flag}"));
        }
    }
    if args.last().map(String::as_str) != Some("-") {
        violations.push("prompt_not_on_stdin".to_string());
    }
    let cwd_norm = normalized(cwd);
    if value_of(args, "-C").map(|c| normalized(Path::new(c))) != Some(cwd_norm.clone()) {
        violations.push("cwd_mismatch".to_string());
    }
    for flag in ["--output-schema", "-o"] {
        let parent = value_of(args, flag)
            .and_then(|p| Path::new(p).parent())
            .map(normalized);
        if parent.as_deref() != Some(cwd_norm.as_str()) {
            violations.push(format!("path_outside_work_dir:{flag}"));
        }
    }
    let name_ok = cwd
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("exec-"));
    let parent_ok = cwd
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        == Some("tmp");
    if !(name_ok && parent_ok) {
        violations.push("work_dir_not_isolated".to_string());
    }
    violations
}

fn write_log(dir: &Path, mode: &str, cwd: &Path, args: &[String], violations: &[String]) {
    let log_dir = dir.join("log");
    let _ = std::fs::create_dir_all(&log_dir);
    let mut text = format!(
        "pid={}\nmode={mode}\ncwd={}\n",
        std::process::id(),
        cwd.display()
    );
    for arg in args {
        text.push_str(&format!("arg={arg}\n"));
    }
    for (key, _) in std::env::vars_os() {
        text.push_str(&format!("env={}\n", key.to_string_lossy()));
    }
    for violation in violations {
        text.push_str(&format!("violation={violation}\n"));
    }
    let _ = std::fs::write(
        log_dir.join(format!("{mode}-{}.log", std::process::id())),
        text,
    );
}

fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn run_exec(conf: &Conf, args: &[String], exe: &Path, dir: &Path) -> ExitCode {
    let mut prompt = String::new();
    if std::io::stdin().read_to_string(&mut prompt).is_err() {
        return ExitCode::from(4);
    }
    match conf.scenario.as_str() {
        // §4.3.9a turn checks: the CLI reports another effective model, or managed requirements.
        "model_swap" => emit(
            r#"{"type":"thread.started","thread_id":"fixture-thread","model":"fixture-other-model"}"#,
        ),
        _ => emit(r#"{"type":"thread.started","thread_id":"fixture-thread"}"#),
    }
    match conf.scenario.as_str() {
        "managed" => emit(r#"{"type":"turn.started","managed_requirements":{"source":"fixture"}}"#),
        // A second, different model in the same turn: a change pinned or not.
        "model_swap" => emit(r#"{"type":"turn.started","effective_model":"fixture-third-model"}"#),
        _ => emit(r#"{"type":"turn.started"}"#),
    }
    match conf.scenario.as_str() {
        "hold" | "timeout" => hold(),
        "grandchild" => {
            spawn_grandchild(exe, dir);
            hold()
        }
        "fail" => {
            emit(r#"{"type":"turn.failed","error":{"message":"fixture failure"}}"#);
            return ExitCode::from(1);
        }
        _ => {}
    }
    let Some(output) = value_of(args, "-o") else {
        return ExitCode::from(4);
    };
    let step = prompt.contains("\n<<<APOLLO STEP INPUT>>>\n");
    if step {
        let _ = std::fs::write(
            dir.join("log")
                .join(format!("prompt-{}.txt", std::process::id())),
            &prompt,
        );
    }
    let body = if conf.scenario == "bad_json" {
        "{\"summary\": not json".to_string()
    } else if step {
        match step_json(&prompt, &conf.scenario) {
            Some(body) => body,
            None => {
                eprintln!("prompt did not contain a step input");
                return ExitCode::from(5);
            }
        }
    } else {
        match comparison_json(&prompt) {
            Some(body) => body,
            None => {
                eprintln!("prompt did not contain two pinned sources");
                return ExitCode::from(5);
            }
        }
    };
    if conf.scenario == "tool_call" {
        emit(
            r#"{"type":"item.started","item":{"id":"tool-1","type":"command_execution","command":"dir","status":"in_progress"}}"#,
        );
        emit(
            r#"{"type":"item.completed","item":{"id":"tool-1","type":"command_execution","command":"dir","status":"completed"}}"#,
        );
    }
    if std::fs::write(output, &body).is_err() {
        return ExitCode::from(4);
    }
    emit(&format!(
        "{{\"type\":\"item.completed\",\"item\":{{\"id\":\"msg-1\",\"type\":\"agent_message\",\"text\":{}}}}}",
        json_str(&body)
    ));
    emit(&format!(
        "{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":{},\"cached_input_tokens\":0,\"output_tokens\":{}}}}}",
        prompt.len() / 4,
        body.len() / 4
    ));
    ExitCode::SUCCESS
}

const EXEC_HELP: &str = "Run Codex non-interactively

Usage: codex exec [OPTIONS] [PROMPT]

Arguments:
  [PROMPT]  Initial instructions. Use - to read them from stdin

Options:
  -m, --model <MODEL>                 Model the agent should use
  -s, --sandbox <SANDBOX_MODE>        read-only | workspace-write | danger-full-access
  -a, --ask-for-approval <POLICY>     untrusted | on-failure | on-request | never
  -C, --cd <DIR>                      Working root
      --skip-git-repo-check           Allow running outside a Git repository
      --ephemeral                     Do not persist the session
      --ignore-user-config            Do not load config.toml
      --ignore-rules                  Do not load rules
      --output-schema <FILE>          JSON Schema for the final response
      --json                          Print events as JSON Lines
  -o, --output-last-message <FILE>    Write the last message to FILE
  -h, --help                          Print help
";

fn hold() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn spawn_grandchild(exe: &Path, dir: &Path) {
    let command = || {
        let mut cmd = Command::new(exe);
        cmd.arg("__grandchild")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    };
    #[cfg(windows)]
    let (child, breakaway) = {
        use std::os::windows::process::CommandExt;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        match command()
            .creation_flags(CREATE_BREAKAWAY_FROM_JOB | CREATE_NO_WINDOW)
            .spawn()
        {
            Ok(child) => (Ok(child), "escaped"),
            Err(_) => (command().creation_flags(CREATE_NO_WINDOW).spawn(), "denied"),
        }
    };
    #[cfg(not(windows))]
    let (child, breakaway) = (command().spawn(), "unsupported");
    let pid = child.map_or(0, |c| c.id());
    let _ = std::fs::write(
        dir.join("log")
            .join(format!("spawn-{}.log", std::process::id())),
        format!("breakaway={breakaway}\ngrandchild_pid={pid}\n"),
    );
}

#[cfg(windows)]
fn ignore_console_signals() {
    type Handler = Option<unsafe extern "system" fn(u32) -> i32>;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Handler, add: i32) -> i32;
    }
    // SAFETY: a null handler with `add = TRUE` only makes this process ignore Ctrl+C.
    unsafe {
        SetConsoleCtrlHandler(None, 1);
    }
}

#[cfg(not(windows))]
fn ignore_console_signals() {}

fn json_str(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn source_header(text: &str) -> Option<(String, &str)> {
    let (head, body) = text.split_once("):\n")?;
    let (id, _sha) = head.split_once(", sha256=")?;
    Some((id.to_string(), body))
}

/// Recovers `(source_id, text)` for both pinned sources from the adapter's stdin prompt.
fn parse_prompt(prompt: &str) -> Option<[(String, &str); 2]> {
    const FIRST: &str = "\nSource 1 (";
    const SECOND: &str = "\nSource 2 (";
    let start = prompt.find(FIRST)? + FIRST.len();
    let (left_id, rest) = source_header(&prompt[start..])?;
    let split = rest.find(SECOND)?;
    let left = &rest[..split];
    let (right_id, right) = source_header(&rest[split + SECOND.len()..])?;
    Some([(left_id, left), (right_id, right)])
}

type Lines<'a> = Vec<(usize, &'a str)>;

/// Same prefix/suffix-trimmed LCS walk as the Core verifier (removed lines win ties).
fn diff<'a>(left: &[&'a str], right: &[&'a str]) -> (usize, Lines<'a>, Lines<'a>) {
    let min_len = left.len().min(right.len());
    let mut prefix = 0;
    while prefix < min_len && left[prefix] == right[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < min_len - prefix
        && left[left.len() - 1 - suffix] == right[right.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mid_left = &left[prefix..left.len() - suffix];
    let mid_right = &right[prefix..right.len() - suffix];
    let (m, n) = (mid_left.len(), mid_right.len());
    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if mid_left[i] == mid_right[j] {
                dp[(i + 1) * cols + j + 1] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + j + 1])
            };
        }
    }
    let mut shared = prefix + suffix;
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if mid_left[i] == mid_right[j] {
            shared += 1;
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + j + 1] {
            removed.push((prefix + i + 1, mid_left[i]));
            i += 1;
        } else {
            added.push((prefix + j + 1, mid_right[j]));
            j += 1;
        }
    }
    removed.extend((i..m).map(|k| (prefix + k + 1, mid_left[k])));
    added.extend((j..n).map(|k| (prefix + k + 1, mid_right[k])));
    (shared, removed, added)
}

fn first_non_empty<'a>(lines: &[&'a str]) -> (usize, &'a str) {
    lines
        .iter()
        .enumerate()
        .find(|(_, l)| !l.trim().is_empty())
        .map_or((1, lines.first().copied().unwrap_or("")), |(i, l)| {
            (i + 1, *l)
        })
}

fn comparison_json(prompt: &str) -> Option<String> {
    let [(left_id, left_text), (right_id, right_text)] = parse_prompt(prompt)?;
    let left: Vec<&str> = left_text.lines().collect();
    let right: Vec<&str> = right_text.lines().collect();
    let (shared, removed, added) = diff(&left, &right);

    let mut seen = HashSet::new();
    let mut citations = Vec::new();
    let mut cite = |side: usize, line: usize, excerpt: &str| {
        if seen.insert((side, line)) {
            let id = if side == 0 { &left_id } else { &right_id };
            citations.push(format!(
                "{{\"source_id\":{},\"line_number\":{line},\"excerpt\":{}}}",
                json_str(id),
                json_str(excerpt)
            ));
        }
    };
    let (line, text) = first_non_empty(&left);
    cite(0, line, text);
    let (line, text) = first_non_empty(&right);
    cite(1, line, text);
    for (line, text) in removed.iter().take(3) {
        if !text.trim().is_empty() {
            cite(0, *line, text);
        }
    }
    for (line, text) in added.iter().take(3) {
        if !text.trim().is_empty() {
            cite(1, *line, text);
        }
    }
    let lines_json = |lines: &Lines<'_>| {
        lines
            .iter()
            .map(|(n, t)| format!("{{\"line_number\":{n},\"text\":{}}}", json_str(t)))
            .collect::<Vec<_>>()
            .join(",")
    };
    Some(format!(
        "{{\"summary\":{{\"shared_lines\":{shared},\"removed_lines\":{},\"added_lines\":{}}},\"removed\":[{}],\"added\":[{}],\"citations\":[{}]}}",
        removed.len(),
        added.len(),
        lines_json(&removed),
        lines_json(&added),
        citations.join(",")
    ))
}

/// A minimal JSON value: the fixture stays std-only, so `apps/cli` can build it with `rustc`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        self.ws();
        (self.s.get(self.i) == Some(&c)).then(|| self.i += 1)
    }
    fn value(&mut self) -> Option<Json> {
        self.ws();
        match *self.s.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut items = Vec::new();
                if self.eat(b'}').is_some() {
                    return Some(Json::Obj(items));
                }
                loop {
                    self.ws();
                    let Json::Str(key) = self.value()? else {
                        return None;
                    };
                    self.eat(b':')?;
                    items.push((key, self.value()?));
                    if self.eat(b',').is_none() {
                        self.eat(b'}')?;
                        return Some(Json::Obj(items));
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                if self.eat(b']').is_some() {
                    return Some(Json::Arr(items));
                }
                loop {
                    items.push(self.value()?);
                    if self.eat(b',').is_none() {
                        self.eat(b']')?;
                        return Some(Json::Arr(items));
                    }
                }
            }
            b'"' => {
                self.i += 1;
                let mut out: Vec<u8> = Vec::new();
                loop {
                    let c = *self.s.get(self.i)?;
                    self.i += 1;
                    match c {
                        b'"' => return String::from_utf8(out).ok().map(Json::Str),
                        b'\\' => {
                            let e = *self.s.get(self.i)?;
                            self.i += 1;
                            let ch = match e {
                                b'n' => '\n',
                                b'r' => '\r',
                                b't' => '\t',
                                b'b' => '\u{8}',
                                b'f' => '\u{c}',
                                b'u' => {
                                    let hex = std::str::from_utf8(self.s.get(self.i..self.i + 4)?)
                                        .ok()?;
                                    self.i += 4;
                                    char::from_u32(u32::from_str_radix(hex, 16).ok()?)?
                                }
                                other => other as char,
                            };
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        other => out.push(other),
                    }
                }
            }
            b't' => {
                self.i += 4;
                Some(Json::Bool(true))
            }
            b'f' => {
                self.i += 5;
                Some(Json::Bool(false))
            }
            b'n' => {
                self.i += 4;
                Some(Json::Null)
            }
            _ => {
                let start = self.i;
                while self.i < self.s.len()
                    && matches!(
                        self.s[self.i],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.i += 1;
                }
                std::str::from_utf8(&self.s[start..self.i])
                    .ok()?
                    .parse()
                    .ok()
                    .map(Json::Num)
            }
        }
    }
}

/// The canonical step input between the step markers.
fn step_input(prompt: &str) -> Option<Json> {
    // The fence starts a line; a source line is numbered, so it cannot match.
    let fence = "\n<<<APOLLO STEP INPUT>>>\n";
    let start = prompt.rfind(fence)? + fence.len();
    let end = prompt[start..].find("\n<<<END STEP INPUT>>>")? + start;
    Parser {
        s: &prompt.as_bytes()[start..end],
        i: 0,
    }
    .value()
}

fn words(goal: &str) -> Vec<String> {
    goal.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4)
        .map(str::to_lowercase)
        .collect()
}

/// A Writer draft: per source, the first non-empty line that shares a word of four or more
/// letters with the goal, else its first non-empty line. A different goal picks different lines.
fn writer_json(input: &Json, scenario: &str) -> Option<String> {
    let goal = input.get("goal")?.as_str()?;
    let keys = words(goal);
    let mut findings = Vec::new();
    let mut citations = Vec::new();
    for (i, source) in input.get("sources")?.as_array()?.iter().enumerate() {
        let ref_id = source.get("ref_id")?.as_str()?;
        let source_id = source.get("source_id")?.as_str()?;
        let text = source.get("bytes")?.as_str()?;
        let lines: Vec<&str> = text.lines().collect();
        let pick = lines
            .iter()
            .position(|l| {
                let lower = l.to_lowercase();
                !l.trim().is_empty() && keys.iter().any(|k| lower.contains(k.as_str()))
            })
            .or_else(|| lines.iter().position(|l| !l.trim().is_empty()))?;
        let line = lines[pick];
        let excerpt = if scenario == "bad_citation" {
            format!("{line} (altered)")
        } else {
            line.to_string()
        };
        let n = pick + 1;
        citations.push(format!(
            "{{\"citation_id\":\"c{k}\",\"ref_id\":{},\"line_start\":{n},\"line_end\":{n},\"excerpt\":{}}}",
            json_str(ref_id),
            json_str(&excerpt),
            k = i + 1
        ));
        findings.push(format!(
            "{{\"claim_id\":\"f{k}\",\"text\":{},\"citations\":[\"c{k}\"]}}",
            json_str(&format!("{source_id} line {n} says: {}", line.trim())),
            k = i + 1
        ));
    }
    let title: String = format!("Report: {goal}").chars().take(200).collect();
    Some(format!(
        "{{\"title\":{},\"findings\":[{}],\"citations\":[{}]}}",
        json_str(&title),
        findings.join(","),
        citations.join(",")
    ))
}

/// A Reviewer verdict over the exact draft: its claim ids come from the draft's Findings.
fn review_json(input: &Json, scenario: &str) -> Option<String> {
    let draft = input.get("draft")?.as_str()?;
    let digest = input.get("draft_sha256")?.as_str()?;
    let findings = draft
        .split("\n## Findings\n")
        .nth(1)?
        .split("\n## ")
        .next()?;
    let ids: Vec<&str> = findings
        .lines()
        .filter_map(|l| l.strip_prefix("- [")?.split(']').next())
        .collect();
    let reject = scenario == "reject";
    let claims: Vec<String> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let support = if reject && i == 0 { "unsupported" } else { "supported" };
            format!(
                "{{\"claim_id\":{},\"support\":\"{support}\",\"note\":\"checked against the pinned lines\"}}",
                json_str(id)
            )
        })
        .collect();
    let digest = if scenario == "fake_approve" {
        "0".repeat(64)
    } else {
        digest.to_string()
    };
    let verdict = if reject { "reject" } else { "approve" };
    Some(format!(
        "{{\"draft_sha256\":{},\"verdict\":\"{verdict}\",\"claims\":[{}]}}",
        json_str(&digest),
        claims.join(",")
    ))
}

fn step_json(prompt: &str, scenario: &str) -> Option<String> {
    let input = step_input(prompt)?;
    if input.get("draft").is_some() {
        review_json(&input, scenario)
    } else {
        writer_json(&input, scenario)
    }
}
