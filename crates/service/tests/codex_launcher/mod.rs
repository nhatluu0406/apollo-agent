//! Test-only Codex qualification launcher (option A; execution contract §4.3.9 "Qualification
//! launcher" and §4.3.9a). It collects CX-Q0 and CX-Q1 evidence for review and never writes the
//! qualified table. It lives only in this test target, so no production or release binary can
//! construct or call it; `release_binaries_do_not_carry_the_launcher` checks the marker.
//!
//! What it adds to the offline harness (`docs/cli-qualification-probe.md`, "Open before a real
//! binary"), for `cli:codex` only:
//!
//! - the production locked image, child command, environment, `exec` argv, event reader and
//!   policy observation (`apollo_service::execution::codex::qualification`), not copies;
//! - an approval file whose exact bytes are hashed and persisted, naming every command once;
//! - a turn ledger and a lockout kept outside the disposable folder, written before a process
//!   starts, so neither a restart nor a recreated folder resets them;
//! - a `CODEX_HOME` snapshot that reads credential files by metadata only;
//! - evidence of digests, counts and enumerated facts only: no provider text except a short
//!   plain version line, no credential, no model output, no stderr.
//!
//! Live mode needs a [`LiveAuthorization`], which only a PASS review recorded in the approval
//! together with an owner-set environment value naming the approval digest can build. The only
//! live entry points are the ignored `live_cx_q0` and `live_cx_q1` tests, which read that value
//! from their own process environment ([`LiveAuthorization::from_owner_env`]); nothing in Apollo
//! sets it. Every spent slot of every approval is appended to one log, so a new approval cannot
//! add launcher turns past [`LAUNCHER_TURN_BUDGET`].
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use apollo_core::sources::sha256_hex;
use apollo_service::execution::cli_supervision::{run_in_job, Captured, Ended, JobTree, RunSpec};
use apollo_service::execution::codex::qualification::{self, Image, TurnFacts};
use apollo_service::execution::codex::{CodexCliConfig, EXEC_FLAGS};
use serde::{Deserialize, Serialize};

/// Present in this target only. A release binary that contains it carries the launcher.
pub const LAUNCHER_MARKER: &str = "apollo-codex-qualification-launcher-v1";

/// The owner-set value a live run needs, equal to the approval file's SHA-256.
pub const LIVE_APPROVAL_ENV: &str = "APOLLO_CODEX_LIVE_APPROVAL_SHA256";

/// CX-Q0 commands (zero model turns), as exact argv after the image.
pub const CX_Q0_COMMANDS: [&[&str]; 3] =
    [&["--version"], &["login", "status"], &["exec", "--help"]];

/// The CX-Q1 command: the production `exec` argv of one comparison turn.
pub const CX_Q1_COMMAND: &[&str] = &["exec"];

/// Launcher model turns over one state folder, across every approval: CX-Q1 is one turn
/// (§4.3.9a Evidence order). The count is the append-only `turns.log`, not a ledger, so neither a
/// new approval nor a restart resets it.
pub const LAUNCHER_TURN_BUDGET: u32 = 1;

/// The CX-Q0 version, sign-in mode and image the reviewed proposal names.
pub const QUALIFIED_VERSION: &str = "codex-cli 0.172.0";

const MAX_DEADLINE_MS: u64 = 300_000;
const MAX_STDOUT: usize = 4 << 20;
const STDIN_MARKER: &str = "Goal: ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    CxQ0,
    CxQ1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    /// The exact candidate commit an independent review passed.
    pub candidate: String,
    pub verdict: String,
}

/// What the owner approved, as written in one file. Its exact bytes are the approval identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub provider: String,
    pub stage: Stage,
    pub image_sha256: String,
    pub codex_home: PathBuf,
    pub commands: Vec<Vec<String>>,
    pub model: Option<String>,
    pub max_turns: u32,
    pub deadline_ms: u64,
    pub max_stdout: usize,
    /// CX-Q1: the SHA-256 of the exact stdin, the production comparison prompt.
    pub input_sha256: Option<String>,
    pub review: Option<Review>,
}

