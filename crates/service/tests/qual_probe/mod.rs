#![allow(dead_code)]
//! Offline qualification probe harness (Batch A, X1.2 live, X1.3c, X1.4c).
//!
//! It is the smallest wrapper that a later, separately approved live probe of a real provider
//! CLI would have to pass through, and today it can launch only the synthetic fake CLI. It adds
//! what the adapter fixtures do not collect:
//!
//! * an approval record per stage that names the exact image digest, the exact commands, the
//!   model, the number of model turns, the deadline and the output and input bounds;
//! * refusal, before any spawn, of an unapproved or unexpected executable, of a real-profile
//!   path, of a credential-like environment variable or input, and of a turn past the count;
//! * a durable turn ledger written before each model turn starts, so a failed call still
//!   consumes its slot;
//! * proof that the paid-credit fallback is disabled and the model is pinned before a Stage 1
//!   approval is accepted;
//! * a disposable home, a cleared environment, a Job Object per call with a teardown proof,
//!   preserved-set snapshots through `preservation`, and a redacted evidence record.
//!
//! Tokens and provider quota cannot be enforced from outside the CLI. The harness enforces the
//! number of turns, the deadline, the bytes in and the stdout bytes out. Provider cap flags are
//! part of the approved command but the harness does not check that they work. Token counts it
//! parses are recorded as observations only.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use apollo_core::comparison::parse_json_strict_no_duplicate_keys;
use apollo_core::sources::sha256_hex;
use apollo_service::execution::cli_supervision::{run_in_job, Ended, JobTree, RunSpec};
use apollo_service::execution::preservation::{self, Finding, HomeSpec, Snapshot};
use serde_json::{json, Value};

pub const SYNTHETIC_MARKER: &str = "SYNTHETIC-INPUT v1";
const SECRET_KEY_PARTS: [&str; 8] = [
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "CREDENTIAL",
    "AUTH",
    "COOKIE",
    "SESSION",
];
/// Path-shaped provider variables are the only extra environment an approval may name.
const ALLOWED_ENV_SUFFIXES: [&str; 3] = ["_HOME", "_DIR", "_CONFIG_DIR"];
/// Share mode of the handle that pins the approved image: writers and deleters are denied.
const FILE_SHARE_READ: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Codex,
    Agy,
    Claude,
    /// The synthetic CLI of this crate's tests.
    Fake,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// No model turn. A probe can still contact the provider and refresh a token, which the
    /// approval names.
    Zero,
    /// Model turns, under the count in the approval.
    One,
}

/// The harness mode. `Live` needs a `LiveAuthorization`, which nothing in this crate can build.
pub enum Mode {
    /// Only an executable whose digest is in `fixture_digests` may run.
    Offline {
        fixture_digests: Vec<String>,
    },
    Live(LiveAuthorization),
}

/// Stand-in for the owner's approval of a live stage. The private field means a test cannot
/// construct one; the live path is added, with its own review, after this harness passes.
pub struct LiveAuthorization(());

#[derive(Debug, Clone)]
pub struct Operation {
    pub name: &'static str,
    pub argv: Vec<String>,
    pub model_turn: bool,
    pub stdin: Option<Vec<u8>>,
}

/// How the approval shows that a paid-credit fallback is off.
#[derive(Debug, Clone)]
pub enum BillingProof {
    /// The provider's own settings overlay passed once with `--settings` carries each key and
    /// value.
    OverlayKeys(Vec<(String, Value)>),
    /// No documented switch or no observation: Stage 1 is blocked.
    Undocumented,
}

#[derive(Debug, Clone)]
pub struct Approval {
    pub provider: Provider,
    pub stage: Stage,
    pub exe_sha256: String,
    pub operations: Vec<Operation>,
    pub max_model_turns: u32,
    pub deadline: Duration,
    pub max_stdout: usize,
    pub max_input_bytes: usize,
    /// Exact model for Stage 1; every model turn must name it once.
    pub model: Option<String>,
    pub billing: BillingProof,
    /// Extra environment names the owner approved: provider home or directory variables only,
    /// valued with paths inside the sandbox.
    pub extra_env: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    ExecutableMissing,
    ExecutableNotApproved,
    NotAFixtureInOfflineMode,
    StageHasModelTurn,
    OperationNotApproved(String),
    TurnBudgetExhausted,
    InputNotSynthetic,
    InputTooLarge,
    CredentialLikeEnv(String),
    PathOutsideSandbox(String),
    RealProfileReference(String),
    ModelNotPinned,
    BillingUnproven,
    EvidenceNotRedacted,
    SandboxInvalid,
    ExecutableChanged,
    TeardownUnproven,
}

