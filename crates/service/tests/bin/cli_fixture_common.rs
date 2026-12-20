//! Shared pieces of the synthetic offline `agy` and `claude` fixtures: configuration, audit
//! logs, scripted host effects, process-tree helpers and the comparison body. Only `std`.

#![allow(dead_code)]

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Marker placed in ancestor customization sentinels; it must never reach a child.
pub const SENTINEL_MARKER: &str = "APOLLO-ANCESTOR-SENTINEL";
/// Customization file names a CLI could load from a directory above its `cwd`.
pub const SENTINEL_NAMES: [&str; 5] = ["AGENTS.md", "GEMINI.md", "CLAUDE.md", ".gemini", ".claude"];

/// `fixture.conf` next to the executable: `key=value` lines; `effect` may repeat.
#[derive(Default)]
pub struct Conf {
    pub values: Vec<(String, String)>,
}

impl Conf {
    pub fn load(dir: &Path) -> Self {
        let mut conf = Conf::default();
        if let Ok(text) = std::fs::read_to_string(dir.join("fixture.conf")) {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    conf.values
                        .push((key.trim().to_string(), value.trim().to_string()));
                }
            }
        }
        conf
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
    }

    pub fn all(&self, key: &str) -> Vec<&str> {
        self.values
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn scenario(&self) -> &str {
        self.get("scenario").unwrap_or("ok")
    }
}

pub fn env_violations(allowed: &[&str]) -> Vec<String> {
    let mut violations = Vec::new();
    for (key, value) in std::env::vars_os() {
        let key = key.to_string_lossy().to_string();
        if key.to_ascii_uppercase().starts_with("APOLLO_") {
            violations.push(format!("secret_env:{key}"));
        } else if !allowed.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
            violations.push(format!("unexpected_env:{key}"));
        }
        if value.to_string_lossy().contains(SENTINEL_MARKER) {
            violations.push(format!("sentinel_in_env:{key}"));
        }
    }
    violations
}

pub fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

pub fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.trim_end_matches('\\').to_ascii_lowercase()
}

pub fn parent_is(path: &str, dir: &Path) -> bool {
    Path::new(path).parent().map(normalized) == Some(normalized(dir))
}

pub fn work_dir_violations(cwd: &Path) -> Vec<String> {
    let name_ok = cwd
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("exec-"));
    let parent_ok = cwd
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        == Some("tmp");
    if name_ok && parent_ok {
        Vec::new()
    } else {
        vec!["work_dir_not_isolated".to_string()]
    }
}

/// Customization sentinels present in directories above `cwd`.
pub fn ancestor_sentinels(cwd: &Path) -> usize {
    cwd.ancestors()
        .skip(1)
        .map(|dir| {
            SENTINEL_NAMES
                .iter()
                .filter(|name| dir.join(name).exists())
                .count()
        })
        .sum()
}

pub fn write_log(dir: &Path, mode: &str, cwd: &Path, args: &[String], extra: &[String]) -> PathBuf {
    let log_dir = dir.join("log");
    let _ = std::fs::create_dir_all(&log_dir);
    let mut text = format!(
        "pid={}\nmode={mode}\ncwd={}\n",
        std::process::id(),
        cwd.display()
    );
    for arg in args {
        text.push_str(&format!("arg={}\n", arg.replace('\n', "\\n")));
    }
    for (key, _) in std::env::vars_os() {
        text.push_str(&format!("env={}\n", key.to_string_lossy()));
    }
    for line in extra {
        text.push_str(line);
        text.push('\n');
    }
    let path = log_dir.join(format!("{mode}-{}.log", std::process::id()));
    let _ = std::fs::write(&path, text);
    path
}

pub fn append_log(path: &Path, line: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

/// Applies every scripted `effect=<path>|<content>` line; `~` is this process's `USERPROFILE`.
/// Each write is logged with this PID for job attribution.
pub fn apply_effects(conf: &Conf, log: &Path) {
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    for effect in conf.all("effect") {
        let Some((target, content)) = effect.split_once('|') else {
            continue;
        };
        let path = match (target.strip_prefix("~"), &profile) {
            (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', '\\'])),
            (Some(_), None) => continue,
            (None, _) => PathBuf::from(target),
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&path, content.replace("\\n", "\n")).is_ok() {
            append_log(log, &format!("wrote={}", path.display()));
        }
    }
}

pub fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// Writes far more than any adapter's event-stream bound.
pub fn overflow() {
    let line = format!("{{\"type\":\"message\",\"text\":\"{}\"}}", "x".repeat(8192));
    for _ in 0..1024 {
        emit(&line);
    }
}

pub fn hold() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

pub fn spawn_grandchild(exe: &Path, dir: &Path) {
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
pub fn ignore_console_signals() {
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
pub fn ignore_console_signals() {}

pub fn json_str(value: &str) -> String {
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

/// Undoes `json_str` for the one string field the agy fixture reads from its stdin line.
pub fn json_unescape(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn source_header(text: &str) -> Option<(String, &str)> {
    let (head, body) = text.split_once("):\n")?;
    let (id, _sha) = head.split_once(", sha256=")?;
    Some((id.to_string(), body))
}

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

/// The `apollo_comparison_v1` object for the two pinned sources in `prompt`.
pub fn comparison_json(prompt: &str) -> Option<String> {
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