/// Why the launcher refused or stopped. Codes only: never provider text or a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Approval(&'static str),
    Locked(&'static str),
    AlreadyUsed,
    TurnCeiling,
    Image(&'static str),
    Policy,
    Input,
    Live(&'static str),
    Io(&'static str),
    /// A `CODEX_HOME` snapshot could not read an entry. Nothing is skipped: the call stops.
    Home(Box<HomeFault>),
}

/// Which `CODEX_HOME` snapshot failed, on what, and why, without a path, a name or content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeFault {
    /// `before` (no process started, no slot spent) or `after` (the command ran).
    pub phase: String,
    /// Whether this command's slot was already spent when the snapshot failed.
    pub consumed: bool,
    /// `list`, `entry`, `meta`, `open` or `read`.
    pub op: String,
    /// `io::ErrorKind` as text, and the Windows error code when there is one.
    pub kind: String,
    pub os_code: Option<i32>,
    /// `not_found` (listed, then gone), `sharing_violation`, `lock_violation`,
    /// `access_denied`, `path_too_long`, `cannot_access` or `other`.
    pub class: String,
    /// Folder depth below the home (0 = top level) and a fixed extension class.
    pub depth: usize,
    pub file_class: String,
}

/// The Windows codes the snapshot distinguishes.
pub fn fault_class(e: &std::io::Error) -> &'static str {
    match e.raw_os_error() {
        Some(2 | 3) => "not_found",
        Some(32) => "sharing_violation",
        Some(33) => "lock_violation",
        Some(5) => "access_denied",
        Some(206) => "path_too_long",
        Some(1920) => "cannot_access",
        _ => "other",
    }
}

/// A fixed class from the extension only; never the name itself.
pub fn file_class(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref() {
        None => "none",
        Some("sqlite" | "db" | "sqlite3") => "sqlite",
        Some("wal" | "shm" | "journal") => "sqlite_side",
        Some("log") => "log",
        Some("jsonl") => "jsonl",
        Some("json") => "json",
        Some("toml") => "toml",
        Some("md" | "txt") => "text",
        Some("lock" | "pid") => "lock",
        Some("tmp" | "temp") => "temp",
        Some(_) => "other",
    }
}

/// `before` or `after` a command, and whether its slot was already spent.
#[derive(Debug, Clone, Copy)]
pub struct Phase {
    pub name: &'static str,
    pub consumed: bool,
}

pub const BEFORE: Phase = Phase {
    name: "before",
    consumed: false,
};
pub const AFTER: Phase = Phase {
    name: "after",
    consumed: true,
};

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The model rule of §4.3.9 Model, repeated so an approval is refused before any process.
fn model_ok(m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 128
        && m.as_bytes()[0].is_ascii_alphanumeric()
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

impl Approval {
    /// Parses the exact approval bytes. Unknown or duplicate keys are refused.
    pub fn parse(bytes: &[u8]) -> Result<(Self, String), Refusal> {
        let value = apollo_core::comparison::parse_json_strict_no_duplicate_keys(bytes)
            .map_err(|_| Refusal::Approval("not_strict_json"))?;
        let approval: Approval =
            serde_json::from_value(value).map_err(|_| Refusal::Approval("shape"))?;
        approval.check()?;
        Ok((approval, sha256_hex(bytes)))
    }

    fn check(&self) -> Result<(), Refusal> {
        if self.provider != "cli:codex" {
            return Err(Refusal::Approval("provider"));
        }
        if !hex64(&self.image_sha256) {
            return Err(Refusal::Approval("image_sha256"));
        }
        if self.deadline_ms == 0 || self.deadline_ms > MAX_DEADLINE_MS {
            return Err(Refusal::Approval("deadline"));
        }
        if self.max_stdout == 0 || self.max_stdout > MAX_STDOUT {
            return Err(Refusal::Approval("max_stdout"));
        }
        if !self.codex_home.is_absolute() {
            return Err(Refusal::Approval("codex_home"));
        }
        let mut seen = BTreeSet::new();
        if self.commands.is_empty() || !self.commands.iter().all(|c| seen.insert(c.clone())) {
            return Err(Refusal::Approval("commands"));
        }
        match self.stage {
            Stage::CxQ0 => {
                // Zero turns: only the three listed commands, no model, no input.
                let allowed = |c: &Vec<String>| {
                    CX_Q0_COMMANDS
                        .iter()
                        .any(|a| a.len() == c.len() && a.iter().zip(c).all(|(x, y)| *x == y))
                };
                if self.max_turns != 0
                    || self.model.is_some()
                    || self.input_sha256.is_some()
                    || !self.commands.iter().all(allowed)
                {
                    return Err(Refusal::Approval("cx_q0"));
                }
            }
            Stage::CxQ1 => {
                // One comparison turn with a pinned model: no retry, no second command.
                let exec = self.commands.len() == 1 && self.commands[0] == CX_Q1_COMMAND;
                let model = self.model.as_deref().is_some_and(model_ok);
                let input = self.input_sha256.as_deref().is_some_and(hex64);
                if self.max_turns != 1 || !exec || !model || !input {
                    return Err(Refusal::Approval("cx_q1"));
                }
            }
        }
        Ok(())
    }
}

/// Permission to start the real image an approval names. Only [`LiveAuthorization::from_lookup`]
/// builds one.
pub struct LiveAuthorization {
    approval_sha256: String,
}

impl LiveAuthorization {
    /// The exact approval bytes carry a PASS review, and the owner-set value names their digest.
    pub fn from_lookup(
        approval_bytes: &[u8],
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, Refusal> {
        let (approval, approval_sha256) = Approval::parse(approval_bytes)?;
        reviewed(&approval)?;
        match lookup(LIVE_APPROVAL_ENV) {
            Some(v) if v == approval_sha256 => Ok(Self { approval_sha256 }),
            Some(_) => Err(Refusal::Live("approval_mismatch")),
            None => Err(Refusal::Live("not_authorized")),
        }
    }

    /// The real owner-set value of this process's environment. An empty value is no value.
    pub fn from_owner_env(approval_bytes: &[u8]) -> Result<Self, Refusal> {
        Self::from_lookup(approval_bytes, |key| {
            std::env::var(key).ok().filter(|v| !v.is_empty())
        })
    }
}

/// One line of `turns.log`: a slot spent before its process existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnLine {
    pub approval_sha256: String,
    pub stage: Stage,
    pub command_index: usize,
    pub turns: u32,
}

/// Every spent slot over `state_dir`, in order. A line that does not parse fails closed.
pub fn turn_log(state_dir: &Path) -> Result<Vec<TurnLine>, Refusal> {
    match std::fs::read(state_dir.join("turns.log")) {
        Ok(bytes) => bytes
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).map_err(|_| Refusal::Io("turns_corrupt")))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(Refusal::Io("turns_read")),
    }
}

