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
//! number of turns, the deadline, the bytes in and out and, through the approved arguments,
//! the provider's own cap flags. Token counts it parses are recorded as observations only.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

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
const PROVIDER_PREFIXES: [&str; 14] = [
    "OPENAI",
    "ANTHROPIC",
    "GEMINI",
    "GOOGLE",
    "CODEX",
    "CLAUDE",
    "AGY",
    "ANTIGRAVITY",
    "AZURE",
    "AWS",
    "APOLLO",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Codex,
    Agy,
    Claude,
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
    /// The provider's own settings overlay passed with `--settings` carries each key and value.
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
    /// Exact model for Stage 1; every model turn must name it.
    pub model: Option<String>,
    pub billing: BillingProof,
    /// Extra environment names the owner approved, valued only with paths inside the sandbox.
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
    exe_sha256: String,
    spec: HomeSpec,
    before: Snapshot,
    calls: Vec<CallRecord>,
}

fn norm(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .trim_end_matches('\\')
        .to_ascii_lowercase()
        .replace('/', "\\")
}

fn inside(root: &Path, path: &Path) -> bool {
    let (root, path) = (norm(root), norm(path));
    path == root || path.starts_with(&format!("{root}\\"))
}

fn real_profile_roots() -> Vec<String> {
    ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "HOME"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|v| norm(Path::new(&v)))
        .filter(|v| v.len() > 3)
        .collect()
}

/// Whether text carries something shaped like a secret, an account id or a token.
pub fn secret_like(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("sk-")
        || lower.contains("eyj")
        || lower.contains("bearer ")
        || lower.contains("begin private key")
        || lower.contains("begin rsa")
    {
        return true;
    }
    if text.split_whitespace().any(|w| {
        let at = w.find('@');
        at.is_some_and(|i| i > 0 && w[i..].contains('.'))
    }) {
        return true;
    }
    // A long unbroken hexadecimal run that is not a digest the harness itself wrote.
    text.split(|c: char| !c.is_ascii_hexdigit())
        .any(|run| run.len() >= 41)
}

/// The text with every mention of the disposable folder removed, lowercased, with `\\` separators.
fn without_sandbox(text: &str, sandbox: &Path) -> String {
    let hay = text.to_ascii_lowercase().replace('/', "\\");
    hay.replace(&norm(sandbox), "<sandbox>")
}