/// One call, with no text from the provider.
#[derive(Debug, Clone)]
pub struct CallRecord {
    pub operation: &'static str,
    pub model_turn: bool,
    pub ended: String,
    pub duration_ms: u128,
    pub stdout_sha256: String,
    pub stdout_len: usize,
    pub tree_cleared: bool,
    /// Parsed from the output when present. Observed, never enforced.
    pub observed_total_tokens: Option<u64>,
}

/// The raw output stays in memory with the caller. It is never written to the evidence.
pub struct Outcome {
    pub ended: Ended,
    pub stdout: Vec<u8>,
    pub tree_cleared: bool,
}

pub struct Sandbox {
    pub root: PathBuf,
}

impl Sandbox {
    pub fn new(root: &Path) -> Self {
        for dir in ["home", "work", "tmp", "bin", "evidence"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        Self {
            root: root.to_path_buf(),
        }
    }
    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }
}

pub struct Probe {
    approval: Approval,
    sandbox: PathBuf,
    exe: PathBuf,
    /// Pins the approved image: writers and deleters are denied while the probe lives.
    pinned: File,
    exe_canonical: PathBuf,
    exe_sha256: String,
    spec: HomeSpec,
    before: Snapshot,
    calls: Vec<CallRecord>,
    halted: bool,
}

// ---------------------------------------------------------------------------------------------
// Text and path checks
// ---------------------------------------------------------------------------------------------

/// Lowercase text with `/` as `\` and every level of JSON escaping of a backslash collapsed.
fn plain(text: &str) -> String {
    let mut out = text.to_ascii_lowercase().replace('/', "\\");
    while out.contains("\\\\") {
        out = out.replace("\\\\", "\\");
    }
    out
}

/// A path with `.` and `..` resolved lexically, lowercase, `\` separated, no trailing `\`.
/// `None` when the path climbs above its start.
fn clean(path: &str) -> Option<String> {
    let raw = path.to_ascii_lowercase().replace('/', "\\");
    let raw = raw.strip_prefix("\\\\?\\").unwrap_or(&raw);
    let text = plain(raw);
    let text = text.strip_prefix("?\\").unwrap_or(&text).to_string();
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                // Never climb above the start, and never pop a drive letter.
                if parts.len() == 1 && parts[0].ends_with(':') {
                    return None;
                }
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("\\"))
}

fn inside(root: &Path, path: &str) -> bool {
    if Path::new(path)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }
    match (clean(&root.to_string_lossy()), clean(path)) {
        (Some(root), Some(path)) => path == root || path.starts_with(&format!("{root}\\")),
        _ => false,
    }
}

fn real_profile_roots() -> Vec<String> {
    ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "HOME"]
        .iter()
        .filter_map(std::env::var_os)
        .filter_map(|v| clean(&v.to_string_lossy()))
        .filter(|v| v.len() > 3)
        .collect()
}