/// Launcher turns already spent over `state_dir`: the log, cross-checked against every
/// per-approval ledger. A missing or emptied log beside a ledger fails closed, and the larger
/// count wins, so deleting or truncating the log cannot free a turn.
fn turns_spent(state_dir: &Path) -> Result<u32, Refusal> {
    let log = turn_log(state_dir)?;
    let mut ledgers = 0u32;
    let mut any_ledger = false;
    let entries = std::fs::read_dir(state_dir).map_err(|_| Refusal::Io("state_list"))?;
    for entry in entries {
        let entry = entry.map_err(|_| Refusal::Io("state_list"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("ledger-") && name.ends_with(".json") {
            any_ledger = true;
            let bytes = std::fs::read(entry.path()).map_err(|_| Refusal::Io("ledger_read"))?;
            let ledger: Ledger =
                serde_json::from_slice(&bytes).map_err(|_| Refusal::Io("ledger_corrupt"))?;
            ledgers = ledgers.saturating_add(ledger.turns);
        }
    }
    if any_ledger && log.is_empty() {
        return Err(Refusal::Io("turns_missing"));
    }
    Ok(log.iter().map(|l| l.turns).sum::<u32>().max(ledgers))
}

fn append_turn(state_dir: &Path, line: &TurnLine) -> Result<(), Refusal> {
    let mut bytes = serde_json::to_vec(line).map_err(|_| Refusal::Io("turns_encode"))?;
    bytes.push(b'\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir.join("turns.log"))
        .map_err(|_| Refusal::Io("turns_write"))?;
    f.write_all(&bytes)
        .map_err(|_| Refusal::Io("turns_write"))?;
    f.sync_all().map_err(|_| Refusal::Io("turns_flush"))
}

/// The CX-Q0 record a reviewer accepted (`accepted-cx-q0.json` names its approval digest): every
/// command's evidence clean, the qualified version, a ChatGPT sign-in, a clean `exec --help` and
/// the same image as `image_sha256`. CX-Q1 starts only after it (§4.3.9a Evidence order).
pub fn accepted_q0(state_dir: &Path, image_sha256: &str) -> Result<(), Refusal> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Accepted {
        approval_sha256: String,
    }
    let bytes = std::fs::read(state_dir.join("accepted-cx-q0.json"))
        .map_err(|_| Refusal::Live("q0_not_accepted"))?;
    let accepted: Accepted =
        serde_json::from_slice(&bytes).map_err(|_| Refusal::Live("q0_not_accepted"))?;
    if !hex64(&accepted.approval_sha256) {
        return Err(Refusal::Live("q0_not_accepted"));
    }
    let mut seen = [false; 3];
    for (index, command) in CX_Q0_COMMANDS.iter().enumerate() {
        let path = state_dir.join(format!(
            "evidence-{}-{index}.json",
            accepted.approval_sha256
        ));
        let bytes = std::fs::read(path).map_err(|_| Refusal::Live("q0_evidence"))?;
        let e: Evidence = apollo_core::comparison::parse_json_strict_no_duplicate_keys(&bytes)
            .ok()
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or(Refusal::Live("q0_evidence"))?;
        let facts = match *command {
            ["--version"] => e.version.as_deref() == Some(QUALIFIED_VERSION),
            ["login", "status"] => e.account_class.as_deref() == Some("chatgpt"),
            _ => e.help.as_ref().is_some_and(HelpFacts::clean),
        };
        if e.stage != Stage::CxQ0
            || e.launcher != LAUNCHER_MARKER
            || e.command_index != index
            || !e.local_policy_absent
            || e.turn.is_some()
            || e.approval_sha256 != accepted.approval_sha256
            || e.image_sha256 != image_sha256
            || e.argv_template
                .iter()
                .map(String::as_str)
                .ne(command.iter().copied())
            || !e.clean()
            || !facts
        {
            return Err(Refusal::Live("q0_evidence"));
        }
        seen[index] = true;
    }
    if seen.iter().all(|s| *s) {
        Ok(())
    } else {
        Err(Refusal::Live("q0_evidence"))
    }
}

/// The approval records a PASS review of an exact commit.
fn reviewed(approval: &Approval) -> Result<(), Refusal> {
    let review = approval.review.as_ref().ok_or(Refusal::Live("no_review"))?;
    let commit =
        review.candidate.len() == 40 && review.candidate.bytes().all(|b| b.is_ascii_hexdigit());
    if review.verdict != "PASS" || !commit {
        return Err(Refusal::Live("review"));
    }
    Ok(())
}

pub enum Mode {
    /// Only the synthetic fixture with this digest may start.
    Offline {
        fixture_sha256: String,
    },
    Live(LiveAuthorization),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Ledger {
    approval_sha256: String,
    used: BTreeSet<usize>,
    turns: u32,
    lockout: Option<String>,
}

/// One file or folder of the `CODEX_HOME` snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeEntry {
    pub len: u64,
    /// Content digest; `None` for credential files, which are read by metadata only.
    pub sha256: Option<String>,
    pub modified_ns: Option<u128>,
    pub kind: String,
}

/// A credential-bearing name, read by metadata only.
fn credential_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "auth.json" || n.contains("credential") || n.contains("token") || n.contains("auth")
}

/// Walks `home` without following reparse points.
pub fn snapshot(home: &Path, phase: Phase) -> Result<BTreeMap<String, HomeEntry>, Refusal> {
    let fault = |op: &str, e: &std::io::Error, depth: usize, name: &str| {
        Refusal::Home(Box::new(HomeFault {
            phase: phase.name.to_string(),
            consumed: phase.consumed,
            op: op.to_string(),
            kind: format!("{:?}", e.kind()),
            os_code: e.raw_os_error(),
            class: fault_class(e).to_string(),
            depth,
            file_class: file_class(name).to_string(),
        }))
    };
    let mut out = BTreeMap::new();
    let mut stack = vec![(home.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && rel.is_empty() => return Ok(out),
            Err(e) => return Err(fault("list", &e, depth, "")),
        };
        for entry in entries {
            let entry = entry.map_err(|e| fault("entry", &e, depth, ""))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let rel_path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let meta =
                std::fs::symlink_metadata(&path).map_err(|e| fault("meta", &e, depth, &name))?;
            let modified_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos());
            let reparse = {
                use std::os::windows::fs::MetadataExt;
                meta.file_attributes() & 0x400 != 0
            };
            let (kind, sha256) = if reparse {
                ("reparse", None)
            } else if meta.is_dir() && credential_name(&name) {
                // A credential folder is listed, never entered.
                ("credential_dir", None)
            } else if meta.is_dir() {
                stack.push((path.clone(), rel_path.clone(), depth + 1));
                ("dir", None)
            } else if credential_name(&name) {
                ("credential", None)
            } else {
                (
                    "file",
                    Some(hash_file(&path, |op, e| fault(op, e, depth, &name))?),
                )
            };
            out.insert(
                rel_path,
                HomeEntry {
                    len: meta.len(),
                    sha256,
                    modified_ns,
                    kind: kind.to_string(),
                },
            );
        }
    }
    Ok(out)
}