fn mentions_real_profile(text: &str, sandbox: &Path) -> Option<String> {
    let hay = without_sandbox(text, sandbox);
    real_profile_roots()
        .into_iter()
        .find(|root| hay.contains(root.as_str()))
}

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
        let place = norm(&sandbox.root);
        let provider_dirs = [
            "\\.codex",
            "\\.claude",
            "\\.gemini",
            "\\agy\\",
            "\\antigravity",
        ];
        if provider_dirs.iter().any(|d| place.contains(d)) || real_profile_roots().contains(&place)
        {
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
        // The approved bytes are copied into the sandbox and the copy is what runs.
        let exe = sandbox.root.join("bin").join("provider-cli.exe");
        std::fs::write(&exe, &bytes).map_err(|_| Refusal::SandboxInvalid)?;
        if sha256_hex(&std::fs::read(&exe).map_err(|_| Refusal::SandboxInvalid)?) != digest {
            return Err(Refusal::ExecutableChanged);
        }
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
            exe_sha256: digest,
            spec,
            before,
            calls: Vec::new(),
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

    pub fn run(&mut self, name: &str, extra_env: &[(&str, &str)]) -> Result<Outcome, Refusal> {
        let op = self
            .approval
            .operations
            .iter()
            .find(|op| op.name == name)
            .cloned()
            .ok_or_else(|| Refusal::OperationNotApproved(name.to_string()))?;
        // The executable the approval named is still the one in the sandbox.
        let now = std::fs::read(&self.exe).map_err(|_| Refusal::ExecutableChanged)?;
        if sha256_hex(&now) != self.exe_sha256 {
            return Err(Refusal::ExecutableChanged);
        }
        let mut env = self.base_env();
        for (key, value) in extra_env {
            let upper = key.to_ascii_uppercase();
            let approved = self
                .approval
                .extra_env
                .iter()
                .any(|k| k.eq_ignore_ascii_case(key));
            let secret = SECRET_KEY_PARTS.iter().any(|p| upper.contains(p))
                || PROVIDER_PREFIXES.iter().any(|p| upper.starts_with(p));
            if secret && !approved {
                return Err(Refusal::CredentialLikeEnv((*key).to_string()));
            }
            if !approved && !secret {
                return Err(Refusal::CredentialLikeEnv((*key).to_string()));
            }
            if !inside(&self.sandbox, Path::new(value)) {
                if secret_like(value) {
                    return Err(Refusal::CredentialLikeEnv((*key).to_string()));
                }
                return Err(Refusal::PathOutsideSandbox((*key).to_string()));
            }
            env.push(((*key).to_string(), (*value).to_string()));
        }
        if let Some(input) = &op.stdin {
            check_input(input, self.approval.max_input_bytes, &self.sandbox)?;
        }
        if op.model_turn {
            if self.turns_started() >= self.approval.max_model_turns {
                return Err(Refusal::TurnBudgetExhausted);
            }
            // Written and flushed before the process exists: a call that fails still counts.
            use std::io::Write;
            let mut ledger = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.ledger())
                .map_err(|_| Refusal::SandboxInvalid)?;
            writeln!(ledger, "turn {} {}", self.turns_started() + 1, op.name).unwrap();
            ledger.sync_all().unwrap();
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
        let ended = format!("{:?}", captured.ended);
        let observed_total_tokens = serde_json::from_slice::<Value>(&captured.stdout)
            .ok()
            .and_then(|v| v["usage"]["total_tokens"].as_u64());
        self.calls.push(CallRecord {
            operation: op.name,
            model_turn: op.model_turn,
            ended,
            duration_ms: started.elapsed().as_millis(),
            stdout_sha256: sha256_hex(&captured.stdout),
            stdout_len: captured.stdout.len(),
            tree_cleared: captured.tree_cleared,
            observed_total_tokens,
        });
        Ok(Outcome {
            ended: captured.ended,
            stdout: captured.stdout,
            tree_cleared: captured.tree_cleared,
        })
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

    /// Preserved-set verdict for the disposable home, empty when nothing changed.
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
    /// and no text from the provider. It is refused if anything secret-shaped slipped in.
    pub fn evidence(&self, provider_version_hint: &str) -> Result<Value, Refusal> {
        let record = json!({
            "schema": "apollo.qualification_probe_evidence.v1",
            "provider": format!("{:?}", self.approval.provider),
            "stage": format!("{:?}", self.approval.stage),
            "executable_sha256": self.exe_sha256,
            "version_hint": provider_version_hint,
            "model": self.approval.model,
            "enforced": {
                "max_model_turns": self.approval.max_model_turns,
                "deadline_ms": self.approval.deadline.as_millis(),
                "max_stdout_bytes": self.approval.max_stdout,
                "max_input_bytes": self.approval.max_input_bytes,
            },
            "not_enforced": ["tokens", "provider_quota"],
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
        let text = record.to_string();
        // The record's own SHA-256 digests (64 hexadecimal characters) are not secrets.
        let mut stripped = String::new();
        let mut run = String::new();
        for c in text.chars().chain(std::iter::once(' ')) {
            if c.is_ascii_hexdigit() {
                run.push(c);
                continue;
            }
            if run.len() != 64 {
                stripped.push_str(&run);
            }
            run.clear();
            stripped.push(c);
        }
        if secret_like(&stripped)
            || mentions_real_profile(&text.replace("\\\\", "\\"), &self.sandbox).is_some()
        {
            return Err(Refusal::EvidenceNotRedacted);
        }
        Ok(record)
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

fn check_approval(approval: &Approval, sandbox: &Path) -> Result<(), Refusal> {
    for op in &approval.operations {
        let joined = op.argv.join(" ");
        if let Some(root) = mentions_real_profile(&joined, sandbox) {
            return Err(Refusal::RealProfileReference(root));
        }
        if secret_like(&without_sandbox(&joined, sandbox)) {
            return Err(Refusal::CredentialLikeEnv(op.name.to_string()));
        }
        if let Some(input) = &op.stdin {
            check_input(input, approval.max_input_bytes, sandbox)?;
        }
        if approval.stage == Stage::Zero && op.model_turn {
            return Err(Refusal::StageHasModelTurn);
        }
    }
    if approval.stage == Stage::One {
        let model = approval.model.as_deref().ok_or(Refusal::ModelNotPinned)?;
        let turns: Vec<&Operation> = approval
            .operations
            .iter()
            .filter(|o| o.model_turn)
            .collect();
        if turns.is_empty() || turns.len() as u32 > approval.max_model_turns {
            return Err(Refusal::TurnBudgetExhausted);
        }
        for op in &turns {
            let pinned = op
                .argv
                .windows(2)
                .any(|w| (w[0] == "--model" || w[0] == "-m") && w[1] == model);
            if !pinned {
                return Err(Refusal::ModelNotPinned);
            }
        }
        match &approval.billing {
            BillingProof::Undocumented => return Err(Refusal::BillingUnproven),
            BillingProof::OverlayKeys(keys) => {
                if keys.is_empty() {
                    return Err(Refusal::BillingUnproven);
                }
                for op in &turns {
                    let overlay = op
                        .argv
                        .windows(2)
                        .find(|w| w[0] == "--settings")
                        .and_then(|w| serde_json::from_str::<Value>(&w[1]).ok())
                        .ok_or(Refusal::BillingUnproven)?;
                    if !keys.iter().all(|(k, v)| overlay.get(k) == Some(v)) {
                        return Err(Refusal::BillingUnproven);
                    }
                }
            }
        }
    }
    Ok(())
}