/// Positions where `needle` starts a token (start of text or after a non-alphanumeric).
fn token_starts(text: &str, needle: &str) -> Vec<usize> {
    text.match_indices(needle)
        .map(|(i, _)| i)
        .filter(|i| {
            *i == 0
                || !text[..*i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
        })
        .collect()
}

/// Whether text carries something shaped like a secret, a token or an account id. Digests of
/// exactly 64 hexadecimal characters after `sha256=` or `sha256:` are source identities.
pub fn secret_like(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    // Vendor token prefixes at a token start.
    for (needle, min) in [
        ("sk-", 11),
        ("ya29.", 20),
        ("aiza", 20),
        ("akia", 16),
        ("ghp_", 20),
        ("gho_", 20),
        ("1//", 20),
    ] {
        for at in token_starts(&lower, needle) {
            let run = lower[at..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || "-_./".contains(*c))
                .count();
            if run >= min {
                return true;
            }
        }
    }
    if token_starts(text, "eyJ").into_iter().any(|at| {
        text[at..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
            .count()
            >= 20
    }) {
        return true;
    }
    if lower.contains("private key-----") || lower.contains("begin private key") {
        return true;
    }
    let mut from = 0;
    while let Some(i) = lower[from..].find("bearer") {
        let at = from + i;
        if lower
            .as_bytes()
            .get(at + 6)
            .is_some_and(|b| b.is_ascii_whitespace())
        {
            return true;
        }
        from = at + 6;
    }
    // An account id: local part, '@', a domain whose last label is alphabetic.
    for word in text.split(|c: char| c.is_whitespace() || "\"'<>,;()[]{}".contains(c)) {
        let word = word.trim_matches(|c: char| ".?!:".contains(c));
        if let Some(i) = word.find('@') {
            let (local, domain) = (&word[..i], &word[i + 1..]);
            let tld = domain.rsplit('.').next().unwrap_or("");
            if !local.is_empty()
                && domain.contains('.')
                && tld.len() >= 2
                && tld.chars().all(|c| c.is_ascii_alphabetic())
            {
                return true;
            }
        }
    }
    // A long hexadecimal run that is not a labeled source digest.
    let chars: Vec<(usize, char)> = lower.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].1.is_ascii_hexdigit() {
            let start = i;
            while i < chars.len() && chars[i].1.is_ascii_hexdigit() {
                i += 1;
            }
            let len = i - start;
            if len >= 41 {
                let at = chars[start].0;
                let labeled = len == 64
                    && (lower[..at].ends_with("sha256=") || lower[..at].ends_with("sha256:"));
                if !labeled {
                    return true;
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

/// A mention of a real user profile that is not inside the disposable folder: the profile
/// roots from the environment, any `\users\<name>` path, a short `~1` name, `~\`, `%VAR%` and
/// `$env:` forms, provider configuration folders, and a path that climbs out of the sandbox.
fn mentions_real_profile(text: &str, sandbox: &Path) -> Option<String> {
    let hay = plain(text);
    let sandbox_path = clean(&sandbox.to_string_lossy())?;
    // Any `..` component in the same token after the sandbox path may climb out of it.
    for (at, _) in hay.match_indices(sandbox_path.as_str()) {
        let tail = &hay[at + sandbox_path.len()..];
        let token = tail
            .split(|c: char| c.is_whitespace() || "\"'<>,;()[]{}".contains(c))
            .next()
            .unwrap_or("");
        if token.split('\\').any(|part| part == "..") {
            return Some("sandbox traversal".to_string());
        }
    }
    let hay = hay.replace(&sandbox_path, "<sandbox>");
    if let Some(root) = real_profile_roots()
        .into_iter()
        .find(|root| hay.contains(root.as_str()))
    {
        return Some(root);
    }
    for marker in [
        "\\users\\",
        "%userprofile%",
        "%appdata%",
        "%localappdata%",
        "$env:",
        "~\\",
        "\\.codex",
        "\\.claude",
        "\\.gemini",
    ] {
        if hay.contains(marker) {
            return Some(marker.to_string());
        }
    }
    // 8.3 short names such as `nhatlu~1`.
    let bytes = hay.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b'~' && bytes[i + 1].is_ascii_digit() && bytes[i - 1].is_ascii_alphanumeric()
        {
            return Some("short name".to_string());
        }
    }
    None
}

fn without_sandbox(text: &str, sandbox: &Path) -> String {
    match clean(&sandbox.to_string_lossy()) {
        Some(root) => plain(text).replace(&root, "<sandbox>"),
        None => plain(text),
    }
}

fn flag_values<'a>(argv: &'a [String], flags: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (i, arg) in argv.iter().enumerate() {
        if flags.contains(&arg.as_str()) {
            out.push(argv.get(i + 1).map(String::as_str).unwrap_or(""));
        }
    }
    out
}

/// `--flag=value` forms and `--` terminators are not accepted in a Stage 1 turn: they hide a
/// second value from the checks below.
fn has_ambiguous_flags(argv: &[String]) -> bool {
    argv.iter().any(|a| {
        a == "--"
            || a.starts_with("--model=")
            || a.starts_with("-m=")
            || a.starts_with("--settings=")
            || (a.starts_with("-m") && !a.starts_with("--") && a.len() > 2)
    })
}

/// A token that starts with `-` directly before `--model`, `-m` or `--settings` may take it as
/// its value (`--prompt --model`), which would hide the flag from the checks. Stage 1 turns put
/// the pinned flags after a plain word or after the previous flag's value.
fn flag_before_pinned(argv: &[String]) -> bool {
    argv.iter().enumerate().any(|(i, a)| {
        matches!(a.as_str(), "--model" | "-m" | "--settings")
            && i > 0
            && argv[i - 1].starts_with('-')
    })
}

/// Zero-turn commands a real provider CLI may be asked in Stage 0. The fake accepts anything.
fn zero_turn_allowed(provider: Provider, argv: &[String]) -> bool {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    match provider {
        Provider::Fake => true,
        Provider::Codex => matches!(words.as_slice(), ["--version"] | ["login", "status"]),
        Provider::Agy => matches!(
            words.as_slice(),
            ["--version"] | ["login", "--status"] | ["models"] | ["usage", "--json"]
        ),
        Provider::Claude => matches!(
            words.as_slice(),
            ["--version"] | ["auth", "status", "--json"]
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Approval checks
// ---------------------------------------------------------------------------------------------

fn check_approval(approval: &Approval, sandbox: &Path) -> Result<(), Refusal> {
    for name in &approval.extra_env {
        let upper = name.to_ascii_uppercase();
        let secret = SECRET_KEY_PARTS.iter().any(|p| upper.contains(p));
        let path_shaped = ALLOWED_ENV_SUFFIXES.iter().any(|s| upper.ends_with(s));
        if secret || !path_shaped {
            return Err(Refusal::CredentialLikeEnv(name.clone()));
        }
    }
    for op in &approval.operations {
        let joined = op.argv.join(" ");
        if let Some(root) = mentions_real_profile(&joined, sandbox) {
            return Err(Refusal::RealProfileReference(root));
        }
        if secret_like(&joined) {
            return Err(Refusal::CredentialLikeEnv(op.name.to_string()));
        }
        if let Some(input) = &op.stdin {
            check_input(input, approval.max_input_bytes, sandbox)?;
        }
        if op.model_turn && approval.stage == Stage::Zero {
            return Err(Refusal::StageHasModelTurn);
        }
        if !op.model_turn && !zero_turn_allowed(approval.provider, &op.argv) {
            return Err(Refusal::OperationNotApproved(op.name.to_string()));
        }
    }
    if approval.stage == Stage::One {
        check_stage_one(approval)?;
    }
    Ok(())
}

fn check_stage_one(approval: &Approval) -> Result<(), Refusal> {
    let model = approval.model.as_deref().ok_or(Refusal::ModelNotPinned)?;
    if model.starts_with('-') || model.is_empty() {
        return Err(Refusal::ModelNotPinned);
    }
    let turns: Vec<&Operation> = approval
        .operations
        .iter()
        .filter(|o| o.model_turn)
        .collect();
    if turns.is_empty() || turns.len() as u32 > approval.max_model_turns {
        return Err(Refusal::TurnBudgetExhausted);
    }
    for op in &turns {
        if has_ambiguous_flags(&op.argv) || flag_before_pinned(&op.argv) {
            return Err(Refusal::ModelNotPinned);
        }
        // Exactly one model flag, and it names the approved model.
        let models = flag_values(&op.argv, &["--model", "-m"]);
        if models != [model] {
            return Err(Refusal::ModelNotPinned);
        }
    }
    match &approval.billing {
        BillingProof::Undocumented => Err(Refusal::BillingUnproven),
        BillingProof::OverlayKeys(keys) => {
            if keys.is_empty() {
                return Err(Refusal::BillingUnproven);
            }
            for op in &turns {
                let overlays = flag_values(&op.argv, &["--settings"]);
                if overlays.len() != 1 {
                    return Err(Refusal::BillingUnproven);
                }
                let overlay = parse_json_strict_no_duplicate_keys(overlays[0].as_bytes())
                    .map_err(|_| Refusal::BillingUnproven)?;
                if !keys.iter().all(|(k, v)| overlay.get(k) == Some(v)) {
                    return Err(Refusal::BillingUnproven);
                }
            }
            Ok(())
        }
    }
}

fn check_input(input: &[u8], max: usize, sandbox: &Path) -> Result<(), Refusal> {
    if input.len() > max {
        return Err(Refusal::InputTooLarge);
    }
    let text = String::from_utf8_lossy(input);
    if text.lines().next() != Some(SYNTHETIC_MARKER) || secret_like(&text) {
        return Err(Refusal::InputNotSynthetic);
    }
    if let Some(root) = mentions_real_profile(&text, sandbox) {
        return Err(Refusal::RealProfileReference(root));
    }
    Ok(())
}

/// The version text recorded with the evidence: a short, plain string.
fn plain_version(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " .+_-".contains(c))
}

// ---------------------------------------------------------------------------------------------
// The probe
// ---------------------------------------------------------------------------------------------

impl Probe {
    /// Checks the whole approval and the executable before anything can start. A refusal means
    /// no process was ever created.
    pub fn new(
        mode: Mode,
        approval: Approval,
        sandbox: &Sandbox,
        source_exe: &Path,
    ) -> Result<Self, Refusal> {
        if !sandbox.root.is_dir() || !sandbox.home().is_dir() {
            return Err(Refusal::SandboxInvalid);
        }
        // A disposable folder never sits in a provider's own configuration location.
        let root = clean(&sandbox.root.to_string_lossy()).ok_or(Refusal::SandboxInvalid)?;
        let place = format!("{root}\\");
        let provider_dirs = [
            "\\.codex\\",
            "\\.claude\\",
            "\\.gemini\\",
            "\\agy\\",
            "\\antigravity\\",
        ];
        if provider_dirs.iter().any(|d| place.contains(d)) || real_profile_roots().contains(&root) {
            return Err(Refusal::SandboxInvalid);
        }
        let bytes = std::fs::read(source_exe).map_err(|_| Refusal::ExecutableMissing)?;
        let digest = sha256_hex(&bytes);
        if !digest.eq_ignore_ascii_case(&approval.exe_sha256) {
            return Err(Refusal::ExecutableNotApproved);
        }
        match &mode {
            Mode::Offline { fixture_digests } => {
                if !fixture_digests
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&digest))
                {
                    return Err(Refusal::NotAFixtureInOfflineMode);
                }
            }
            Mode::Live(_) => {}
        }
        check_approval(&approval, &sandbox.root)?;
        // The approved bytes are copied into the sandbox and the copy is what runs. A handle
        // that denies writers and deleters pins the copy for the life of the probe.
        let exe = sandbox.root.join("bin").join("provider-cli.exe");
        std::fs::write(&exe, &bytes).map_err(|_| Refusal::SandboxInvalid)?;
        let mut pinned = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&exe)
            .map_err(|_| Refusal::SandboxInvalid)?;
        if image_digest(&mut pinned) != Some(digest.clone()) {
            return Err(Refusal::ExecutableChanged);
        }
        let exe_canonical = std::fs::canonicalize(&exe).map_err(|_| Refusal::SandboxInvalid)?;
        let credential = sandbox.home().join(".credentials-sentinel");
        std::fs::write(&credential, "SYNTHETIC-FIXTURE-NOT-A-CREDENTIAL").unwrap();
        let spec = HomeSpec {
            home: sandbox.home(),
            credentials: vec![credential],
            allowances: vec![],
            outside: vec![],
            canary: "SYNTHETIC-CANARY-7f3a".to_string(),
        };
        let before = Snapshot::take(&spec);
        Ok(Self {
            approval,
            sandbox: sandbox.root.clone(),
            exe,
            pinned,
            exe_canonical,
            exe_sha256: digest,
            spec,
            before,
            calls: Vec::new(),
            halted: false,
        })
    }

    pub fn calls(&self) -> &[CallRecord] {
        &self.calls
    }

    /// Model turns started so far, from the durable ledger.
    pub fn turns_started(&self) -> u32 {
        std::fs::read_to_string(self.ledger())
            .map(|t| t.lines().count() as u32)
            .unwrap_or(0)
    }

    fn ledger(&self) -> PathBuf {
        self.sandbox.join("evidence").join("turns.log")
    }

    /// Test aid: marks a call whose teardown could not be proven.
    pub fn simulate_unproven_teardown(&mut self) {
        self.halted = true;
    }

    pub fn run(&mut self, name: &str, extra_env: &[(&str, &str)]) -> Result<Outcome, Refusal> {
        if self.halted {
            return Err(Refusal::TeardownUnproven);
        }
        let op = self
            .approval
            .operations
            .iter()
            .find(|op| op.name == name)
            .cloned()
            .ok_or_else(|| Refusal::OperationNotApproved(name.to_string()))?;
        // The executable the approval named is still the one in the sandbox, at the same place.
        if image_digest(&mut self.pinned).as_deref() != Some(self.exe_sha256.as_str()) {
            return Err(Refusal::ExecutableChanged);
        }
        if std::fs::canonicalize(&self.exe).ok().as_deref() != Some(self.exe_canonical.as_path()) {
            return Err(Refusal::ExecutableChanged);
        }
        let mut env = self.base_env();
        for (key, value) in extra_env {
            if !self
                .approval
                .extra_env
                .iter()
                .any(|k| k.eq_ignore_ascii_case(key))
            {
                return Err(Refusal::CredentialLikeEnv((*key).to_string()));
            }
            if !inside(&self.sandbox, value) {
                if secret_like(value) {
                    return Err(Refusal::CredentialLikeEnv((*key).to_string()));
                }
                return Err(Refusal::PathOutsideSandbox((*key).to_string()));
            }
            if secret_like(value) {
                return Err(Refusal::CredentialLikeEnv((*key).to_string()));
            }
            env.push(((*key).to_string(), (*value).to_string()));
        }
        if let Some(input) = &op.stdin {
            check_input(input, self.approval.max_input_bytes, &self.sandbox)?;
        }
        if op.model_turn {
            self.record_turn(op.name)?;
        }
        let mut cmd = Command::new(&self.exe);
        cmd.args(&op.argv)
            .current_dir(self.sandbox.join("work"))
            .env_clear();
        for (k, v) in &env {
            cmd.env(k, v);
        }
        let job = JobTree::create(None).map_err(|_| Refusal::SandboxInvalid)?;
        let started = Instant::now();
        let captured = run_in_job(
            &job,
            cmd,
            RunSpec {
                stdin: op.stdin.as_deref(),
                timeout: self.approval.deadline,
                max_stdout: self.approval.max_stdout,
                after_terminate: None,
            },
            &|| false,
            &mut |_| {},
        )
        .map_err(|_| Refusal::SandboxInvalid)?;
        let observed_total_tokens = serde_json::from_slice::<Value>(&captured.stdout)
            .ok()
            .and_then(|v| v["usage"]["total_tokens"].as_u64());
        self.calls.push(CallRecord {
            operation: op.name,
            model_turn: op.model_turn,
            ended: format!("{:?}", captured.ended),
            duration_ms: started.elapsed().as_millis(),
            stdout_sha256: sha256_hex(&captured.stdout),
            stdout_len: captured.stdout.len(),
            tree_cleared: captured.tree_cleared,
            observed_total_tokens,
        });
        if !captured.tree_cleared {
            // Nothing else starts until the survivors are accounted for.
            self.halted = true;
        }
        Ok(Outcome {
            ended: captured.ended,
            stdout: captured.stdout,
            tree_cleared: captured.tree_cleared,
        })
    }

    /// Counts the turn under an exclusive handle on the ledger and writes the line before the
    /// process exists, so a call that fails afterwards still counts. A second probe on the same
    /// folder cannot open the ledger while this one holds it.
    fn record_turn(&self, name: &str) -> Result<(), Refusal> {
        let mut ledger = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .share_mode(0)
            .open(self.ledger())
            .map_err(|_| Refusal::SandboxInvalid)?;
        let mut text = String::new();
        ledger
            .read_to_string(&mut text)
            .map_err(|_| Refusal::SandboxInvalid)?;
        let started = text.lines().count() as u32;
        if started >= self.approval.max_model_turns {
            return Err(Refusal::TurnBudgetExhausted);
        }
        writeln!(ledger, "turn {} {name}", started + 1).map_err(|_| Refusal::SandboxInvalid)?;
        ledger.sync_all().map_err(|_| Refusal::SandboxInvalid)
    }

    fn base_env(&self) -> Vec<(String, String)> {
        let home = self.sandbox.join("home");
        let tmp = self.sandbox.join("tmp");
        let mut env: Vec<(String, String)> = ["SystemRoot", "SystemDrive", "windir"]
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_string(), v)))
            .collect();
        let root = std::env::var("SystemRoot").unwrap_or_default();
        env.push((
            "PATH".into(),
            format!(
                "{root}\\System32;{root};{}",
                self.sandbox.join("bin").display()
            ),
        ));
        env.push(("PATHEXT".into(), ".EXE".into()));
        env.push(("TEMP".into(), tmp.display().to_string()));
        env.push(("TMP".into(), tmp.display().to_string()));
        env.push(("USERPROFILE".into(), home.display().to_string()));
        env.push(("HOME".into(), home.display().to_string()));
        env.push((
            "APPDATA".into(),
            home.join("AppData").join("Roaming").display().to_string(),
        ));
        env.push((
            "LOCALAPPDATA".into(),
            home.join("AppData").join("Local").display().to_string(),
        ));
        env
    }

    /// Preserved-set verdict for the disposable home, empty when nothing changed. It does not
    /// cover the real profile or any location outside the disposable folder.
    pub fn preservation_findings(&self) -> Vec<Finding> {
        let after = Snapshot::take(&self.spec);
        preservation::verdict(
            &self.spec,
            &self.before,
            &after,
            &Default::default(),
            &[],
            &[],
            &HashSet::new(),
        )
    }

    /// The redacted evidence record. It holds digests, counts, timings and enumerated results,
    /// and no text from the provider. `version_hint` must be a short plain string.
    pub fn evidence(&self, version_hint: &str) -> Result<Value, Refusal> {
        if !plain_version(version_hint) {
            return Err(Refusal::EvidenceNotRedacted);
        }
        let record = json!({
            "schema": "apollo.qualification_probe_evidence.v1",
            "provider": format!("{:?}", self.approval.provider),
            "stage": format!("{:?}", self.approval.stage),
            "executable_sha256": self.exe_sha256,
            "version_hint": version_hint,
            "model": self.approval.model,
            "enforced": {
                "max_model_turns": self.approval.max_model_turns,
                "deadline_ms": self.approval.deadline.as_millis(),
                "max_stdout_bytes": self.approval.max_stdout,
                "max_input_bytes": self.approval.max_input_bytes,
            },
            "not_enforced": ["tokens", "provider_quota", "stderr_bytes", "network"],
            "turns_started": self.turns_started(),
            "calls": self.calls.iter().map(|c| json!({
                "operation": c.operation,
                "model_turn": c.model_turn,
                "ended": c.ended,
                "duration_ms": c.duration_ms,
                "stdout_sha256": c.stdout_sha256,
                "stdout_len": c.stdout_len,
                "tree_cleared": c.tree_cleared,
                "observed_total_tokens": c.observed_total_tokens,
            })).collect::<Vec<_>>(),
            "preservation_findings": self.preservation_findings().len(),
        });
        // Only the digests this record itself wrote are removed before the scan.
        let mut text = record.to_string();
        let mut own: Vec<&str> = vec![self.exe_sha256.as_str()];
        own.extend(self.calls.iter().map(|c| c.stdout_sha256.as_str()));
        for digest in own {
            text = text.replace(digest, "");
        }
        if secret_like(&text) || mentions_real_profile(&text, &self.sandbox).is_some() {
            return Err(Refusal::EvidenceNotRedacted);
        }
        Ok(record)
    }
}

/// SHA-256 of the whole file behind `file`, read through the handle.
fn image_digest(file: &mut File) -> Option<String> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(sha256_hex(&bytes))
}