/// SHA-256 of a file read in bounded chunks, so a large home file costs no large buffer.
fn hash_file(
    path: &Path,
    fault: impl Fn(&str, &std::io::Error) -> Refusal,
) -> Result<String, Refusal> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| fault("open", &e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| fault("read", &e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// What changed in `CODEX_HOME`, by count and top-level folder name only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeDiff {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    /// A credential file's size or time changed: a token refresh, recorded, not a finding.
    pub credential_metadata_changed: bool,
    pub changed_top: BTreeSet<String>,
    /// Each change by shape, counted: `<op> <top> d<depth> <kind> <extension class>`, where `top`
    /// is the top-level name already in `changed_top`. No other name or content.
    #[serde(default)]
    pub shapes: BTreeMap<String, usize>,
}

impl HomeDiff {
    /// Anything other than credential metadata changed.
    pub fn finding(&self) -> bool {
        self.added + self.removed + self.changed > 0
    }
}

pub fn diff(before: &BTreeMap<String, HomeEntry>, after: &BTreeMap<String, HomeEntry>) -> HomeDiff {
    let mut d = HomeDiff::default();
    let top = |rel: &str| rel.split('/').next().unwrap_or("").to_string();
    let shape = |op: &str, rel: &str, e: &HomeEntry| {
        let depth = rel.matches('/').count();
        let last = rel.rsplit('/').next().unwrap_or("");
        format!("{op} {} d{depth} {} {}", top(rel), e.kind, file_class(last))
    };
    for (rel, a) in after {
        match before.get(rel) {
            None => {
                d.added += 1;
                d.changed_top.insert(top(rel));
                *d.shapes.entry(shape("added", rel, a)).or_insert(0) += 1;
            }
            Some(b) if b == a => {}
            Some(b) if a.kind == "credential" && b.kind == "credential" => {
                d.credential_metadata_changed = true;
            }
            // A folder's time changes with its contents, which are compared on their own.
            Some(b) if a.kind == "dir" && b.kind == "dir" => {}
            Some(_) => {
                d.changed += 1;
                d.changed_top.insert(top(rel));
                *d.shapes.entry(shape("changed", rel, a)).or_insert(0) += 1;
            }
        }
    }
    for (rel, b) in before {
        if !after.contains_key(rel) {
            d.removed += 1;
            d.changed_top.insert(top(rel));
            *d.shapes.entry(shape("removed", rel, b)).or_insert(0) += 1;
        }
    }
    d
}

/// The `exec --help` facts CX-Q0 pins: each production flag is listed and options come before
/// the prompt, which reads stdin from `-`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpFacts {
    pub help_sha256: String,
    pub flags_listed: BTreeMap<String, bool>,
    pub options_before_prompt: bool,
    pub stdin_dash: bool,
}

impl HelpFacts {
    /// Every bundle flag and `-m` listed, options before `[PROMPT]`, and `-` read as stdin.
    pub fn clean(&self) -> bool {
        let expected: BTreeSet<&str> = EXEC_FLAGS.iter().copied().filter(|f| *f != "-").collect();
        self.flags_listed
            .keys()
            .map(String::as_str)
            .eq(expected.iter().copied())
            && self.flags_listed.values().all(|listed| *listed)
            && self.options_before_prompt
            && self.stdin_dash
    }
}

pub fn help_facts(stdout: &[u8]) -> HelpFacts {
    let text = String::from_utf8_lossy(stdout);
    let tokens: BTreeSet<&str> = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == '[' || c == ']')
        .filter(|t| !t.is_empty())
        .collect();
    let flags_listed = EXEC_FLAGS
        .iter()
        .filter(|f| **f != "-")
        .map(|f| (f.to_string(), tokens.contains(f)))
        .collect();
    HelpFacts {
        help_sha256: sha256_hex(stdout),
        flags_listed,
        // `exec [OPTIONS] [PROMPT]`, also with a trailing `[COMMAND]` for subcommands.
        options_before_prompt: text.lines().any(|l| {
            let (o, p) = (l.find("exec [OPTIONS]"), l.find("[PROMPT]"));
            matches!((o, p), (Some(o), Some(p)) if o < p)
        }),
        stdin_dash: text.contains("Use - to read") || text.contains("`-`"),
    }
}

impl Evidence {
    /// The call is usable evidence: it exited 0, its tree was proven gone, `CODEX_HOME` kept
    /// everything but credential metadata, and a turn passed every §4.3.9a check.
    pub fn clean(&self) -> bool {
        self.ended == "exited"
            && self.exit_code == Some(0)
            && self.tree_cleared
            && !self.home.finding()
            && self.turn.as_ref().is_none_or(TurnEvidence::clean)
    }
}

/// One command's evidence. No provider text except `version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub launcher: String,
    pub approval_sha256: String,
    pub stage: Stage,
    pub command_index: usize,
    /// SHA-256 of the argv with run paths as `<schema>`, `<output>` and `<work>`.
    pub argv_sha256: String,
    pub argv_template: Vec<String>,
    pub image_sha256: String,
    pub local_policy_absent: bool,
    pub ended: String,
    pub exit_code: Option<i32>,
    pub tree_cleared: bool,
    pub duration_ms: u128,
    pub stdout_sha256: String,
    pub stdout_len: usize,
    pub stderr_len: usize,
    pub version: Option<String>,
    pub account_class: Option<String>,
    pub help: Option<HelpFacts>,
    pub turn: Option<TurnEvidence>,
    pub home: HomeDiff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnEvidence {
    pub model: String,
    pub completed: bool,
    pub tool_call: bool,
    pub managed: bool,
    pub model_changed: bool,
    pub failed: bool,
    pub invalid: bool,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    /// The `-o` file parses as one JSON object; its digest, never its content.
    pub structured_output: bool,
    pub output_sha256: Option<String>,
}

/// Strict JSON (no duplicate keys) whose top level has every `required` key of the production
/// comparison schema and, when it is closed, no other key.
fn matches_schema(bytes: &[u8]) -> bool {
    let Ok(value) = apollo_core::comparison::parse_json_strict_no_duplicate_keys(bytes) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let schema = qualification::comparison_schema();
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let closed = schema["additionalProperties"] == serde_json::Value::Bool(false);
    let known = schema["properties"].as_object();
    !required.is_empty()
        && required.iter().all(|k| object.contains_key(*k))
        && (!closed
            || object
                .keys()
                .all(|k| known.is_some_and(|p| p.contains_key(k))))
}

impl TurnEvidence {
    fn from(model: &str, facts: TurnFacts, output: Option<&[u8]>) -> Self {
        let structured_output = output.is_some_and(matches_schema);
        Self {
            model: model.to_string(),
            completed: facts.completed,
            tool_call: facts.tool_call,
            managed: facts.managed,
            model_changed: facts.model_changed,
            failed: facts.failed,
            invalid: facts.invalid,
            input_tokens: facts.input_tokens,
            output_tokens: facts.output_tokens,
            structured_output,
            output_sha256: output.map(sha256_hex),
        }
    }

    /// The §4.3.9a turn checks all held.
    pub fn clean(&self) -> bool {
        self.completed
            && !self.tool_call
            && !self.managed
            && !self.model_changed
            && !self.failed
            && !self.invalid
            && self.structured_output
    }
}

/// Runs after the job is terminated and before absence is checked (a test seam).
pub type TeardownHook = Box<dyn Fn(&JobTree)>;

/// Runs the approved commands of one approval, each at most once.
pub struct Launcher {
    approval: Approval,
    approval_sha256: String,
    mode: Mode,
    exe: PathBuf,
    /// Persistent: ledger, lockout and the persisted approval. Outside `sandbox`.
    state_dir: PathBuf,
    /// Disposable per-call folders.
    sandbox: PathBuf,
    _lock: std::fs::File,
    /// Set by a lockout in this process, whatever its writes returned.
    locked: bool,
    /// Test seam: runs after the job is terminated and before absence is checked.
    pub after_terminate: Option<TeardownHook>,
}

/// `<name> <x.y.z>[-+suffix]`: nothing else from `--version` is kept.
fn version_shaped(line: &str) -> bool {
    let mut parts = line.split(' ');
    let (Some(name), Some(ver), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let name_ok = name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let core = ver.split(['-', '+']).next().unwrap_or("");
    let nums: Vec<&str> = core.split('.').collect();
    let ver_ok = ver.len() <= 32
        && nums.len() == 3
        && nums
            .iter()
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && ver
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
    name_ok && ver_ok
}

/// The `-o` file only when it is a regular file, not a link, within the production bound.
fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 1 << 20 {
        return None;
    }
    std::fs::read(path).ok()
}

fn write_durable(path: &Path, bytes: &[u8]) -> Result<(), Refusal> {
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|_| Refusal::Io("state_write"))?;
    f.write_all(bytes).map_err(|_| Refusal::Io("state_write"))?;
    f.sync_all().map_err(|_| Refusal::Io("state_flush"))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|_| Refusal::Io("state_rename"))
}

impl Launcher {
    pub fn open(
        approval_bytes: &[u8],
        mode: Mode,
        exe: &Path,
        state_dir: &Path,
        sandbox: &Path,
    ) -> Result<Self, Refusal> {
        let (approval, approval_sha256) = Approval::parse(approval_bytes)?;
        if let Mode::Live(auth) = &mode {
            if auth.approval_sha256 != approval_sha256 {
                return Err(Refusal::Live("approval_mismatch"));
            }
            reviewed(&approval)?;
        }
        if !state_dir.is_absolute() || !sandbox.is_absolute() {
            return Err(Refusal::Approval("relative_path"));
        }
        std::fs::create_dir_all(state_dir).map_err(|_| Refusal::Io("state_dir"))?;
        std::fs::create_dir_all(sandbox).map_err(|_| Refusal::Io("sandbox"))?;
        // Compared as resolved, case-folded paths: Windows paths are case-insensitive.
        let real = |p: &Path| -> Result<PathBuf, Refusal> {
            let c = std::fs::canonicalize(p).map_err(|_| Refusal::Approval("path_unresolved"))?;
            Ok(PathBuf::from(c.to_string_lossy().to_lowercase()))
        };
        let (state_real, sandbox_real, home_real) = (
            real(state_dir)?,
            real(sandbox)?,
            real(&approval.codex_home)?,
        );
        let overlap = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
        if overlap(&sandbox_real, &state_real) {
            return Err(Refusal::Approval("sandbox_overlaps_state"));
        }
        if overlap(&sandbox_real, &home_real) {
            return Err(Refusal::Approval("sandbox_overlaps_home"));
        }
        if overlap(&state_real, &home_real) {
            return Err(Refusal::Approval("state_overlaps_home"));
        }
        // One launcher at a time over this state.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(state_dir.join("launcher.lock"))
            .map_err(|_| Refusal::Locked("busy"))?;
        if state_dir.join("lockout.json").exists() {
            return Err(Refusal::Locked("lockout"));
        }
        // The approval is persisted on first use; later runs must present the same bytes.
        let kept = state_dir.join(format!("approval-{approval_sha256}.json"));
        match std::fs::read(&kept) {
            Ok(bytes) if bytes == approval_bytes => {}
            Ok(_) => return Err(Refusal::Approval("persisted_mismatch")),
            Err(_) => write_durable(&kept, approval_bytes)?,
        }
        Ok(Self {
            approval,
            approval_sha256,
            mode,
            exe: exe.to_path_buf(),
            state_dir: state_dir.to_path_buf(),
            sandbox: sandbox.to_path_buf(),
            _lock: lock,
            locked: false,
            after_terminate: None,
        })
    }

    pub fn approval_sha256(&self) -> &str {
        &self.approval_sha256
    }

    fn ledger_path(&self) -> PathBuf {
        self.state_dir
            .join(format!("ledger-{}.json", self.approval_sha256))
    }

    fn ledger(&self) -> Result<Ledger, Refusal> {
        match std::fs::read(self.ledger_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| Refusal::Io("ledger_corrupt")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger {
                approval_sha256: self.approval_sha256.clone(),
                ..Ledger::default()
            }),
            Err(_) => Err(Refusal::Io("ledger_read")),
        }
    }

    fn save(&self, ledger: &Ledger) -> Result<(), Refusal> {
        write_durable(
            &self.ledger_path(),
            &serde_json::to_vec(ledger).map_err(|_| Refusal::Io("ledger_encode"))?,
        )
    }

    /// The global lockout first, then the ledger. This launcher refuses every later call even if
    /// a write fails, and the failure is returned.
    fn lock_out(&mut self, ledger: &mut Ledger, reason: &str) -> Result<(), Refusal> {
        self.locked = true;
        write_durable(
            &self.state_dir.join("lockout.json"),
            format!(
                "{{\"approval_sha256\":\"{}\",\"reason\":\"{reason}\"}}",
                self.approval_sha256
            )
            .as_bytes(),
        )
        .map_err(|_| Refusal::Io("lockout_write"))?;
        ledger.lockout = Some(reason.to_string());
        self.save(ledger).map_err(|_| Refusal::Io("lockout_write"))
    }

    /// Keeps a snapshot fault as `failure-<approval>-<index>-<phase>.json` beside the ledger, then
    /// returns it. An earlier record is never overwritten; a failed write still returns the fault.
    fn record_failure(&self, index: usize, refusal: Refusal) -> Refusal {
        if let Refusal::Home(fault) = &refusal {
            let path = self.state_dir.join(format!(
                "failure-{}-{index}-{}.json",
                self.approval_sha256, fault.phase
            ));
            if !path.exists() {
                if let Ok(bytes) = serde_json::to_vec_pretty(fault) {
                    let _ = write_durable(&path, &bytes);
                }
            }
        }
        refusal
    }

    fn config(&self, work: &Path) -> CodexCliConfig {
        let mut config = CodexCliConfig::from_env();
        config.executable = Some(self.exe.clone());
        config.codex_home = Some(self.approval.codex_home.clone());
        // `USERPROFILE` follows the approved home's parent only through `CODEX_HOME`; the child
        // gets a disposable profile folder so nothing else under the real profile is named.
        config.user_profile = Some(work.join("profile"));
        config
    }

    /// Runs command `index` of the approval. `input` is CX-Q1's exact stdin.
    pub fn run(&mut self, index: usize, input: Option<&[u8]>) -> Result<Evidence, Refusal> {
        let command = self
            .approval
            .commands
            .get(index)
            .cloned()
            .ok_or(Refusal::Approval("command_index"))?;
        if self.locked || self.state_dir.join("lockout.json").exists() {
            return Err(Refusal::Locked("lockout"));
        }
        let mut ledger = self.ledger()?;
        if ledger.lockout.is_some() {
            return Err(Refusal::Locked("lockout"));
        }
        if ledger.used.contains(&index) {
            return Err(Refusal::AlreadyUsed);
        }
        let turn = self.approval.stage == Stage::CxQ1;
        if turn && ledger.turns >= self.approval.max_turns {
            return Err(Refusal::TurnCeiling);
        }
        let stdin = match (turn, input) {
            (true, Some(bytes))
                if Some(sha256_hex(bytes)) == self.approval.input_sha256
                    && std::str::from_utf8(bytes).is_ok_and(|t| t.contains(STDIN_MARKER)) =>
            {
                Some(bytes.to_vec())
            }
            (false, None) => None,
            _ => return Err(Refusal::Input),
        };

        // The exact image the approval and the mode allow, locked until the child exits.
        let image = Image::open(&self.exe).ok_or(Refusal::Image("lock"))?;
        if image.sha256() != self.approval.image_sha256 {
            return Err(Refusal::Image("approval_digest"));
        }
        match &self.mode {
            Mode::Offline { fixture_sha256 } if image.sha256() != fixture_sha256 => {
                return Err(Refusal::Image("not_fixture"))
            }
            _ => {}
        }

        // The production per-run layout (`tmp\exec-*`), in the disposable folder.
        let work = self.sandbox.join("tmp").join(format!("exec-q-{index}"));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(work.join("profile")).map_err(|_| Refusal::Io("sandbox"))?;
        let config = self.config(&work);
        let local_policy_absent = qualification::local_policy_absent(&config);
        if !local_policy_absent {
            return Err(Refusal::Policy);
        }
        let before = snapshot(&self.approval.codex_home, BEFORE)
            .map_err(|r| self.record_failure(index, r))?;

        let schema = work.join("apollo-output-schema.json");
        let output = work.join("apollo-last-message.json");
        let (argv, template): (Vec<OsString>, Vec<String>) = if turn {
            std::fs::write(
                &schema,
                serde_json::to_vec_pretty(&qualification::comparison_schema())
                    .map_err(|_| Refusal::Io("schema"))?,
            )
            .map_err(|_| Refusal::Io("schema"))?;
            let argv =
                qualification::exec_argv(&schema, &output, &work, self.approval.model.as_deref());
            let template = argv
                .iter()
                .map(|a| {
                    let a = Path::new(a);
                    if a == schema {
                        "<schema>".into()
                    } else if a == output {
                        "<output>".into()
                    } else if a == work {
                        "<work>".into()
                    } else {
                        a.to_string_lossy().into_owned()
                    }
                })
                .collect();
            (argv, template)
        } else {
            (
                command.iter().map(OsString::from).collect(),
                command.clone(),
            )
        };

        // The slot is spent before the process exists: a crash or a failed call consumes it.
        // The global log first, so no approval can add a launcher turn past the budget.
        let spent = turns_spent(&self.state_dir)?;
        if turn && spent >= LAUNCHER_TURN_BUDGET {
            return Err(Refusal::TurnCeiling);
        }
        append_turn(
            &self.state_dir,
            &TurnLine {
                approval_sha256: self.approval_sha256.clone(),
                stage: self.approval.stage,
                command_index: index,
                turns: u32::from(turn),
            },
        )?;
        ledger.used.insert(index);
        if turn {
            ledger.turns += 1;
        }
        self.save(&ledger)?;
        if !image.intact() {
            return Err(Refusal::Image("drifted"));
        }

        let job = JobTree::create(None).map_err(|_| Refusal::Io("job"))?;
        let args: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
        let cmd = qualification::command(&config, &image, &args, &work);
        let started = Instant::now();
        let hook = self.after_terminate.as_ref().map(|f| {
            let job = &job;
            move || f(job)
        });
        let captured: Captured = run_in_job(
            &job,
            cmd,
            RunSpec {
                stdin: stdin.as_deref(),
                timeout: Duration::from_millis(self.approval.deadline_ms),
                max_stdout: self.approval.max_stdout,
                after_terminate: hook.as_ref().map(|f| f as &dyn Fn()),
            },
            &|| false,
            &mut |_| {},
        )
        .map_err(|_| Refusal::Io("spawn"))?;
        let duration_ms = started.elapsed().as_millis();
        drop(image);
        if !captured.tree_cleared {
            // Fail closed across restarts: no later call of any approval may start, and nothing a
            // surviving process may still write is read.
            self.lock_out(&mut ledger, "teardown_unproven")?;
            return Err(Refusal::Locked("teardown_unproven"));
        }
        let after = snapshot(&self.approval.codex_home, AFTER)
            .map_err(|r| self.record_failure(index, r))?;

        let (ended, exit_code) = match captured.ended {
            Ended::Exited(code) => ("exited", code),
            Ended::TimedOut => ("timed_out", None),
            Ended::Cancelled => ("cancelled", None),
            Ended::OutputOverflow => ("output_overflow", None),
        };
        let is = |c: &[&str]| command.iter().map(String::as_str).eq(c.iter().copied());
        let evidence = Evidence {
            launcher: LAUNCHER_MARKER.to_string(),
            approval_sha256: self.approval_sha256.clone(),
            stage: self.approval.stage,
            command_index: index,
            argv_sha256: sha256_hex(template.join("\u{1f}").as_bytes()),
            argv_template: template,
            image_sha256: self.approval.image_sha256.clone(),
            local_policy_absent,
            ended: ended.to_string(),
            exit_code,
            tree_cleared: captured.tree_cleared,
            duration_ms,
            stdout_sha256: sha256_hex(&captured.stdout),
            stdout_len: captured.stdout.len(),
            stderr_len: captured.stderr.len(),
            version: (is(&["--version"]) && captured.ended == Ended::Exited(Some(0)))
                .then(|| qualification::version(&captured.stdout))
                .flatten()
                .filter(|v| version_shaped(v)),
            account_class: is(&["login", "status"])
                .then(|| qualification::account_class(&captured).to_string()),
            help: is(&["exec", "--help"]).then(|| help_facts(&captured.stdout)),
            turn: turn.then(|| {
                let model = self.approval.model.as_deref().unwrap_or_default();
                let facts = qualification::turn_facts(&captured.stdout, Some(model));
                let out = read_bounded(&output);
                TurnEvidence::from(model, facts, out.as_deref())
            }),
            home: diff(&before, &after),
        };
        let _ = std::fs::remove_dir_all(&work);
        write_durable(
            &self
                .state_dir
                .join(format!("evidence-{}-{index}.json", self.approval_sha256)),
            &serde_json::to_vec_pretty(&evidence).map_err(|_| Refusal::Io("evidence"))?,
        )?;
        Ok(evidence)
    }
}
